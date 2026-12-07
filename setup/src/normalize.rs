/* SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
 * SPDX-License-Identifier: AGPL-3.0-or-later
 */

use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use tiny_dblp_shared::model::{AffiliationStatus, PersonKind, PublicationKind};
use url::Url;

use crate::{
    ImportReport,
    stage::{self, Field, Record},
};

const PID: &str = "Ihttps://dblp.org/pid/";
const KEY: &str = "Ihttps://dblp.org/rec/";
// Fixed workstation-sized import caches; independent of service memory budgets.
const PERSON_CACHE_LIMIT: usize = 1_048_576;

struct Person {
    pid: String,
    name: String,
    kind: PersonKind,
    aliases: BTreeSet<String>,
    affiliations: BTreeSet<String>,
    affiliation_status: AffiliationStatus,
}

struct Credit {
    position: i64,
    person: Option<Arc<Person>>,
    unresolved_name: Option<String>,
}

struct Normalizer<'a> {
    stage: &'a Connection,
    output: &'a Connection,
    report: &'a mut ImportReport,
    people: HashMap<String, Arc<Person>>,
    ids: HashMap<String, i64>,
}

fn path_id<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let id = value.strip_prefix(prefix)?;
    (!id.is_empty()
        && !id.starts_with('/')
        && !id.ends_with('/')
        && !id
            .chars()
            .any(|c| c.is_whitespace() || c == '?' || c == '#'))
    .then_some(id)
}

fn scalar(
    record: &Record,
    field: Field,
    subject: &str,
    report: &mut ImportReport,
) -> Option<String> {
    if record.values(field).count() > 1 {
        report.note("conflicting_scalar_values", subject);
    }
    record.first(field)
}

fn positive(value: &str) -> Option<i64> {
    value.parse().ok().filter(|v| *v > 0)
}

fn year(value: &str) -> Option<i64> {
    let mut value = value.strip_suffix('Z').unwrap_or(value);
    // xsd:gYear can carry a timezone; it does not change the bibliography year.
    if let Some((head, tail)) = value.rsplit_once(['+', '-'])
        && tail.len() == 5
        && tail.as_bytes()[2] == b':'
    {
        let hours: u8 = tail[..2].parse().ok()?;
        let minutes: u8 = tail[3..].parse().ok()?;
        if hours > 14 || minutes > 59 || (hours == 14 && minutes != 0) {
            return None;
        }
        value = head;
    }
    positive(value)
}

fn only_number(record: &Record, field: Field, parse: fn(&str) -> Option<i64>) -> Option<i64> {
    let values = record
        .values(field)
        .map(|v| parse(v))
        .collect::<Option<BTreeSet<_>>>()?;
    (values.len() == 1).then(|| *values.first().unwrap())
}

fn web_url(value: &str) -> Option<String> {
    let mut url = Url::parse(value).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    if matches!(url.host_str(), Some("doi.org" | "dx.doi.org")) {
        url.set_scheme("https").ok()?;
        url.set_host(Some("doi.org")).ok()?;
    }
    Some(url.into())
}

fn is_doi(url: &str) -> bool {
    Url::parse(url)
        .ok()
        .is_some_and(|u| u.host_str() == Some("doi.org"))
}

fn link(record: &Record, subject: &str, report: &mut ImportReport) -> Option<String> {
    let mut primary = BTreeSet::new();
    let mut doi = BTreeSet::new();
    let mut documents = BTreeSet::new();
    for (field, target) in [
        (Field::PrimaryDocument, &mut primary),
        (Field::Document, &mut documents),
    ] {
        for value in record.values(field) {
            if let Some(url) = web_url(value) {
                target.insert(url);
            } else {
                report.note("invalid_link", subject);
            }
        }
    }
    for value in record.values(Field::Doi) {
        let candidate = if value.starts_with("10.") {
            format!("https://doi.org/{value}")
        } else {
            value.clone()
        };
        if let Some(url) = web_url(&candidate).filter(|url| is_doi(url)) {
            doi.insert(url);
        } else {
            report.note("invalid_doi_link", subject);
        }
    }
    doi.extend(documents.iter().filter(|url| is_doi(url)).cloned());
    if primary.len() > 1 {
        report.note("conflicting_primary_links", subject);
    }
    primary
        .first()
        .or_else(|| doi.first())
        .or_else(|| documents.first())
        .cloned()
}

