/* SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
 * SPDX-License-Identifier: AGPL-3.0-or-later
 */

use super::*;
use axum::http::{HeaderMap, Method};
use rusqlite::params;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};
use tempfile::TempDir;
use tiny_dblp_shared::model::BuildMetadata;
use tower::ServiceExt;

fn fixture(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../docs/api-fixtures")
        .join(name);
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}
fn seed(extra: impl FnOnce(&Connection)) -> (TempDir, Config) {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("db.sqlite");
    let mut conn = Connection::open(&path).unwrap();
    let data = fixture("info.json");
    let d = &data["dataset"];
    database::initialize(
        &mut conn,
        &BuildMetadata {
            source_snapshot: d["snapshot"].as_str().unwrap().into(),
            source_filename: "synthetic.nt.gz".into(),
            source_md5: d["sourceMD5"].as_str().unwrap().into(),
            built_at: d["builtAt"].as_str().unwrap().into(),
            importer_version: d["importerVersion"].as_str().unwrap().into(),
        },
    )
    .unwrap();
    let bibliography = fixture("bibliography.json");
    let search = fixture("search.json");
    let mut authors: BTreeMap<String, Value> = bibliography["authorsById"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(id, value)| (id.clone(), value.clone()))
        .collect();
    for a in search["authors"].as_array().unwrap() {
        authors.insert(a["id"].as_str().unwrap().into(), a.clone());
    }
    let mut ids = BTreeMap::new();
    for (pid, a) in &authors {
        conn.execute(
            "INSERT INTO people(pid,preferred_name,kind) VALUES(?1,?2,?3)",
            params![pid, a["name"].as_str(), a["kind"].as_str()],
        )
        .unwrap();
        let id = conn.last_insert_rowid();
        ids.insert(pid.clone(), id);
        conn.execute(
            "INSERT INTO person_names(person_id,name) VALUES(?1,?2)",
            params![id, a["name"].as_str()],
        )
        .unwrap();
        if let Some(alias) = a.get("matchedName") {
            conn.execute(
                "INSERT INTO person_names(person_id,name) VALUES(?1,?2)",
                params![id, alias.as_str()],
            )
            .unwrap();
        }
        if let Some(hints) = a["affiliations"].as_array() {
            for hint in hints {
                conn.execute(
                    "INSERT INTO person_affiliations VALUES(?1,?2,?3)",
                    params![id, hint["name"].as_str(), hint["status"].as_str()],
                )
                .unwrap();
            }
        }
    }
    for p in bibliography["publications"].as_array().unwrap() {
        let string = |key: &str| p[key].as_str();
        // DBLP fallback URLs are deliberately NULL in storage.
        let link = string("url").filter(|s| !s.starts_with("https://dblp.org/rec/"));
        conn.execute(
            "INSERT INTO publications(dblp_key,kind,title,year,informal,link_url,
            journal,booktitle,school,volume,issue,pagination,publication_number)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![
                string("key"),
                string("kind"),
                string("title"),
                p["year"].as_i64(),
                p["informal"].as_bool(),
                link,
                string("journal"),
                string("booktitle"),
                string("school"),
                string("volume"),
                string("issue"),
                string("pages"),
                string("publicationNumber")
            ],
        )
        .unwrap();
        let publication = conn.last_insert_rowid();
        for (index, c) in p["authors"].as_array().unwrap().iter().enumerate() {
            let person = c["id"].as_str().map(|pid| ids[pid]);
            conn.execute(
                "INSERT INTO publication_authors VALUES(?1,?2,?3,?4)",
                params![
                    publication,
                    index as i64 * 2 + 1,
                    person,
                    c["name"].as_str()
                ],
            )
            .unwrap();
        }
    }
    // Search-only Nancy must still have a valid publication, not an orphan.
    conn.execute("INSERT INTO publications(dblp_key,kind,title,year,informal) VALUES('example/nancy-only','article','Nancy paper',2024,0)", []).unwrap();
    conn.execute(
        "INSERT INTO publication_authors VALUES(?1,1,?2,NULL)",
        params![conn.last_insert_rowid(), ids["example/nancy"]],
    )
    .unwrap();
    extra(&conn);
    database::finalize(&mut conn).unwrap();
    (
        dir,
        Config {
            database: path,
            bind: "127.0.0.1:0".parse().unwrap(),
            concurrency: 1,
            min_query_length: 3,
            search_limit: 25,
        },
    )
}
async fn request(app: &App, method: Method, path: &str) -> (StatusCode, HeaderMap, Value) {
    let response = app
        .router()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let (parts, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 1024 * 1024).await.unwrap();
    assert_eq!(parts.headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(parts.headers[header::CONTENT_TYPE], "application/json");
    (
        parts.status,
        parts.headers,
        serde_json::from_slice(&bytes).unwrap(),
    )
}
async fn get(app: &App, path: &str) -> (StatusCode, HeaderMap, Value) {
    request(app, Method::GET, path).await
}
fn roundtrip<T: DeserializeOwned + Serialize>(name: &str) {
    let value = fixture(name);
    let dto: T = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(dto).unwrap(), value, "{name}");
}

