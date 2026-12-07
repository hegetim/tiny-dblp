/* SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
 * SPDX-License-Identifier: AGPL-3.0-or-later
 */

use std::{fs, io::Write, path::Path, process::Command};

use flate2::{Compression, write::GzEncoder};
use rusqlite::Connection;
use tempfile::TempDir;
use tiny_dblp_setup::{ImportOptions, ImportReport, import};
use tiny_dblp_shared::{database, model::BuildMetadata};

const FIXTURE: &str = include_str!("fixtures/features.nt");

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

fn options(dir: &TempDir) -> ImportOptions {
    ImportOptions {
        input: dir.path().join("source.nt.gz"),
        output: dir.path().join("output.sqlite"),
        staging_dir: dir.path().join("staging"),
        metadata: BuildMetadata {
            source_snapshot: "2026-12-01".into(),
            source_filename: "source.nt.gz".into(),
            source_md5: "00000000000000000000000000000000".into(),
            built_at: "2026-12-03T00:00:00Z".into(),
            importer_version: env!("CARGO_PKG_VERSION").into(),
        },
    }
}

fn write_input(options: &mut ImportOptions, bytes: &[u8]) {
    fs::write(&options.input, bytes).unwrap();
    options.metadata.source_md5 = format!("{:x}", md5::compute(bytes));
}

fn run(text: &str) -> (TempDir, ImportOptions, ImportReport, Connection) {
    let dir = TempDir::new().unwrap();
    let mut options = options(&dir);
    write_input(&mut options, &gzip(text.as_bytes()));
    let report = import(&options).unwrap();
    let conn = database::open_read_only(&options.output).unwrap();
    let metadata = database::metadata(&conn).unwrap();
    assert_eq!(metadata.build.source_md5, options.metadata.source_md5);
    assert_eq!(
        metadata.publication_count,
        Some(report.publications_written as i64)
    );
    assert_eq!(metadata.author_count, Some(report.people_written as i64));
    assert_eq!(fs::read_dir(&options.staging_dir).unwrap().count(), 0);
    (dir, options, report, conn)
}

