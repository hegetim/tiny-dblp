/* SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
 * SPDX-License-Identifier: AGPL-3.0-or-later
 */

//! Creation, offline finalization, and cheap read-only startup checks.
//! RDF retention/normalization policies belong to the importer, not this module.

use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};

use crate::model::{BuildMetadata, DatabaseMetadata};

pub const APPLICATION_ID: i32 = 0x5444_4250;
pub const SCHEMA_VERSION: i32 = 2;
const SCHEMA: &str = include_str!("schema.sql");

type Result<T> = std::result::Result<T, DatabaseError>;

#[derive(Debug, thiserror::Error)]
pub enum DatabaseError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error("database initialization requires an empty, unversioned main database")]
    NotEmpty,
    #[error("this operation must run outside an existing transaction")]
    InTransaction,
    #[error("could not enable SQLite foreign-key enforcement")]
    ForeignKeysDisabled,
    #[error("not a Tiny DBLP database: application_id is {actual:#x}")]
    WrongApplication { actual: i32 },
    #[error("unsupported schema version {actual}; expected {SCHEMA_VERSION}")]
    WrongVersion { actual: i32 },
    #[error("database build metadata is missing")]
    MissingMetadata,
    #[error("invalid build metadata: {0}")]
    InvalidMetadata(&'static str),
    #[error("database build is incomplete")]
    Incomplete,
    #[error("database has already been finalized")]
    AlreadyComplete,
    #[error("database validation failed ({check}): {rows} offending row(s)")]
    Validation { check: String, rows: i64 },
    #[error("SQLite integrity check failed: {0}")]
    Integrity(String),
}

/// Nonfatal conditions for the importer to include in its diagnostics.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ValidationReport {
    pub unresolved_credits: i64,
    /// Number of (publication, PID) groups containing repeated credits.
    pub duplicate_author_pid_groups: i64,
    pub unknown_creator_kinds: i64,
}

fn outside_transaction(conn: &Connection) -> Result<()> {
    if !conn.is_autocommit() {
        return Err(DatabaseError::InTransaction);
    }
    Ok(())
}

fn enable_foreign_keys(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "foreign_keys", true)?;
    if !conn.pragma_query_value(None, "foreign_keys", |row| row.get::<_, bool>(0))? {
        return Err(DatabaseError::ForeignKeysDisabled);
    }
    Ok(())
}

fn validate_metadata(build: &BuildMetadata) -> Result<()> {
    for (field, value) in [
        ("source_snapshot", &build.source_snapshot),
        ("source_filename", &build.source_filename),
        ("built_at", &build.built_at),
        ("importer_version", &build.importer_version),
    ] {
        if value.trim().is_empty() {
            return Err(DatabaseError::InvalidMetadata(field));
        }
    }
    let md5 = &build.source_md5;
    if md5.len() != 32 || !md5.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(DatabaseError::InvalidMetadata("source_md5"));
    }
    Ok(())
}

fn verify_header(conn: &Connection) -> Result<()> {
    let actual = conn.pragma_query_value(None, "application_id", |row| row.get(0))?;
    if actual != APPLICATION_ID {
        return Err(DatabaseError::WrongApplication { actual });
    }
    let actual = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if actual != SCHEMA_VERSION {
        return Err(DatabaseError::WrongVersion { actual });
    }
    Ok(())
}