#[test]
fn wire_models_roundtrip_every_contract_fixture() {
    roundtrip::<wire::Info>("info.json");
    for name in [
        "search.json",
        "search-empty.json",
        "search-partial-truncated.json",
    ] {
        roundtrip::<wire::SearchResponse>(name);
    }
    roundtrip::<wire::Bibliography>("bibliography.json");
    for name in [
        "error-invalid-request.json",
        "error-author-not-found.json",
        "error-overloaded.json",
        "error-unavailable.json",
    ] {
        roundtrip::<wire::ErrorResponse>(name);
    }
    assert!(
        serde_json::from_value::<wire::Author>(json!({"id":"a","name":"A","kind":"robot"}))
            .is_err()
    );
}

#[tokio::test]
async fn bibliography_matches_fixture_including_duplicates_nulls_and_flat_metadata() {
    let (_dir, config) = seed(|_| {});
    let app = App::new(config).unwrap();
    let (status, _, value) = get(&app, "/api/v1/publications?author=example%2Fanna").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value, fixture("bibliography.json"));
    let pool = app.0.pool.lock().unwrap();
    assert!(pool[0].execute("DELETE FROM publications", []).is_err());
}

#[tokio::test]
async fn search_matches_fixture_aliases_homonyms_and_profiles() {
    let (_dir, config) = seed(|_| {});
    let app = App::new(config).unwrap();
    let (status, _, value) = get(&app, "/api/v1/authors?q=nancy").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value, fixture("search.json"));
    assert_eq!(
        get(&app, "/api/v1/authors?q=nonexistent").await.2,
        fixture("search-empty.json")
    );
}