fn strings(conn: &Connection, sql: &str) -> Vec<String> {
    conn.prepare(sql)
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn snapshot(conn: &Connection) -> Vec<Vec<Vec<String>>> {
    [
        "people",
        "person_names",
        "person_affiliations",
        "publications",
        "publication_authors",
    ]
    .into_iter()
    .map(|table| {
        let mut query = conn
            .prepare(&format!("SELECT * FROM {table} ORDER BY 1, 2"))
            .unwrap();
        let columns = query.column_count();
        query
            .query_map([], |row| {
                (0..columns)
                    .map(|i| Ok(format!("{:?}", row.get_ref(i)?)))
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    })
    .collect()
}

#[test]
fn imports_supported_types_names_roles_affiliations_and_single_links() {
    let (_dir, _options, report, conn) = run(FIXTURE);
    assert_eq!(report.publications_written, 4);
    assert_eq!(report.people_written, 4);
    assert_eq!(report.unresolved_credits, 1);
    assert_eq!(report.duplicate_author_pid_groups, 1);
    assert_eq!(report.unknown_creator_kinds, 1);
    assert_eq!(report.diagnostics["withdrawn_publications"], 1);
    assert_eq!(report.diagnostics["unsupported_publications"], 1);
    assert_eq!(report.diagnostics["missing_authors"], 1);
    assert_eq!(report.diagnostics["invalid_or_missing_year"], 1);
    assert_eq!(report.diagnostics["preferred_name_fallback"], 1);
    assert_eq!(report.diagnostics["invalid_link"], 1);
    assert_eq!(
        strings(&conn, "SELECT pid FROM people ORDER BY pid"),
        ["example/a", "example/b", "example/group", "example/unknown"]
    );
    assert_eq!(
        strings(&conn, "SELECT kind FROM publications ORDER BY dblp_key"),
        ["article", "incollection", "inproceedings", "phdthesis"]
    );
    assert_eq!(
        strings(
            &conn,
            "SELECT title FROM publications WHERE dblp_key = 'example/paper'"
        ),
        ["A \"quoted\" Ünicode title."]
    );
    assert_eq!(strings(&conn, "SELECT p.preferred_name FROM publication_authors a JOIN people p ON p.id=a.person_id
        JOIN publications b ON b.id=a.publication_id WHERE b.dblp_key='example/paper' ORDER BY a.position"),
        ["Jürgen Müller", "Jürgen Müller", "Resolved Consortium", "Unknown Classification", "Jürgen Müller"]);
    let positions: Vec<i64> = conn
        .prepare(
            "SELECT a.position FROM publication_authors a JOIN publications p
            ON p.id=a.publication_id WHERE p.dblp_key='example/paper' ORDER BY a.position",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(positions, [1, 3, 5, 7, 9, 10]);
    assert_eq!(
        strings(
            &conn,
            "SELECT unresolved_name FROM publication_authors WHERE person_id IS NULL"
        ),
        ["Unresolved Consortium"]
    );
    assert_eq!(
        strings(
            &conn,
            "SELECT name || ':' || status FROM person_affiliations ORDER BY name"
        ),
        ["Current University:primary", "Former University:former"]
    );
    assert_eq!(
        strings(
            &conn,
            "SELECT name FROM person_affiliations WHERE name LIKE '%Unknown%'"
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        strings(&conn, "SELECT kind FROM people WHERE pid='example/b'"),
        ["ambiguous"]
    );
    assert_eq!(
        strings(&conn, "SELECT kind FROM people WHERE pid='example/group'"),
        ["group"]
    );
    assert_eq!(
        strings(
            &conn,
            "SELECT booktitle FROM publications WHERE dblp_key='example/paper'"
        ),
        ["Proceedings Container"]
    );
    assert_eq!(
        strings(
            &conn,
            "SELECT school FROM publications WHERE kind='phdthesis'"
        ),
        ["Current University"]
    );
    assert_eq!(
        strings(
            &conn,
            "SELECT journal FROM publications WHERE dblp_key='example/article'"
        ),
        ["Current Journal"]
    );
    assert_eq!(
        strings(
            &conn,
            "SELECT link_url FROM publications WHERE link_url IS NOT NULL ORDER BY dblp_key"
        ),
        [
            "https://doi.org/10.example/article",
            "https://publisher.example/primary",
            "https://doi.org/10.example/thesis"
        ]
    );
    assert_eq!(
        conn.query_row(
            "SELECT link_url FROM publications WHERE dblp_key='example/optional'",
            [],
            |r| r.get::<_, Option<String>>(0)
        )
        .unwrap(),
        None
    );
    assert_eq!(
        strings(
            &conn,
            "SELECT volume || ':' || issue || ':' || pagination || ':' || publication_number
            FROM publications WHERE dblp_key='example/article'"
        ),
        ["S1:special:12:1-12:9:A42"]
    );
    assert!(
        conn.query_row(
            "SELECT informal FROM publications WHERE dblp_key='example/paper'",
            [],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
    assert_eq!(
        strings(
            &conn,
            "SELECT DISTINCT p.pid FROM person_name_fts f JOIN person_names n ON n.id=f.rowid
            JOIN people p ON p.id=n.person_id WHERE person_name_fts MATCH 'muller*' ORDER BY p.pid"
        ),
        ["example/a", "example/b"]
    );
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name IN ('facts','candidates')",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert!(database::check_ready(&conn).unwrap().complete);
}

#[test]
fn arbitrary_order_and_duplicate_triples_produce_identical_database_content() {
    let (_a, _options_a, report_a, conn_a) = run(FIXTURE);
    let mut lines: Vec<_> = FIXTURE.lines().rev().collect();
    lines.extend(FIXTURE.lines().take(10));
    let shuffled = lines.join("\n") + "\n";
    let (_b, _options_b, report_b, conn_b) = run(&shuffled);
    assert_eq!(snapshot(&conn_a), snapshot(&conn_b));
    assert_eq!(report_a.facts_staged, report_b.facts_staged);
    assert_eq!(report_a.diagnostics, report_b.diagnostics);
    assert_eq!(report_b.triples_read, report_a.triples_read + 10);
}

#[test]
fn concatenated_gzip_members_are_read_as_one_graph() {
    let dir = TempDir::new().unwrap();
    let mut options = options(&dir);
    let mut members = gzip(FIXTURE.as_bytes());
    members.extend(gzip(FIXTURE.as_bytes()));
    write_input(&mut options, &members);
    let report = import(&options).unwrap();
    assert_eq!(report.publications_written, 4);
    assert_eq!(report.triples_read as usize, FIXTURE.lines().count() * 2);
}

#[test]
fn md5_covers_compressed_bytes_and_mismatch_never_publishes() {
    let dir = TempDir::new().unwrap();
    let mut options = options(&dir);
    let compressed = gzip(FIXTURE.as_bytes());
    write_input(&mut options, &compressed);
    let actual = options.metadata.source_md5.clone();
    // A checksum of the RDF text is not the checksum of the source .gz file.
    options.metadata.source_md5 = format!("{:x}", md5::compute(FIXTURE.as_bytes()));
    assert_ne!(options.metadata.source_md5, actual);
    let error = format!("{:#}", import(&options).unwrap_err());
    assert!(error.contains("MD5 mismatch"), "{error}");
    assert!(error.contains(&actual), "{error}");
    assert!(!options.output.exists());
    assert_eq!(fs::read_dir(&options.staging_dir).unwrap().count(), 0);
    assert!(!fs::read_dir(dir.path()).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".tiny-dblp-build-")
    }));
    // Hex case is irrelevant; all original bytes still match this expectation.
    options.metadata.source_md5 = actual.to_ascii_uppercase();
    import(&options).unwrap();
    let conn = database::open_read_only(&options.output).unwrap();
    assert_eq!(
        database::metadata(&conn).unwrap().build.source_md5,
        options.metadata.source_md5
    );
}

#[test]
fn malformed_or_empty_md5_is_rejected_before_parsing() {
    for invalid in [String::new(), "bad".into(), "g".repeat(32), "0".repeat(31)] {
        let dir = TempDir::new().unwrap();
        let mut options = options(&dir);
        write_input(&mut options, b"not even gzip");
        options.metadata.source_md5 = invalid;
        let error = format!("{:#}", import(&options).unwrap_err());
        assert!(error.contains("source_md5"), "{error}");
        assert!(!options.output.exists());
        assert_eq!(fs::read_dir(&options.staging_dir).unwrap().count(), 0);
    }
}

#[test]
fn cli_requires_expected_md5() {
    let dir = TempDir::new().unwrap();
    let options = options(&dir);
    let output = Command::new(env!("CARGO_BIN_EXE_tiny-dblp-setup"))
        .arg("--input")
        .arg(&options.input)
        .arg("--output")
        .arg(&options.output)
        .arg("--staging-dir")
        .arg(&options.staging_dir)
        .args(["--snapshot", "2026-12-01"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--source-md5"));
    assert!(!options.output.exists());
    assert!(!options.staging_dir.exists());
}

#[test]
fn signature_conflicts_skip_publications_without_leaving_orphan_people() {
    for (from, to, diagnostic) in [
        (
            "_:repeat <https://dblp.org/rdf/schema#signatureOrdinal> \"9\"",
            "_:repeat <https://dblp.org/rdf/schema#signatureOrdinal> \"3\"",
            "conflicting_author_ordinals",
        ),
        (
            "_:a <https://dblp.org/rdf/schema#signaturePublication> <https://dblp.org/rec/example/paper>",
            "_:a <https://dblp.org/rdf/schema#signaturePublication> <https://dblp.org/rec/example/wrong>",
            "signature_publication_mismatch",
        ),
        (
            "<https://dblp.org/rec/example/paper> <https://dblp.org/rdf/schema#authoredBy> <https://dblp.org/pid/example/group> .",
            "",
            "authorship_signature_mismatch",
        ),
    ] {
        let changed = FIXTURE.replace(from, to);
        assert_ne!(changed, FIXTURE);
        let (_dir, _options, report, conn) = run(&changed);
        assert_eq!(report.publications_written, 3);
        assert_eq!(report.people_written, 2);
        assert_eq!(report.diagnostics[diagnostic], 1);
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM publications WHERE dblp_key='example/paper'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }
}

fn expect_failure(bytes: Vec<u8>, message: &str) {
    let dir = TempDir::new().unwrap();
    let mut options = options(&dir);
    write_input(&mut options, &bytes);
    let error = import(&options).unwrap_err();
    assert!(format!("{error:#}").contains(message), "{error:#}");
    assert!(!options.output.exists());
    assert_eq!(fs::read_dir(&options.staging_dir).unwrap().count(), 0);
    assert!(!fs::read_dir(dir.path()).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".tiny-dblp")
    }));
}

#[test]
fn parse_errors_truncation_empty_data_and_unnameable_pids_never_publish() {
    expect_failure(
        gzip(format!("{FIXTURE}\nthis is not RDF\n").as_bytes()),
        "N-Triples",
    );
    let mut truncated = gzip(FIXTURE.as_bytes());
    truncated.truncate(truncated.len() - 8);
    expect_failure(truncated, "gzip integrity");
    expect_failure(gzip(b""), "no valid supported publications");
    let no_name = FIXTURE.lines().filter(|line| !line.starts_with("<https://dblp.org/pid/example/group> <https://dblp.org/rdf/schema#primaryCreatorName>"))
        .collect::<Vec<_>>().join("\n") + "\n";
    expect_failure(
        gzip(no_name.as_bytes()),
        "neither a usable preferred name nor an alias",
    );
}

#[test]
fn invalid_credit_structure_is_rejected_before_loading_unused_profiles() {
    let fixture = FIXTURE.lines().filter(|line| !line.starts_with("<https://dblp.org/pid/example/group> <https://dblp.org/rdf/schema#primaryCreatorName>"))
        .collect::<Vec<_>>().join("\n") + "\n";
    let fixture = fixture.replace(
        "_:repeat <https://dblp.org/rdf/schema#signatureOrdinal> \"9\"",
        "_:repeat <https://dblp.org/rdf/schema#signatureOrdinal> \"3\"",
    );
    let (_dir, _options, report, _conn) = run(&fixture);
    assert_eq!(report.publications_written, 3);
    assert_eq!(report.diagnostics["conflicting_author_ordinals"], 1);
}

#[test]
fn blank_node_group_is_a_nullable_credit_not_a_fabricated_pid() {
    let fixture = format!(
        "{FIXTURE}\n{}\n{}\n{}\n{}\n",
        "<https://dblp.org/rec/example/paper> <https://dblp.org/rdf/schema#authoredBy> _:anonymousGroup .",
        "_:unresolved <https://dblp.org/rdf/schema#signatureCreator> _:anonymousGroup .",
        "_:anonymousGroup <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <https://dblp.org/rdf/schema#Group> .",
        "_:anonymousGroup <https://dblp.org/rdf/schema#primaryCreatorName> \"Unresolved Consortium\" ."
    );
    let (_dir, _options, report, conn) = run(&fixture);
    assert_eq!(report.unresolved_credits, 1);
    assert_eq!(report.people_written, 4);
    assert_eq!(
        strings(
            &conn,
            "SELECT unresolved_name FROM publication_authors WHERE person_id IS NULL"
        ),
        ["Unresolved Consortium"]
    );
}

#[test]
fn all_unresolved_publications_are_diagnosed_and_not_published() {
    let fixture = format!(
        "{FIXTURE}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n",
        "<https://dblp.org/rec/example/all-unresolved> <https://dblp.org/rdf/schema#bibtexType> <http://purl.org/net/nknouf/ns/bibtex#Article> .",
        "<https://dblp.org/rec/example/all-unresolved> <https://dblp.org/rdf/schema#title> \"Unresolved\" .",
        "<https://dblp.org/rec/example/all-unresolved> <https://dblp.org/rdf/schema#yearOfPublication> \"2026\" .",
        "<https://dblp.org/rec/example/all-unresolved> <https://dblp.org/rdf/schema#hasSignature> _:onlyUnknown .",
        "_:onlyUnknown <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <https://dblp.org/rdf/schema#AuthorSignature> .",
        "_:onlyUnknown <https://dblp.org/rdf/schema#signaturePublication> <https://dblp.org/rec/example/all-unresolved> .",
        "_:onlyUnknown <https://dblp.org/rdf/schema#signatureOrdinal> \"1\" ."
    );
    let fixture = fixture
        + "_:onlyUnknown <https://dblp.org/rdf/schema#signatureDblpName> \"Unknown Consortium\" .\n";
    let (_dir, _options, report, _conn) = run(&fixture);
    assert_eq!(report.publications_written, 4);
    assert_eq!(report.diagnostics["no_resolved_authors"], 1);
}

#[test]
fn optional_link_fallback_and_conflicting_primaries_are_deterministic() {
    let fixture = format!(
        "{FIXTURE}\n{}\n{}\n",
        "<https://dblp.org/rec/example/optional> <https://dblp.org/rdf/schema#documentPage> <https://publisher.example/only-document> .",
        "<https://dblp.org/rec/example/paper> <https://dblp.org/rdf/schema#primaryDocumentPage> <https://a.example/primary> ."
    );
    let (_dir, _options, report, conn) = run(&fixture);
    assert_eq!(
        strings(
            &conn,
            "SELECT link_url FROM publications WHERE dblp_key='example/optional'"
        ),
        ["https://publisher.example/only-document"]
    );
    assert_eq!(
        strings(
            &conn,
            "SELECT link_url FROM publications WHERE dblp_key='example/paper'"
        ),
        ["https://a.example/primary"]
    );
    assert_eq!(report.diagnostics["conflicting_primary_links"], 1);
}

#[test]
fn legacy_primary_affiliation_is_preferred_over_former_hints() {
    let fixture = FIXTURE.to_owned()
        + "<https://dblp.org/pid/example/b> <https://dblp.org/rdf/schema#primaryAffiliation> \"Legacy Primary\" .\n";
    let (_dir, _options, _report, conn) = run(&fixture);
    assert_eq!(
        strings(
            &conn,
            "SELECT a.name || ':' || a.status FROM person_affiliations a JOIN people p ON p.id=a.person_id WHERE p.pid='example/b'"
        ),
        ["Legacy Primary:primary"]
    );
}

#[test]
fn multiple_linked_schools_are_joined_sorted_and_deduplicated() {
    let fixture = format!(
        "{FIXTURE}\n{}\n{}\n{}\n{}\n{}\n{}\n",
        "<https://dblp.org/rec/example/thesis> <https://dblp.org/rdf/schema#thesisAcceptedBy> <https://dblp.org/inst/z> .",
        "<https://dblp.org/rec/example/thesis> <https://dblp.org/rdf/schema#thesisAcceptedBy> <https://dblp.org/inst/a> .",
        "<https://dblp.org/rec/example/thesis> <https://dblp.org/rdf/schema#thesisAcceptedBy> <https://dblp.org/inst/duplicate> .",
        "<https://dblp.org/inst/z> <https://dblp.org/rdf/schema#primaryInstitutionName> \"Z University\" .",
        "<https://dblp.org/inst/a> <https://dblp.org/rdf/schema#primaryInstitutionName> \"A University\" .",
        "<https://dblp.org/inst/duplicate> <https://dblp.org/rdf/schema#primaryInstitutionName> \"A University\" ."
    );
    let (_dir, _options, report, conn) = run(&fixture);
    assert_eq!(
        strings(
            &conn,
            "SELECT school FROM publications WHERE kind='phdthesis'"
        ),
        ["A University and Current University and Z University"]
    );
    assert_eq!(report.diagnostics["multiple_schools_joined"], 1);
    assert!(!report.diagnostics.contains_key("conflicting_school_values"));
}

#[test]
fn multiple_legacy_schools_are_joined_when_no_institution_name_is_available() {
    let fixture = FIXTURE.lines().filter(|line| !line.starts_with("<https://dblp.org/rec/example/thesis> <https://dblp.org/rdf/schema#thesisAcceptedBy>"))
        .collect::<Vec<_>>().join("\n") + "\n";
    let fixture = fixture
        + "<https://dblp.org/rec/example/thesis> <https://dblp.org/rdf/schema#thesisAcceptedBySchool> \"Alpha School\" .\n";
    let (_dir, _options, report, conn) = run(&fixture);
    assert_eq!(
        strings(
            &conn,
            "SELECT school FROM publications WHERE kind='phdthesis'"
        ),
        ["Alpha School and Legacy School"]
    );
    assert_eq!(report.diagnostics["multiple_schools_joined"], 1);
}

#[test]
fn existing_output_is_never_overwritten() {
    let dir = TempDir::new().unwrap();
    let options = options(&dir);
    fs::write(&options.input, gzip(FIXTURE.as_bytes())).unwrap();
    fs::write(&options.output, b"keep this file").unwrap();
    assert!(
        import(&options)
            .unwrap_err()
            .to_string()
            .contains("already exists")
    );
    assert_eq!(fs::read(&options.output).unwrap(), b"keep this file");
    assert!(!options.staging_dir.exists());
}

#[test]
fn diagnostics_have_bounded_examples_per_category() {
    let mut fixture = FIXTURE.to_owned();
    for i in 0..100 {
        fixture += &format!(
            "<https://example.org/{i}> <https://dblp.org/rdf/schema#authoredBy> \"not a resource\" .\n"
        );
    }
    let (_dir, _options, report, _conn) = run(&fixture);
    assert_eq!(report.diagnostics["invalid_fact_shape"], 100);
    assert_eq!(report.examples["invalid_fact_shape"].len(), 3);
    assert!(report.examples.contains_key("withdrawn_publications"));
}

#[test]
fn cli_progress_stays_on_stderr_and_json_report_is_unchanged() {
    let dir = TempDir::new().unwrap();
    let mut options = options(&dir);
    write_input(&mut options, &gzip(FIXTURE.as_bytes()));
    let output = Command::new(env!("CARGO_BIN_EXE_tiny-dblp-setup"))
        .arg("--input")
        .arg(&options.input)
        .arg("--output")
        .arg(&options.output)
        .arg("--staging-dir")
        .arg(&options.staging_dir)
        .args(["--snapshot", "2026-12-01", "--source-md5"])
        .arg(&options.metadata.source_md5)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["publications_written"], 4);
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(log.contains("[elapsed "));
    assert!(log.contains("triples/s (phase average)"));
    assert!(log.contains("candidates/s (phase average)"));
    let mut previous = 0;
    for message in [
        "Reading and staging",
        "Verifying compressed input MD5",
        "Compressed input MD5 verified",
        "Building publication candidate list",
        "Normalizing supported publications",
        "Validating foreign keys",
        "Caching publication and author counts",
        "Building author-name FTS index",
        "Checking author-name FTS index",
        "Collecting SQLite query statistics",
        "Checking SQLite integrity",
        "Committing finalized database",
        "Database finalization complete",
        "Closing, syncing, and publishing",
        "Published 4 publications",
    ] {
        let position = log
            .find(message)
            .unwrap_or_else(|| panic!("missing {message}: {log}"));
        assert!(position >= previous, "out of order: {message}");
        previous = position;
    }
}

#[test]
fn cli_help_and_invalid_snapshot() {
    let binary = env!("CARGO_BIN_EXE_tiny-dblp-setup");
    let help = Command::new(binary).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("--staging-dir"));
    let dir = TempDir::new().unwrap();
    let options = options(&dir);
    let output = Command::new(binary)
        .args(["--input", "nonexistent", "--output"])
        .arg(&options.output)
        .arg("--staging-dir")
        .arg(&options.staging_dir)
        .args(["--snapshot", "2026-02-31", "--source-md5"])
        .arg(&options.metadata.source_md5)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("valid YYYY-MM-DD"));
    assert!(!options.output.exists());
}

#[test]
#[ignore = "requires local real-data fixtures; optionally set TINY_DBLP_TEST_DATA"]
fn development_graphs_match() {
    let data = std::env::var_os("TINY_DBLP_TEST_DATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| Path::new("/workspace/data/dblp/development").into());
    let mut results = Vec::new();
    for name in ["development.nt.gz", "development-shuffled.nt.gz"] {
        let dir = TempDir::new().unwrap();
        let mut options = options(&dir);
        options.input = data.join(name);
        options.metadata.source_filename = name.into();
        options.metadata.source_md5 =
            format!("{:x}", md5::compute(fs::read(&options.input).unwrap()));
        let report = import(&options).unwrap();
        assert_eq!(report.publications_written, 117);
        assert_eq!(report.people_written, 248);
        assert_eq!(report.unresolved_credits, 0);
        assert_eq!(report.diagnostics["withdrawn_publications"], 2);
        let conn = database::open_read_only(&options.output).unwrap();
        let metadata = database::metadata(&conn).unwrap();
        assert_eq!(metadata.publication_count, Some(117));
        assert_eq!(metadata.author_count, Some(248));
        assert_eq!(metadata.build.source_md5, options.metadata.source_md5);
        for (pid, expected) in [("250/0548", 13), ("34/1878", 54)] {
            let count: i64 = conn
                .query_row(
                    "SELECT count(DISTINCT a.publication_id) FROM people p
                JOIN publication_authors a ON a.person_id=p.id WHERE p.pid=?1",
                    [pid],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(count, expected);
        }
        results.push(snapshot(&conn));
    }
    assert_eq!(results[0], results[1]);
}