impl Normalizer<'_> {
    fn institution_name(&mut self, subject: &str) -> Result<Option<String>> {
        let record = stage::record(self.stage, subject)?;
        Ok(
            scalar(&record, Field::InstitutionPrimaryName, subject, self.report)
                .or_else(|| scalar(&record, Field::InstitutionName, subject, self.report)),
        )
    }

    fn affiliations(
        &mut self,
        record: &Record,
        subject: &str,
    ) -> Result<(BTreeSet<String>, AffiliationStatus)> {
        let mut primary: BTreeSet<_> = record.values(Field::PrimaryAffiliation).cloned().collect();
        let mut former = BTreeSet::new();
        for node in record.values(Field::HasAffiliation) {
            let affiliation = stage::record(self.stage, node)?;
            let is_primary = affiliation.has_type("primary");
            let is_former = affiliation.has_type("former");
            if !is_primary && !is_former {
                continue;
            }
            if is_primary && is_former {
                self.report.note("conflicting_affiliation_status", subject);
            }
            let mut names = BTreeSet::new();
            for institution in affiliation.values(Field::AffiliationInstitution) {
                if let Some(name) = self.institution_name(institution)? {
                    names.insert(name);
                }
            }
            if names.is_empty() {
                names.extend(affiliation.values(Field::AffiliationRaw).cloned());
            }
            if is_primary {
                primary.extend(names);
            } else {
                former.extend(names);
            }
        }
        if !primary.is_empty() {
            if primary.iter().any(|name| former.contains(name)) {
                self.report.note("conflicting_affiliation_status", subject);
            }
            Ok((primary, AffiliationStatus::Primary))
        } else {
            Ok((former, AffiliationStatus::Former))
        }
    }

    fn person(&mut self, subject: &str) -> Result<Option<Arc<Person>>> {
        let Some(pid) = path_id(subject, PID) else {
            return Ok(None);
        };
        if let Some(person) = self.people.get(subject) {
            return Ok(Some(Arc::clone(person)));
        }
        let record = stage::record(self.stage, subject)?;
        let mut aliases: BTreeSet<_> = record.values(Field::Alias).cloned().collect();
        let name = match scalar(&record, Field::PreferredName, subject, self.report) {
            Some(name) => name,
            None => {
                let Some(name) = aliases.first().cloned() else {
                    bail!(
                        "creator PID {pid} has neither a usable preferred name nor an alias; refusing to discard its identity"
                    );
                };
                self.report.note("preferred_name_fallback", subject);
                name
            }
        };
        aliases.insert(name.clone());
        let classes: Vec<_> = [
            ("ambiguous", PersonKind::Ambiguous),
            ("group", PersonKind::Group),
            ("person", PersonKind::Person),
        ]
        .into_iter()
        .filter(|(name, _)| record.has_type(name))
        .collect();
        if classes.len() > 1 {
            self.report.note("conflicting_creator_classes", subject);
        }
        let kind = classes
            .first()
            .map_or(PersonKind::Unknown, |(_, kind)| *kind);
        let (affiliations, affiliation_status) = self.affiliations(&record, subject)?;
        let person = Arc::new(Person {
            pid: pid.into(),
            name,
            kind,
            aliases,
            affiliations,
            affiliation_status,
        });
        if self.people.len() >= PERSON_CACHE_LIMIT {
            self.people.clear();
        }
        self.people.insert(subject.into(), Arc::clone(&person));
        Ok(Some(person))
    }

    fn credits(&mut self, publication: &str, record: &Record) -> Result<Option<Vec<Credit>>> {
        let mut signatures = Vec::new();
        let mut positions = BTreeSet::new();
        let mut creators = BTreeSet::new();
        for node in record.values(Field::HasSignature) {
            let signature = stage::record(self.stage, node)?;
            if signature.has_type("editor") && !signature.has_type("author") {
                continue;
            }
            if !signature.has_type("author") || signature.has_type("editor") {
                self.report.note("invalid_signature_role", publication);
                return Ok(None);
            }
            if signature.values(Field::SignaturePublication).count() != 1
                || signature.first(Field::SignaturePublication).as_deref() != Some(publication)
            {
                self.report
                    .note("signature_publication_mismatch", publication);
                return Ok(None);
            }
            let Some(position) = only_number(&signature, Field::SignatureOrdinal, positive) else {
                self.report.note("invalid_author_ordinal", publication);
                return Ok(None);
            };
            if !positions.insert(position) {
                self.report.note("conflicting_author_ordinals", publication);
                return Ok(None);
            }
            if signature.values(Field::SignatureCreator).count() > 1 {
                self.report
                    .note("conflicting_signature_creators", publication);
                return Ok(None);
            }
            let creator = signature.first(Field::SignatureCreator);
            if let Some(creator) = &creator {
                creators.insert(creator.clone());
            }
            signatures.push((position, creator, node.clone(), signature));
        }
        let authored: BTreeSet<_> = record.values(Field::AuthoredBy).cloned().collect();
        if authored != creators {
            self.report
                .note("authorship_signature_mismatch", publication);
            return Ok(None);
        }
        if signatures.is_empty() {
            self.report.note("missing_authors", publication);
            return Ok(None);
        }
        // Validate the entire credit structure before resolving people, so an
        // otherwise discarded paper cannot fail a build on an unused profile.
        signatures.sort_by_key(|(position, _, _, _)| *position);
        let mut credits = Vec::new();
        for (position, creator, node, signature) in signatures {
            let person = if let Some(creator) = &creator {
                self.person(creator)?
            } else {
                None
            };
            let unresolved_name = if person.is_none() {
                let mut name = scalar(&signature, Field::SignatureName, &node, self.report);
                if name.is_none()
                    && let Some(creator) = &creator
                {
                    let creator = stage::record(self.stage, creator)?;
                    name = creator
                        .first(Field::PreferredName)
                        .or_else(|| creator.first(Field::Alias));
                }
                if name.is_none() {
                    self.report
                        .note("author_without_identity_or_name", publication);
                    return Ok(None);
                }
                name
            } else {
                None
            };
            credits.push(Credit {
                position,
                person,
                unresolved_name,
            });
        }
        if credits.iter().all(|credit| credit.person.is_none()) {
            self.report.note("no_resolved_authors", publication);
            return Ok(None);
        }
        credits.sort_by_key(|credit| credit.position);
        Ok(Some(credits))
    }

    fn stream_title(
        &mut self,
        record: &Record,
        class: &str,
        subject: &str,
    ) -> Result<Option<String>> {
        let mut names = BTreeSet::new();
        for node in record.values(Field::Stream) {
            let stream = stage::record(self.stage, node)?;
            if stream.has_type(class)
                && let Some(name) = scalar(&stream, Field::StreamPrimaryTitle, node, self.report)
                    .or_else(|| scalar(&stream, Field::StreamTitle, node, self.report))
            {
                names.insert(name);
            }
        }
        if names.len() > 1 {
            self.report.note("conflicting_venue_values", subject);
        }
        Ok(names.into_iter().next())
    }

    fn booktitle(&mut self, record: &Record, subject: &str) -> Result<Option<String>> {
        let mut names = BTreeSet::new();
        for parent in record.values(Field::PartOf) {
            if let Some(name) = scalar(
                &stage::record(self.stage, parent)?,
                Field::Title,
                parent,
                self.report,
            ) {
                names.insert(name);
            }
        }
        if names.len() > 1 {
            self.report.note("conflicting_venue_values", subject);
        }
        if let Some(name) = names.into_iter().next() {
            return Ok(Some(name));
        }
        if let Some(name) = self.stream_title(record, "conference", subject)? {
            return Ok(Some(name));
        }
        Ok(scalar(record, Field::Booktitle, subject, self.report))
    }

    fn school(&mut self, record: &Record, subject: &str) -> Result<Option<String>> {
        let mut names = BTreeSet::new();
        for institution in record.values(Field::ThesisInstitution) {
            if let Some(name) = self.institution_name(institution)? {
                names.insert(name);
            }
        }
        if names.is_empty() {
            names.extend(record.values(Field::School).cloned());
        }
        if names.len() > 1 {
            self.report.note("multiple_schools_joined", subject);
        }
        Ok((!names.is_empty()).then(|| names.into_iter().collect::<Vec<_>>().join(" and ")))
    }

    fn insert_person(&mut self, person: &Person) -> Result<i64> {
        if let Some(id) = self.ids.get(&person.pid) {
            return Ok(*id);
        }
        let existing = self
            .output
            .prepare_cached("SELECT id FROM people WHERE pid = ?1")?
            .query_row([&person.pid], |row| row.get::<_, i64>(0))
            .optional()?;
        let id = if let Some(id) = existing {
            id
        } else {
            self.output
                .prepare_cached(
                    "INSERT INTO people(pid, preferred_name, kind) VALUES (?1, ?2, ?3)",
                )?
                .execute(params![person.pid, person.name, person.kind])?;
            let id = self.output.last_insert_rowid();
            let mut names = self
                .output
                .prepare_cached("INSERT INTO person_names(person_id, name) VALUES (?1, ?2)")?;
            for alias in &person.aliases {
                names.execute(params![id, alias])?;
            }
            let mut affiliations = self
                .output
                .prepare_cached("INSERT INTO person_affiliations VALUES (?1, ?2, ?3)")?;
            for name in &person.affiliations {
                affiliations.execute(params![id, name, person.affiliation_status])?;
            }
            self.report.people_written += 1;
            id
        };
        if self.ids.len() >= PERSON_CACHE_LIMIT {
            self.ids.clear();
        }
        self.ids.insert(person.pid.clone(), id);
        Ok(id)
    }

    fn publication(&mut self, subject: &str) -> Result<()> {
        self.report.publication_candidates += 1;
        let record = stage::record(self.stage, subject)?;
        if record.has_type("withdrawn") {
            self.report.note("withdrawn_publications", subject);
            return Ok(());
        }
        let Some(key) = path_id(subject, KEY) else {
            self.report.note("invalid_publication_iri", subject);
            return Ok(());
        };
        if record.values(Field::Kind).count() != 1 {
            self.report.note("conflicting_publication_types", subject);
            return Ok(());
        }
        let kind = record.first(Field::Kind).and_then(|iri| {
            iri.strip_prefix('I')
                .and_then(PublicationKind::from_bibtex_iri)
        });
        let Some(kind) = kind else {
            self.report.note("unsupported_publications", subject);
            return Ok(());
        };
        let Some(title) = scalar(&record, Field::Title, subject, self.report) else {
            self.report.note("missing_title", subject);
            return Ok(());
        };
        let Some(year) = only_number(&record, Field::Year, year) else {
            self.report.note("invalid_or_missing_year", subject);
            return Ok(());
        };
        let Some(credits) = self.credits(subject, &record)? else {
            return Ok(());
        };
        let journal = if kind == PublicationKind::Article {
            self.stream_title(&record, "journal", subject)?
                .or_else(|| scalar(&record, Field::Journal, subject, self.report))
        } else {
            None
        };
        let booktitle = if matches!(
            kind,
            PublicationKind::Inproceedings | PublicationKind::Incollection
        ) {
            self.booktitle(&record, subject)?
        } else {
            None
        };
        let school = if kind == PublicationKind::Phdthesis {
            self.school(&record, subject)?
        } else {
            None
        };
        let link = link(&record, subject, self.report);
        self.output.prepare_cached("INSERT INTO publications
            (dblp_key, kind, title, year, informal, journal, booktitle, school, volume, issue, pagination, publication_number, link_url)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)")?
            .execute(params![key, kind, title, year, record.has_type("informal"), journal, booktitle, school,
                scalar(&record, Field::Volume, subject, self.report),
                scalar(&record, Field::Issue, subject, self.report),
                scalar(&record, Field::Pages, subject, self.report),
                scalar(&record, Field::PublicationNumber, subject, self.report), link])?;
        let publication_id = self.output.last_insert_rowid();
        for credit in credits {
            let person_id = credit
                .person
                .as_deref()
                .map(|person| self.insert_person(person))
                .transpose()?;
            self.output
                .prepare_cached("INSERT INTO publication_authors VALUES (?1, ?2, ?3, ?4)")?
                .execute(params![
                    publication_id,
                    credit.position,
                    person_id,
                    credit.unresolved_name
                ])?;
        }
        self.report.publications_written += 1;
        Ok(())
    }
}

