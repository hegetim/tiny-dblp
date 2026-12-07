/* SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
 * SPDX-License-Identifier: AGPL-3.0-or-later
 */

use crate::{config::Limits, error::Error, wire::*};
use axum::http::StatusCode;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap},
    mem::size_of,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering as AtomicOrdering},
    },
    time::{Duration, Instant},
};
use tiny_dblp_shared::model;
use unicode_general_category::{GeneralCategory as G, get_general_category};

type Result<T> = std::result::Result<T, Error>;

pub(crate) fn initialize(conn: &Connection, limits: &Limits) -> rusqlite::Result<()> {
    conn.busy_timeout(Duration::from_millis(100))?;
    conn.set_limit(
        rusqlite::limits::Limit::SQLITE_LIMIT_LENGTH,
        limits.response_bytes.max(64 * 1024).min(i32::MAX as usize) as i32,
    )?;
    conn.execute_batch("PRAGMA cache_size=-16384; PRAGMA mmap_size=0;
        PRAGMA temp_store=FILE; PRAGMA temp.cache_size=-4096; PRAGMA trusted_schema=OFF;
        CREATE VIRTUAL TABLE temp.query_text USING fts5(value, tokenize='unicode61 remove_diacritics 2');
        CREATE VIRTUAL TABLE temp.query_tokens USING fts5vocab(temp, query_text, instance);
        CREATE TEMP TABLE selected_people(id INTEGER PRIMARY KEY);
        CREATE TEMP TABLE selected_publications(id INTEGER PRIMARY KEY);")
}

pub(crate) fn clear_deadline(conn: &mut Connection) -> rusqlite::Result<()> {
    conn.progress_handler(0, None::<fn() -> bool>)
}
fn deadline(conn: &mut Connection, duration: Duration) -> rusqlite::Result<Arc<AtomicBool>> {
    let expired = Arc::new(AtomicBool::new(false));
    let flag = expired.clone();
    let start = Instant::now();
    conn.progress_handler(
        1_000,
        Some(move || {
            let stop = start.elapsed() >= duration;
            if stop {
                flag.store(true, AtomicOrdering::Relaxed);
            }
            stop
        }),
    )?;
    Ok(expired)
}

struct Budget {
    remaining: usize,
}
impl Budget {
    fn take(&mut self, bytes: usize) -> Result<()> {
        self.remaining = self.remaining.checked_sub(bytes).ok_or(Error::Limit)?;
        Ok(())
    }
}
fn row_bytes(row: &rusqlite::Row<'_>) -> rusqlite::Result<usize> {
    let mut size = 0;
    for i in 0..row.as_ref().column_count() {
        size += match row.get_ref(i)? {
            rusqlite::types::ValueRef::Text(s) | rusqlite::types::ValueRef::Blob(s) => s.len(),
            _ => 0,
        };
    }
    Ok(size)
}

/// Use SQLite itself, not a second approximation of unicode61 in Rust.
fn tokenize(conn: &Connection, text: &str) -> rusqlite::Result<Vec<String>> {
    conn.execute("DELETE FROM temp.query_text", [])?;
    conn.execute(
        "INSERT INTO temp.query_text(rowid,value) VALUES(1,?1)",
        [text],
    )?;
    conn.prepare_cached("SELECT term FROM temp.query_tokens ORDER BY offset")?
        .query_map([], |row| row.get(0))?
        .collect()
}
pub fn searchable_length(text: &str) -> usize {
    text.chars()
        .filter(|&c| {
            matches!(
                get_general_category(c),
                G::UppercaseLetter
                    | G::LowercaseLetter
                    | G::TitlecaseLetter
                    | G::ModifierLetter
                    | G::OtherLetter
                    | G::DecimalNumber
                    | G::LetterNumber
                    | G::OtherNumber
            )
        })
        .count()
}
fn input(conn: &Connection, raw: &str, settings: &SearchSettings) -> Result<(String, bool)> {
    let trimmed = raw.trim();
    let mut text: String = trimmed.chars().take(settings.max_query_length).collect();
    let mut truncated = text.len() != trimmed.len();
    let mut terms = tokenize(conn, &text)?;
    if terms.len() > settings.max_query_tokens {
        // Find the original-text boundary of token 9. At most six tiny TEMP
        // tokenizations for a 64-code-point query; no unsafe tokenizer FFI and
        // no approximation of FTS5's Unicode boundaries. This rare path also
        // preserves the agreed original-letter counting rule after token caps.
        let chars: Vec<_> = text.chars().collect();
        let (mut lo, mut hi) = (1, chars.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            let prefix: String = chars[..mid].iter().collect();
            if tokenize(conn, &prefix)?.len() > settings.max_query_tokens {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        text = chars[..lo - 1].iter().collect();
        terms.truncate(settings.max_query_tokens);
        truncated = true;
    }
    if searchable_length(&text) < settings.min_query_length || terms.is_empty() {
        return Err(Error::invalid(
            "Search query is below the minimum searchable length.",
            "q",
        ));
    }
    // Quote every normalized token; punctuation/operators in input are never
    // interpreted as MATCH syntax. One-letter prefixes are intentionally valid.
    let expression = terms
        .iter()
        .map(|t| format!("\"{}\"*", t.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" AND ");
    Ok((expression, truncated))
}

#[derive(Debug)]
struct Candidate {
    person: i64,
    author: Author,
    matched: String,
    score: f64,
}
impl Candidate {
    fn preferred(&self) -> bool {
        self.matched == self.author.name
    }
    fn compare(&self, other: &Self) -> Ordering {
        self.score
            .total_cmp(&other.score)
            .then_with(|| other.preferred().cmp(&self.preferred()))
            .then_with(|| self.author.id.cmp(&other.author.id))
            .then_with(|| self.matched.cmp(&other.matched))
    }
}

pub(crate) fn search(
    conn: &mut Connection,
    raw: &str,
    settings: &SearchSettings,
    limits: &Limits,
) -> Result<SearchResponse> {
    let (expression, truncated) = input(conn, raw, settings)?;
    let mut budget = Budget {
        remaining: limits.working_bytes,
    };
    let expired = deadline(conn, limits.search_time)?;
    let mut best: HashMap<i64, Candidate> = HashMap::new();
    let mut partial = limits.search_candidates == 0 || limits.search_time.is_zero();
    if !partial {
        // No global ORDER BY/materialization before rows become available.
        // Bound alias candidates, then rank/deduplicate in memory. A cap produces
        // explicitly best-effort results, not a dishonest claim of global top-K.
        let mut stmt = conn.prepare_cached(
            "SELECT n.person_id,p.pid,p.preferred_name,p.kind,n.name,
            bm25(person_name_fts) FROM person_name_fts
            JOIN person_names n ON n.id=person_name_fts.rowid
            JOIN people p ON p.id=n.person_id WHERE person_name_fts MATCH ?1 LIMIT ?2",
        )?;
        let mut rows = stmt.query(params![expression, limits.search_candidates as i64])?;
        let mut seen = 0;
        loop {
            let row = match rows.next() {
                Ok(Some(row)) => row,
                Ok(None) => break,
                Err(e)
                    if e.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted)
                        && expired.load(AtomicOrdering::Relaxed) =>
                {
                    partial = true;
                    break;
                }
                Err(e) => return Err(e.into()),
            };
            if budget.take(row_bytes(row)? + 256).is_err() {
                partial = true;
                break;
            }
            let person = row.get(0)?;
            let candidate = Candidate {
                person,
                author: Author {
                    id: Arc::from(row.get::<_, String>(1)?),
                    name: row.get(2)?,
                    kind: row.get::<_, model::PersonKind>(3)?.into(),
                },
                matched: row.get(4)?,
                score: row.get(5)?,
            };
            match best.get(&person) {
                Some(previous) if candidate.compare(previous) != Ordering::Less => {}
                _ => {
                    best.insert(person, candidate);
                }
            }
            seen += 1;
            if seen == limits.search_candidates {
                partial = true;
                break;
            }
        }
    }
    clear_deadline(conn)?;
    let mut ranked: Vec<_> = best.into_values().collect();
    ranked.sort_by(Candidate::compare);
    ranked.truncate(settings.result_limit);
    conn.execute("DELETE FROM temp.selected_people", [])?;
    let mut positions = HashMap::new();
    let mut hits = Vec::new();
    for candidate in ranked {
        conn.execute(
            "INSERT INTO temp.selected_people VALUES(?1)",
            [candidate.person],
        )?;
        positions.insert(candidate.person, hits.len());
        let matched_name = (!candidate.preferred()).then_some(candidate.matched);
        hits.push(SearchHit {
            profile: Profile {
                author: candidate.author,
                affiliations: Vec::new(),
            },
            matched_name,
        });
    }
    let mut stmt = conn.prepare_cached(
        "SELECT s.id,a.name,a.status FROM temp.selected_people s
        CROSS JOIN person_affiliations a ON a.person_id=s.id ORDER BY s.id,a.name",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        budget.take(row_bytes(row)? + 64)?;
        let id: i64 = row.get(0)?;
        hits[positions[&id]].profile.affiliations.push(Affiliation {
            name: row.get(1)?,
            status: row.get::<_, model::AffiliationStatus>(2)?.into(),
        });
    }
    Ok(SearchResponse {
        authors: hits,
        truncated: truncated.then_some(true),
        partial: partial.then_some(true),
    })
}

pub(crate) fn valid_pid(pid: &str) -> bool {
    !pid.is_empty()
        && !pid
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '?' || c == '#')
        && !pid.split('/').any(str::is_empty)
}

pub(crate) fn bibliography(
    conn: &mut Connection,
    pid: &str,
    limits: &Limits,
) -> Result<Bibliography> {
    if limits.bibliography_time.is_zero() {
        return Err(Error::Limit);
    }
    deadline(conn, limits.bibliography_time)?;
    let mut budget = Budget {
        remaining: limits.working_bytes,
    };
    let (person, author) = conn
        .query_row(
            "SELECT id,pid,preferred_name,kind FROM people WHERE pid=?1",
            [pid],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    Author {
                        id: Arc::from(row.get::<_, String>(1)?),
                        name: row.get(2)?,
                        kind: row.get::<_, model::PersonKind>(3)?.into(),
                    },
                ))
            },
        )
        .optional()?
        .ok_or(Error::Api(
            StatusCode::NOT_FOUND,
            ErrorCode::AuthorNotFound,
            "Author not found in this dataset.",
            None,
        ))?;
    budget.take(author.name.len() + author.id.len() + 256)?;
    let mut profile = Profile {
        author,
        affiliations: Vec::new(),
    };
    let mut affiliations = conn.prepare_cached(
        "SELECT name,status FROM person_affiliations WHERE person_id=?1 ORDER BY name",
    )?;
    let mut rows = affiliations.query([person])?;
    while let Some(row) = rows.next()? {
        budget.take(row_bytes(row)? + 64)?;
        profile.affiliations.push(Affiliation {
            name: row.get(0)?,
            status: row.get::<_, model::AffiliationStatus>(1)?.into(),
        });
    }
    drop(rows);
    conn.execute("DELETE FROM temp.selected_publications", [])?;
    let count = conn.execute(
        "INSERT INTO temp.selected_publications
        SELECT DISTINCT publication_id FROM publication_authors WHERE person_id=?1 LIMIT ?2",
        params![person, limits.publications.saturating_add(1) as i64],
    )?;
    if count > limits.publications {
        return Err(Error::Limit);
    }
    let mut stmt = conn.prepare_cached(
        "SELECT p.id,p.dblp_key,p.kind,p.title,p.year,p.informal,p.link_url,
        p.journal,p.booktitle,p.school,p.volume,p.issue,p.pagination,p.publication_number
        FROM temp.selected_publications s CROSS JOIN publications p ON p.id=s.id
        ORDER BY p.year DESC,p.dblp_key",
    )?;
    let mut rows = stmt.query([])?;
    let mut publications = Vec::new();
    let mut positions = HashMap::new();
    while let Some(row) = rows.next()? {
        budget.take(row_bytes(row)? + size_of::<Publication>() + 128)?;
        let key: String = row.get(1)?;
        let url = row
            .get::<_, Option<String>>(6)?
            .unwrap_or_else(|| format!("https://dblp.org/rec/{key}"));
        positions.insert(row.get::<_, i64>(0)?, publications.len());
        publications.push(Publication {
            key,
            kind: row.get::<_, model::PublicationKind>(2)?.into(),
            title: row.get(3)?,
            year: row.get(4)?,
            informal: row.get(5)?,
            url,
            authors: Vec::new(),
            journal: row.get(7)?,
            booktitle: row.get(8)?,
            school: row.get(9)?,
            volume: row.get(10)?,
            issue: row.get(11)?,
            pages: row.get(12)?,
            publication_number: row.get(13)?,
        });
    }
    drop(rows);
    // One bulk credit query, not one query per publication or coauthor. Arc PIDs
    // are shared between the dictionary and every repeated reference.
    let mut stmt = conn.prepare_cached(
        "SELECT s.id,p.pid,p.preferred_name,p.kind,a.unresolved_name
        FROM temp.selected_publications s CROSS JOIN publication_authors a ON a.publication_id=s.id
        LEFT JOIN people p ON p.id=a.person_id ORDER BY s.id,a.position LIMIT ?1",
    )?;
    let mut rows = stmt.query([limits.credits.saturating_add(1) as i64])?;
    let mut authors_by_id: BTreeMap<Arc<str>, Author> = BTreeMap::new();
    let mut count = 0;
    while let Some(row) = rows.next()? {
        count += 1;
        if count > limits.credits {
            return Err(Error::Limit);
        }
        // Include spare Vec capacity/node overhead, not just serialized strings.
        budget.take(2 * size_of::<Credit>())?;
        let reference = if let Some(pid) = row.get::<_, Option<String>>(1)? {
            let id = if let Some(author) = authors_by_id.get(pid.as_str()) {
                author.id.clone()
            } else {
                budget.take(row_bytes(row)? + 256)?;
                let id: Arc<str> = Arc::from(pid);
                authors_by_id.insert(
                    id.clone(),
                    Author {
                        id: id.clone(),
                        name: row.get(2)?,
                        kind: row.get::<_, model::PersonKind>(3)?.into(),
                    },
                );
                id
            };
            Credit::Resolved { id }
        } else {
            budget.take(row_bytes(row)?)?;
            Credit::Unresolved {
                id: (),
                name: row.get(4)?,
            }
        };
        let publication: i64 = row.get(0)?;
        publications[positions[&publication]]
            .authors
            .push(reference);
    }
    Ok(Bibliography {
        author: profile,
        authors_by_id,
        publications,
    })
}