/// Atomically create the schema and incomplete marker. Never overwrite an artifact.
/// The caller supplies timestamp/snapshot strings in their documented formats.
/// Foreign-key enforcement is enabled for this connection, not globally for a file.
pub fn initialize(conn: &mut Connection, build: &BuildMetadata) -> Result<()> {
    outside_transaction(conn)?;
    validate_metadata(build)?;
    enable_foreign_keys(conn)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let occupied: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%')",
        [],
        |row| row.get(0),
    )?;
    let application: i32 = tx.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let version: i32 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if occupied || application != 0 || version != 0 {
        return Err(DatabaseError::NotEmpty);
    }
    tx.execute_batch(SCHEMA)?;
    tx.pragma_update(None, "application_id", APPLICATION_ID)?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.execute(
        "INSERT INTO database_metadata
         (id, source_snapshot, source_filename, source_md5, built_at, importer_version)
         VALUES (1, ?1, ?2, ?3, ?4, ?5)",
        params![
            build.source_snapshot,
            build.source_filename,
            build.source_md5,
            build.built_at,
            build.importer_version
        ],
    )?;
    tx.commit()?;
    Ok(())
}

/// Read build metadata and verify the database header, without a full data scan.
pub fn metadata(conn: &Connection) -> Result<DatabaseMetadata> {
    verify_header(conn)?;
    let metadata = conn
        .query_row(
            "SELECT source_snapshot, source_filename, source_md5, built_at,
                importer_version, complete, publication_count, author_count
             FROM database_metadata WHERE id = 1",
            [],
            |row| {
                Ok(DatabaseMetadata {
                    build: BuildMetadata {
                        source_snapshot: row.get(0)?,
                        source_filename: row.get(1)?,
                        source_md5: row.get(2)?,
                        built_at: row.get(3)?,
                        importer_version: row.get(4)?,
                    },
                    complete: row.get(5)?,
                    publication_count: row.get(6)?,
                    author_count: row.get(7)?,
                })
            },
        )
        .optional()?
        .ok_or(DatabaseError::MissingMetadata)?;
    validate_metadata(&metadata.build)?;
    for (field, count) in [
        ("publication_count", metadata.publication_count),
        ("author_count", metadata.author_count),
    ] {
        if count.is_some_and(|value| value < 0) || (metadata.complete && count.is_none()) {
            return Err(DatabaseError::InvalidMetadata(field));
        }
    }
    Ok(metadata)
}

/// Cheap startup/readiness validation. Full integrity checking is an offline task.
pub fn check_ready(conn: &Connection) -> Result<DatabaseMetadata> {
    let metadata = metadata(conn)?;
    if !metadata.complete {
        return Err(DatabaseError::Incomplete);
    }
    Ok(metadata)
}

/// Open an existing, finalized artifact without CREATE or write permissions.
/// Does not set query_only: callers may still use request-local TEMP tables.
pub fn open_read_only(path: impl AsRef<Path>) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    enable_foreign_keys(&conn)?;
    check_ready(&conn)?;
    Ok(conn)
}

fn require_zero(conn: &Connection, check: &str, sql: &str) -> Result<()> {
    let rows = conn.query_row(sql, [], |row| row.get(0))?;
    if rows != 0 {
        return Err(DatabaseError::Validation {
            check: check.into(),
            rows,
        });
    }
    Ok(())
}