pub(crate) fn populate(
    stage: &Connection,
    output: &mut Connection,
    report: &mut ImportReport,
    progress: &mut crate::progress::Progress,
) -> Result<()> {
    output.execute_batch("BEGIN")?;
    let mut normalizer = Normalizer {
        stage,
        output,
        report,
        people: HashMap::new(),
        ids: HashMap::new(),
    };
    let mut candidates = stage.prepare("SELECT subject FROM candidates ORDER BY subject")?;
    let mut rows = candidates.query([])?;
    while let Some(row) = rows.next()? {
        let subject: String = row.get(0)?;
        normalizer.publication(&subject)?;
        if normalizer
            .report
            .publication_candidates
            .is_multiple_of(1000)
        {
            output.execute_batch("COMMIT; BEGIN")?;
            progress.count(
                normalizer.report.publication_candidates,
                "candidates",
                format_args!(
                    "{} publications retained",
                    normalizer.report.publications_written
                ),
                normalizer
                    .report
                    .publication_candidates
                    .is_multiple_of(100_000),
            );
        }
    }
    output.execute_batch("COMMIT")?;
    progress.count(
        normalizer.report.publication_candidates,
        "candidates",
        format_args!(
            "{} publications retained; normalization complete",
            normalizer.report.publications_written
        ),
        true,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn years_accept_valid_timezones_but_not_invalid_or_nonpositive_values() {
        assert_eq!(year("2026"), Some(2026));
        assert_eq!(year("2026Z"), Some(2026));
        assert_eq!(year("2026-05:30"), Some(2026));
        assert_eq!(year("2026+14:01"), None);
        assert_eq!(year("0"), None);
        assert_eq!(year("-2026"), None);
        assert_eq!(year("unknown"), None);
    }

    #[test]
    fn links_are_http_only_and_primary_then_doi_then_document() {
        assert_eq!(web_url("javascript:alert(1)"), None);
        assert_eq!(web_url("https://user:password@example.org"), None);
        assert_eq!(
            web_url("http://dx.doi.org/10.example/paper").as_deref(),
            Some("https://doi.org/10.example/paper")
        );
    }
}
