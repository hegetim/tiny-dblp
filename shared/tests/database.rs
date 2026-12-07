/* SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
 * SPDX-License-Identifier: AGPL-3.0-or-later
 */

use rusqlite::{Connection, params};
use tiny_dblp_shared::{
    database::{self, APPLICATION_ID, DatabaseError, SCHEMA_VERSION},
    model::{AffiliationStatus, BuildMetadata, PersonKind},
};

fn build() -> BuildMetadata {
    BuildMetadata {
        source_snapshot: "2026-12-01".into(),
        source_filename: "dblp-2026-12-01.nt.gz".into(),
        source_md5: "30e77551019726c87fd30cca222c4aab".into(),
        built_at: "2026-12-03T00:00:00Z".into(),
        importer_version: env!("CARGO_PKG_VERSION").into(),
    }
}

fn empty() -> Connection {
    let mut conn = Connection::open_in_memory().unwrap();
    database::initialize(&mut conn, &build()).unwrap();
    conn
}

fn add_person(conn: &Connection, pid: &str, name: &str, kind: PersonKind) -> i64 {
    conn.execute(
        "INSERT INTO people(pid, preferred_name, kind) VALUES (?1, ?2, ?3)",
        params![pid, name, kind],
    )
    .unwrap();
    let id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO person_names(person_id, name) VALUES (?1, ?2)",
        params![id, name],
    )
    .unwrap();
    id
}