fn validate_content(conn: &Connection) -> Result<()> {
    require_zero(
        conn,
        "foreign keys",
        "SELECT count(*) FROM pragma_foreign_key_check",
    )?;
    for (check, sql) in [
        ("publication without author credits",
         "SELECT count(*) FROM publications p WHERE NOT EXISTS
          (SELECT 1 FROM publication_authors a WHERE a.publication_id = p.id)"),
        ("publication without a resolved author",
         "SELECT count(*) FROM publications p WHERE NOT EXISTS
          (SELECT 1 FROM publication_authors a WHERE a.publication_id = p.id AND a.person_id IS NOT NULL)"),
        ("person without an authored publication",
         "SELECT count(*) FROM people p WHERE NOT EXISTS
          (SELECT 1 FROM publication_authors a WHERE a.person_id = p.id)"),
        ("preferred name missing from aliases",
         "SELECT count(*) FROM people p WHERE NOT EXISTS
          (SELECT 1 FROM person_names n WHERE n.person_id = p.id AND n.name = p.preferred_name)"),
        ("former affiliation retained alongside primary hints",
         "SELECT count(*) FROM person_affiliations f WHERE f.status = 'former' AND EXISTS
          (SELECT 1 FROM person_affiliations p WHERE p.person_id = f.person_id AND p.status = 'primary')"),
    ] {
        require_zero(conn, check, sql)?;
    }
    // SQLite trim() only handles ASCII spaces. Keep Unicode-blank source strings
    // out as well, without installing application-specific SQL functions.
    for (table, column) in [
        ("people", "pid"),
        ("people", "preferred_name"),
        ("person_names", "name"),
        ("person_affiliations", "name"),
        ("publications", "dblp_key"),
        ("publications", "title"),
        ("publication_authors", "unresolved_name"),
        ("publications", "link_url"),
    ] {
        let mut statement = conn.prepare(&format!(
            "SELECT {column} FROM {table} WHERE {column} IS NOT NULL"
        ))?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            if row.get::<_, String>(0)?.trim().is_empty() {
                return Err(DatabaseError::Validation {
                    check: format!("blank {table}.{column}"),
                    rows: 1,
                });
            }
        }
    }
    Ok(())
}

/// Validate relational content, build/check FTS, collect statistics, and atomically
/// mark complete. On error all finalization changes roll back and complete stays 0.
/// Does not perform RDF-level checks (withdrawal, signature agreement, URL choice).
/// Those require source data and are the importer's responsibility.
pub fn finalize(conn: &mut Connection) -> Result<ValidationReport> {
    finalize_with_progress(conn, |_| {})
}

/// Like [`finalize`], with observational messages before expensive steps and a
/// completion message after commit. This library does not write progress itself.
pub fn finalize_with_progress(
    conn: &mut Connection,
    mut progress: impl FnMut(&'static str),
) -> Result<ValidationReport> {
    outside_transaction(conn)?;
    enable_foreign_keys(conn)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if metadata(&tx)?.complete {
        return Err(DatabaseError::AlreadyComplete);
    }
    progress("Validating foreign keys and serving data");
    validate_content(&tx)?;
    progress("Collecting diagnostic counts");
    let report = ValidationReport {
        unresolved_credits: tx.query_row(
            "SELECT count(*) FROM publication_authors WHERE person_id IS NULL",
            [],
            |row| row.get(0),
        )?,
        duplicate_author_pid_groups: tx.query_row(
            "SELECT count(*) FROM (SELECT publication_id, person_id FROM publication_authors
             WHERE person_id IS NOT NULL GROUP BY person_id, publication_id HAVING count(*) > 1)",
            [],
            |row| row.get(0),
        )?,
        unknown_creator_kinds: tx.query_row(
            "SELECT count(*) FROM people WHERE kind = 'unknown'",
            [],
            |row| row.get(0),
        )?,
    };
    progress("Caching publication and author counts");
    tx.execute_batch(
        "UPDATE database_metadata SET
         publication_count = (SELECT count(*) FROM publications),
         author_count = (SELECT count(*) FROM people) WHERE id = 1;",
    )?;
    progress("Building author-name FTS index");
    tx.execute_batch("INSERT INTO person_name_fts(person_name_fts) VALUES ('rebuild');")?;
    progress("Checking author-name FTS index");
    tx.execute_batch(
        "INSERT INTO person_name_fts(person_name_fts, rank) VALUES ('integrity-check', 1);",
    )?;
    progress("Collecting SQLite query statistics (ANALYZE)");
    tx.execute_batch("ANALYZE;")?;
    progress("Checking SQLite integrity");
    let integrity: String = tx.query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?;
    if integrity != "ok" {
        return Err(DatabaseError::Integrity(integrity));
    }
    progress("Committing finalized database");
    tx.execute("UPDATE database_metadata SET complete = 1 WHERE id = 1", [])?;
    tx.commit()?;
    progress("Database finalization complete");
    Ok(report)
}