#[tokio::test]
async fn unicode_literal_prefixes_gaps_alias_ties_and_caps() {
    let (_dir, config) = seed(|conn| {
        conn.execute_batch("INSERT INTO person_names(person_id,name)
            SELECT id,'Jürgen Müller' FROM people WHERE pid='example/anna';
            INSERT INTO person_names(person_id,name) SELECT id,'Thomas C. van Dijk' FROM people WHERE pid='example/anna';
            INSERT INTO person_names(person_id,name) SELECT id,'Nancy Alias' FROM people WHERE pid='example/anna';
            INSERT INTO person_names(person_id,name) SELECT id,'one two three four five six seven eight' FROM people WHERE pid='example/anna';").unwrap();
    });
    let app = App::new(config).unwrap();
    for q in ["MULLER", "Mu%CC%88ller", "d+thom", "t+c+v+d"] {
        let (status, _, v) = get(&app, &format!("/api/v1/authors?q={q}")).await;
        assert_eq!(status, StatusCode::OK, "{q}");
        assert_eq!(v["authors"][0]["id"], "example/anna", "{q}: {v}");
    }
    assert_eq!(
        get(&app, "/api/v1/authors?q=tcvd").await.2["authors"],
        json!([])
    );
    let v = get(&app, "/api/v1/authors?q=nancy").await.2;
    assert_eq!(v["authors"][2]["matchedName"], "Nancy Alias");
    let v = get(
        &app,
        "/api/v1/authors?q=one+two+three+four+five+six+seven+eight+ninth",
    )
    .await
    .2;
    assert_eq!(v["truncated"], true);
    assert_eq!(v["authors"][0]["id"], "example/anna");
    assert!(
        get(&app, "/api/v1/authors?q=+++anna+++")
            .await
            .2
            .get("truncated")
            .is_none()
    );
    // No executable FTS operators: OR/quotes/stars become literal tokens.
    assert_eq!(
        get(&app, "/api/v1/authors?q=%22+OR+%2A").await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        get(&app, "/api/v1/authors?q=anna+OR+example").await.2["authors"],
        json!([])
    );
    assert_eq!(query::searchable_length("a b"), 2);
    assert_eq!(query::searchable_length("Mu\u{308}ller"), 6);
    assert_eq!(query::searchable_length("𐐀𐐁𐐂"), 3);
    let q = "界".repeat(65);
    let encoded =
        percent_encoding::utf8_percent_encode(&q, percent_encoding::NON_ALPHANUMERIC).to_string();
    assert_eq!(
        get(&app, &format!("/api/v1/authors?q={encoded}")).await.2["truncated"],
        true
    );
}

#[tokio::test]
async fn strict_parameters_statuses_and_no_private_error_leaks() {
    let (_dir, config) = seed(|_| {});
    let app = App::new(config).unwrap();
    for path in [
        "/api/v1/authors",
        "/api/v1/authors?q=ab",
        "/api/v1/authors?q=a+b",
        "/api/v1/authors?q=anna&q=anna",
        "/api/v1/authors?q=anna&%71=anna",
        "/api/v1/authors?q=anna&limit=1",
        "/api/v1/info?x=1",
        "/readyz?x=1",
        "/api/v1/authors?q=%GG",
        "/api/v1/authors?q=%FF",
        "/api/v1/publications",
        "/api/v1/publications?author=",
        "/api/v1/publications?author=%2Fa",
        "/api/v1/publications?author=a%2F",
        "/api/v1/publications?author=a%2F%2Fb",
        "/api/v1/publications?author=https%3A%2F%2Fdblp.org%2Fpid%2Fa%2Fb",
        "/api/v1/publications?author=a%3Fb",
        "/api/v1/publications?author=a%00b",
    ] {
        let (status, _, v) = get(&app, path).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {v}");
        assert_eq!(v["error"]["code"], "invalid_request");
        assert!(!v.to_string().contains("sqlite"));
    }
    assert_eq!(
        get(&app, "/api/v1/publications?author=example%2Fabsent")
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(get(&app, "/unknown").await.2["error"]["code"], "not_found");
    let (status, headers, v) = request(&app, Method::POST, "/api/v1/info").await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(headers[header::ALLOW], "GET, HEAD");
    assert_eq!(v["error"]["code"], "method_not_allowed");
}

#[tokio::test]
async fn cached_info_readiness_and_overload_include_response_buffers() {
    let (_dir, config) = seed(|_| {});
    let app = App::new(config).unwrap();
    let held = app
        .router()
        .oneshot(
            Request::builder()
                .uri("/api/v1/authors?q=nancy")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let (status, headers, v) = get(&app, "/api/v1/authors?q=nancy").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(headers[header::RETRY_AFTER], "1");
    assert_eq!(v, fixture("error-overloaded.json"));
    assert_eq!(get(&app, "/readyz").await.2, fixture("ready.json"));
    let (status, _, v) = get(&app, "/api/v1/info").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["dataset"]["publicationCount"], 6);
    assert_eq!(v["dataset"]["authorCount"], 5);
    assert_eq!(v["search"], fixture("info.json")["search"]);
    drop(held);
    assert_eq!(get(&app, "/api/v1/authors?q=nancy").await.0, StatusCode::OK);
    app.stop();
    assert_eq!(
        get(&app, "/readyz").await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        get(&app, "/api/v1/info").await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
}

#[tokio::test]
async fn limits_fail_bibliographies_atomically_and_mark_partial_search() {
    let (_dir, config) = seed(|_| {});
    for limits in [
        Limits {
            publications: 1,
            ..Limits::default()
        },
        Limits {
            credits: 1,
            ..Limits::default()
        },
        Limits {
            working_bytes: 100,
            ..Limits::default()
        },
        Limits {
            response_bytes: 100,
            ..Limits::default()
        },
        Limits {
            bibliography_time: Duration::ZERO,
            ..Limits::default()
        },
    ] {
        let app = App::with_limits(config.clone(), limits).unwrap();
        let (status, _, v) = get(&app, "/api/v1/publications?author=example%2Fanna").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{v}");
        assert_eq!(v["error"]["code"], "unavailable");
        assert!(v.get("publications").is_none());
    }
    for limits in [
        Limits {
            search_candidates: 1,
            ..Limits::default()
        },
        Limits {
            search_time: Duration::ZERO,
            ..Limits::default()
        },
    ] {
        let app = App::with_limits(config.clone(), limits).unwrap();
        let (status, _, v) = get(&app, "/api/v1/authors?q=nancy").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(v["partial"], true);
        assert_eq!(get(&app, "/readyz").await.0, StatusCode::OK);
    }
}

#[tokio::test]
async fn cancelled_handlers_keep_worker_capacity_until_completion() {
    let (_dir, config) = seed(|_| {});
    let app = App::new(config).unwrap();
    let started = Arc::new(AtomicBool::new(false));
    let flag = started.clone();
    let (release, wait) = std::sync::mpsc::channel();
    let clone = app.clone();
    let task = tokio::spawn(async move {
        clone
            .run(move |_, _| {
                flag.store(true, Ordering::SeqCst);
                wait.recv().unwrap();
                Ok(b"{}".to_vec())
            })
            .await
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !started.load(Ordering::SeqCst) {
        assert!(std::time::Instant::now() < deadline, "worker did not start");
        tokio::task::yield_now().await;
    }
    task.abort();
    let _ = task.await;
    assert_eq!(
        get(&app, "/api/v1/authors?q=nancy").await.0,
        StatusCode::TOO_MANY_REQUESTS
    );
    release.send(()).unwrap();
    while app.0.slots.available_permits() == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "worker capacity was not released"
        );
        tokio::task::yield_now().await;
    }
    assert_eq!(get(&app, "/api/v1/authors?q=nancy").await.0, StatusCode::OK);
}

#[tokio::test]
async fn interruption_resets_connection_and_fatal_errors_change_readiness() {
    let (_dir, config) = seed(|conn| {
        let id: i64 = conn
            .query_row("SELECT id FROM people WHERE pid='example/anna'", [], |r| {
                r.get(0)
            })
            .unwrap();
        for i in 0..2000 {
            conn.execute(
                "INSERT INTO person_names(person_id,name) VALUES(?1,?2)",
                params![id, format!("Deadline alias {i}")],
            )
            .unwrap();
        }
    });
    let app = App::with_limits(
        config,
        Limits {
            search_time: Duration::from_nanos(1),
            ..Limits::default()
        },
    )
    .unwrap();
    let (status, _, value) = get(&app, "/api/v1/authors?q=deadline").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["partial"], true);
    assert_eq!(
        get(&app, "/api/v1/publications?author=example%2Fanna")
            .await
            .2,
        fixture("bibliography.json")
    );
    let response = app
        .run(|_, _| {
            Err(Error::Database(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
                Some("private database details".into()),
            )))
        })
        .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        get(&app, "/readyz").await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
}

#[tokio::test]
async fn configured_search_settings_and_result_cap_are_respected() {
    let (_dir, mut config) = seed(|_| {});
    config.min_query_length = 5;
    config.search_limit = 1;
    let app = App::new(config).unwrap();
    let info = get(&app, "/api/v1/info").await.2;
    assert_eq!(info["search"]["minQueryLength"], 5);
    assert_eq!(info["search"]["resultLimit"], 1);
    assert_eq!(
        get(&app, "/api/v1/authors?q=anna").await.0,
        StatusCode::BAD_REQUEST
    );
    let value = get(&app, "/api/v1/authors?q=nancy").await.2;
    assert_eq!(value["authors"].as_array().unwrap().len(), 1);
    assert!(value.get("hasMore").is_none());
    assert!(value.get("partial").is_none());
    assert!(value.get("truncated").is_none());
}

#[test]
fn startup_rejects_old_incomplete_and_missing_databases() {
    let (_dir, mut config) = seed(|_| {});
    let conn = Connection::open(&config.database).unwrap();
    conn.pragma_update(None, "user_version", 1).unwrap();
    assert!(App::new(config.clone()).is_err());
    conn.pragma_update(None, "user_version", 2).unwrap();
    conn.execute("UPDATE database_metadata SET complete=0", [])
        .unwrap();
    assert!(App::new(config.clone()).is_err());
    config.database.set_file_name("missing.sqlite");
    assert!(App::new(config.clone()).is_err());
    assert!(!config.database.exists());
}

#[tokio::test]
#[ignore = "requires local dev-v2 artifact"]
async fn real_dev_database_bibliographies_and_search() {
    let config = Config {
        database: "/workspace/data/dblp/output/development-v2.sqlite".into(),
        bind: "127.0.0.1:0".parse().unwrap(),
        concurrency: 2,
        min_query_length: 3,
        search_limit: 25,
    };
    let app = App::new(config).unwrap();
    for (pid, count) in [("250/0548", 13), ("34/1878", 54)] {
        let (status, _, v) = get(&app, &format!("/api/v1/publications?author={pid}")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(v["publications"].as_array().unwrap().len(), count);
    }
    let (status, _, v) = get(&app, "/api/v1/authors?q=d+thom").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        v["authors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["id"] == "34/1878")
    );
}