fn fill(conn: &Connection) {
    let id = add_person(conn, "34/1878", "Thomas C. van Dijk", PersonKind::Person);
    conn.execute(
        "INSERT INTO person_names(person_id, name) VALUES (?1, 'Thomas van Dijk')",
        [id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO publications(id, dblp_key, kind, title, year, informal)
                  VALUES (1, 'example/paper', 'article', 'Example paper.', 2026, 0)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO publication_authors VALUES (1, 1, ?1, NULL)",
        [id],
    )
    .unwrap();
}

fn valid() -> Connection {
    let conn = empty();
    fill(&conn);
    conn
}

fn matches(conn: &Connection, expression: &str) -> Vec<i64> {
    conn.prepare(
        "SELECT DISTINCT n.person_id FROM person_name_fts
                  JOIN person_names n ON n.id = person_name_fts.rowid
                  WHERE person_name_fts MATCH ?1 ORDER BY n.person_id",
    )
    .unwrap()
    .query_map([expression], |row| row.get(0))
    .unwrap()
    .collect::<rusqlite::Result<_>>()
    .unwrap()
}

#[test]
fn implementation_matches_the_reviewed_serving_ddl() {
    let documented = include_str!("../../docs/schema.md")
        .split_once("```sql\n")
        .unwrap()
        .1
        .split_once("\n```")
        .unwrap()
        .0
        .lines()
        .filter(|line| !line.starts_with("PRAGMA "))
        .collect::<Vec<_>>()
        .join("\n");
    let implemented = include_str!("../src/schema.sql")
        .lines()
        .filter(|line| !line.starts_with("--"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(implemented.trim(), documented.trim());
}

#[test]
fn finalization_progress_reports_success_only_after_validation_and_commit() {
    let mut conn = valid();
    let mut steps = Vec::new();
    database::finalize_with_progress(&mut conn, |step| steps.push(step)).unwrap();
    assert_eq!(steps.len(), 9);
    assert!(steps.contains(&"Caching publication and author counts"));
    assert_eq!(
        steps.first(),
        Some(&"Validating foreign keys and serving data")
    );
    assert_eq!(steps.last(), Some(&"Database finalization complete"));
    assert!(conn.is_autocommit());
    assert!(database::check_ready(&conn).unwrap().complete);

    let mut invalid = valid();
    invalid.execute("DELETE FROM person_names", []).unwrap();
    steps.clear();
    assert!(database::finalize_with_progress(&mut invalid, |step| steps.push(step)).is_err());
    assert!(!steps.contains(&"Database finalization complete"));
    assert!(!database::metadata(&invalid).unwrap().complete);
}

#[test]
fn finalization_cannot_commit_a_callers_transaction() {
    let mut conn = valid();
    conn.execute_batch("BEGIN").unwrap();
    assert!(matches!(
        database::finalize(&mut conn),
        Err(DatabaseError::InTransaction)
    ));
    assert!(!conn.is_autocommit());
    conn.execute_batch("ROLLBACK").unwrap();
    assert!(!database::metadata(&conn).unwrap().complete);
}

#[test]
fn initializes_versioned_incomplete_database_and_enforces_foreign_keys() {
    let conn = empty();
    let metadata = database::metadata(&conn).unwrap();
    assert_eq!(metadata.build, build());
    assert!(!metadata.complete);
    assert_eq!(metadata.publication_count, None);
    assert_eq!(metadata.author_count, None);
    assert!(matches!(
        database::check_ready(&conn),
        Err(DatabaseError::Incomplete)
    ));
    assert_eq!(
        conn.pragma_query_value(None, "application_id", |r| r.get::<_, i32>(0))
            .unwrap(),
        APPLICATION_ID
    );
    assert_eq!(
        conn.pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0))
            .unwrap(),
        SCHEMA_VERSION
    );
    assert!(
        conn.execute(
            "INSERT INTO person_names(person_id, name) VALUES (999, 'Ghost')",
            []
        )
        .is_err()
    );
}

#[test]
fn initialization_does_not_overwrite_existing_data_or_headers() {
    let mut conn = valid();
    assert!(matches!(
        database::initialize(&mut conn, &build()),
        Err(DatabaseError::NotEmpty)
    ));
    assert_eq!(
        conn.query_row("SELECT title FROM publications", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "Example paper."
    );
    let mut foreign = Connection::open_in_memory().unwrap();
    foreign
        .execute_batch("CREATE TABLE original(value TEXT); INSERT INTO original VALUES ('keep');")
        .unwrap();
    assert!(matches!(
        database::initialize(&mut foreign, &build()),
        Err(DatabaseError::NotEmpty)
    ));
    assert_eq!(
        foreign
            .query_row("SELECT value FROM original", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "keep"
    );
    let mut stamped = Connection::open_in_memory().unwrap();
    stamped.pragma_update(None, "user_version", 5).unwrap();
    assert!(matches!(
        database::initialize(&mut stamped, &build()),
        Err(DatabaseError::NotEmpty)
    ));
}

#[test]
fn initialization_rejects_bad_metadata_and_nested_transactions() {
    let mut conn = Connection::open_in_memory().unwrap();
    let mut metadata = build();
    metadata.source_filename = "\u{2003}".into();
    assert!(matches!(
        database::initialize(&mut conn, &metadata),
        Err(DatabaseError::InvalidMetadata("source_filename"))
    ));
    assert_eq!(
        conn.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    metadata = build();
    metadata.source_md5 = "not an md5".into();
    assert!(matches!(
        database::initialize(&mut conn, &metadata),
        Err(DatabaseError::InvalidMetadata("source_md5"))
    ));
    conn.execute_batch("BEGIN").unwrap();
    assert!(matches!(
        database::initialize(&mut conn, &build()),
        Err(DatabaseError::InTransaction)
    ));
    conn.execute_batch("ROLLBACK").unwrap();
}

#[test]
fn constraints_protect_ids_types_years_and_credit_shapes() {
    let conn = valid();
    for sql in [
        "INSERT INTO people(pid, preferred_name, kind) VALUES ('34/1878', 'Different', 'person')",
        "INSERT INTO people(pid, preferred_name, kind) VALUES ('other', 'Name', 'editor')",
        "INSERT INTO person_names(person_id, name) VALUES (1, 'Thomas C. van Dijk')",
        "UPDATE publications SET kind = 'proceedings'",
        "UPDATE publications SET year = 0",
        "UPDATE publications SET year = 'invalid'",
        "UPDATE publications SET informal = 2",
        "UPDATE publications SET title = '   '",
        "UPDATE publications SET link_url = '   '",
        "INSERT INTO publication_authors VALUES (1, 1, 1, NULL)",
        "INSERT INTO publication_authors VALUES (1, 0, 1, NULL)",
        "INSERT INTO publication_authors VALUES (1, 2, NULL, NULL)",
        "INSERT INTO publication_authors VALUES (1, 2, NULL, '   ')",
        "INSERT INTO publication_authors VALUES (1, 2, 1, 'Both forms')",
        "INSERT INTO publication_authors VALUES (999, 2, 1, NULL)",
        "INSERT INTO database_metadata(id, source_snapshot, source_filename, source_md5, built_at, importer_version)
         VALUES (2, 'date', 'file', '30e77551019726c87fd30cca222c4aab', 'time', 'version')",
        "UPDATE database_metadata SET source_md5 = NULL",
        "UPDATE database_metadata SET source_md5 = 'gggggggggggggggggggggggggggggggg'",
        "UPDATE database_metadata SET publication_count = -1",
        "UPDATE database_metadata SET author_count = -1",
        "UPDATE database_metadata SET complete = 1",
    ] {
        assert!(conn.execute_batch(sql).is_err(), "should reject: {sql}");
    }
}

#[test]
fn finalized_artifact_preserves_homonyms_ordered_credits_and_diagnostics() {
    let mut conn = valid();
    let same_name = add_person(
        &conn,
        "other/pid",
        "Thomas C. van Dijk",
        PersonKind::Ambiguous,
    );
    let group = add_person(&conn, "group/pid", "Example Consortium", PersonKind::Group);
    let unknown = add_person(
        &conn,
        "unknown/pid",
        "Unknown classification",
        PersonKind::Unknown,
    );
    for (position, id) in [(7, same_name), (3, group), (8, unknown), (9, 1)] {
        conn.execute(
            "INSERT INTO publication_authors VALUES (1, ?1, ?2, NULL)",
            params![position, id],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO publication_authors VALUES (1, 5, NULL, 'Unresolved consortium')",
        [],
    )
    .unwrap();
    let report = database::finalize(&mut conn).unwrap();
    assert_eq!(report.unresolved_credits, 1);
    assert_eq!(report.duplicate_author_pid_groups, 1);
    assert_eq!(report.unknown_creator_kinds, 1);
    let metadata = database::check_ready(&conn).unwrap();
    assert!(metadata.complete);
    assert_eq!(metadata.publication_count, Some(1));
    assert_eq!(metadata.author_count, Some(4));
    let positions: Vec<i64> = conn
        .prepare("SELECT position FROM publication_authors ORDER BY position")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(positions, [1, 3, 5, 7, 8, 9]);
    assert_eq!(matches(&conn, "\"thomas\"* AND \"d\"*"), [1, same_name]);
    assert!(matches!(
        database::finalize(&mut conn),
        Err(DatabaseError::AlreadyComplete)
    ));
}

#[test]
fn fts_searches_aliases_and_diacritics_and_is_rebuilt_from_external_content() {
    let mut conn = valid();
    conn.execute(
        "INSERT INTO person_names(person_id, name) VALUES (1, 'Jürgen Müller')",
        [],
    )
    .unwrap();
    // External content is not automatically indexed.
    assert!(matches(&conn, "muller*").is_empty());
    database::finalize(&mut conn).unwrap();
    assert_eq!(matches(&conn, "MULLER*"), [1]);
    assert_eq!(matches(&conn, "\"thomas\"* AND \"d\"*"), [1]);
    assert_eq!(matches(&conn, "\"van\" AND \"dijk\""), [1]);
}

#[test]
fn former_affiliations_are_valid_only_as_fallback() {
    let mut conn = valid();
    conn.execute(
        "INSERT INTO person_affiliations VALUES (1, 'Former University', ?1)",
        [AffiliationStatus::Former],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO person_affiliations VALUES (1, 'Primary University', ?1)",
        [AffiliationStatus::Primary],
    )
    .unwrap();
    assert!(matches!(
        database::finalize(&mut conn),
        Err(DatabaseError::Validation { .. })
    ));
    assert!(!database::metadata(&conn).unwrap().complete);
    conn.execute(
        "DELETE FROM person_affiliations WHERE status = 'primary'",
        [],
    )
    .unwrap();
    database::finalize(&mut conn).unwrap();
    assert_eq!(
        conn.query_row("SELECT status FROM person_affiliations", [], |r| {
            r.get::<_, AffiliationStatus>(0)
        })
        .unwrap(),
        AffiliationStatus::Former
    );
    assert!(
        conn.query_row("SELECT rowid FROM person_affiliations", [], |r| r
            .get::<_, i64>(0))
            .is_err()
    );
}

#[test]
fn optional_metadata_and_single_link_are_preserved() {
    let mut conn = valid();
    conn.execute(
        "UPDATE publications SET link_url = ?1, volume = 'S1', issue = 'special',
                  pagination = '12:1-12:9', publication_number = 'A42'",
        ["https://doi.org/10.example/paper"],
    )
    .unwrap();
    database::finalize(&mut conn).unwrap();
    let (link, journal, pages): (String, Option<String>, String) = conn
        .query_row(
            "SELECT link_url, journal, pagination FROM publications",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(link, "https://doi.org/10.example/paper");
    assert_eq!(journal, None);
    assert_eq!(pages, "12:1-12:9");
}

#[test]
fn finalization_rejects_semantic_orphans_and_rolls_back() {
    for invalid in [
        "DELETE FROM publication_authors",
        "DELETE FROM publication_authors; INSERT INTO publication_authors VALUES (1, 1, NULL, 'Unknown')",
        "INSERT INTO people(pid, preferred_name, kind) VALUES ('orphan', 'Orphan', 'person')",
        "DELETE FROM person_names WHERE name = 'Thomas C. van Dijk'",
        "UPDATE publications SET title = char(8195)",
        "UPDATE person_names SET name = char(8195) WHERE name = 'Thomas van Dijk'",
    ] {
        let mut conn = valid();
        conn.execute_batch(invalid).unwrap();
        assert!(
            matches!(
                database::finalize(&mut conn),
                Err(DatabaseError::Validation { .. })
            ),
            "should reject: {invalid}"
        );
        assert!(!database::metadata(&conn).unwrap().complete);
        assert!(conn.is_autocommit());
        // Failed finalization did not publish an FTS index or completion marker.
        assert!(matches(&conn, "thomas*").is_empty());
    }
}

#[test]
fn cached_counts_and_fts_roll_back_on_late_finalization_failure() {
    let mut conn = valid();
    conn.execute_batch(
        "CREATE TRIGGER reject_complete BEFORE UPDATE OF complete ON database_metadata
         WHEN NEW.complete = 1 BEGIN SELECT RAISE(ABORT, 'test late failure'); END;",
    )
    .unwrap();
    let mut steps = Vec::new();
    assert!(database::finalize_with_progress(&mut conn, |step| steps.push(step)).is_err());
    assert!(steps.contains(&"Caching publication and author counts"));
    assert!(steps.contains(&"Committing finalized database"));
    let metadata = database::metadata(&conn).unwrap();
    assert!(!metadata.complete);
    assert_eq!(metadata.publication_count, None);
    assert_eq!(metadata.author_count, None);
    assert!(matches(&conn, "thomas*").is_empty());
    conn.execute_batch("DROP TRIGGER reject_complete").unwrap();
    database::finalize(&mut conn).unwrap();
    let metadata = database::check_ready(&conn).unwrap();
    assert_eq!(metadata.publication_count, Some(1));
    assert_eq!(metadata.author_count, Some(1));
}

#[test]
fn detects_foreign_key_violations_even_if_writer_disabled_enforcement() {
    let mut conn = valid();
    conn.pragma_update(None, "foreign_keys", false).unwrap();
    conn.execute(
        "INSERT INTO person_names(person_id, name) VALUES (999, 'Ghost')",
        [],
    )
    .unwrap();
    assert!(matches!(
        database::finalize(&mut conn),
        Err(DatabaseError::Validation { .. })
    ));
    assert!(!database::metadata(&conn).unwrap().complete);
}

#[test]
fn rejects_wrong_headers_missing_metadata_and_incomplete_artifacts() {
    let conn = empty();
    conn.pragma_update(None, "application_id", 1).unwrap();
    assert!(matches!(
        database::check_ready(&conn),
        Err(DatabaseError::WrongApplication { .. })
    ));
    conn.pragma_update(None, "application_id", APPLICATION_ID)
        .unwrap();
    for unsupported in [SCHEMA_VERSION - 1, SCHEMA_VERSION + 1] {
        conn.pragma_update(None, "user_version", unsupported)
            .unwrap();
        assert!(matches!(
            database::check_ready(&conn),
            Err(DatabaseError::WrongVersion { actual }) if actual == unsupported
        ));
    }
    conn.pragma_update(None, "user_version", SCHEMA_VERSION)
        .unwrap();
    conn.execute("DELETE FROM database_metadata", []).unwrap();
    assert!(matches!(
        database::check_ready(&conn),
        Err(DatabaseError::MissingMetadata)
    ));
}

#[test]
fn readonly_open_requires_existing_ready_artifact_and_allows_only_temp_writes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("database.sqlite");
    assert!(database::open_read_only(&path).is_err());
    assert!(!path.exists());
    let mut writer = Connection::open(&path).unwrap();
    database::initialize(&mut writer, &build()).unwrap();
    assert!(matches!(
        database::open_read_only(&path),
        Err(DatabaseError::Incomplete)
    ));
    fill(&writer);
    database::finalize(&mut writer).unwrap();
    drop(writer);
    let reader = database::open_read_only(&path).unwrap();
    assert!(reader.execute("DELETE FROM people", []).is_err());
    assert_eq!(matches(&reader, "thomas*"), [1]);
    reader
        .execute_batch("CREATE TEMP TABLE selected(id INTEGER); INSERT INTO selected VALUES (1)")
        .unwrap();
    assert_eq!(
        reader
            .query_row("SELECT count(*) FROM selected", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}
