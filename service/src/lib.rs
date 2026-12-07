/* SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
 * SPDX-License-Identifier: AGPL-3.0-or-later
 */

pub mod config;
mod error;
mod query;
pub mod wire;

use anyhow::{Context, Result, ensure};
use axum::{
    Router,
    body::{Body, Bytes},
    extract::{Request, State},
    http::{StatusCode, Uri, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use config::{Config, Limits};
use error::Error;
use rusqlite::Connection;
use std::{
    io::{self, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tiny_dblp_shared::database;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use wire::{Dataset, ErrorCode, Info};

#[derive(Clone)]
pub struct App(Arc<Inner>);
struct Inner {
    ready: AtomicBool,
    pool: Mutex<Vec<Connection>>,
    slots: Arc<Semaphore>,
    limits: Limits,
    settings: wire::SearchSettings,
    info: Bytes,
}
struct Lease {
    app: App,
    conn: Option<Connection>,
}
impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(mut conn) = self.conn.take() {
            if let Err(error) = query::clear_deadline(&mut conn) {
                self.app.stop();
                eprintln!("could not reset database worker: {error}");
                return;
            }
            self.app
                .0
                .pool
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(conn);
        }
    }
}

/// The semaphore permit follows the actual byte buffer, including HTTP buffers
/// and slow clients, not just the handler future. A cancelled HTTP handler also
/// cannot release capacity while its blocking SQLite job is still running.
struct ResponseBytes {
    bytes: Vec<u8>,
    _permit: OwnedSemaphorePermit,
}
impl AsRef<[u8]> for ResponseBytes {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

struct BoundedWriter {
    bytes: Vec<u8>,
    limit: usize,
}
impl Write for BoundedWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let needed = self
            .bytes
            .len()
            .checked_add(data.len())
            .filter(|&n| n <= self.limit)
            .ok_or_else(|| io::Error::other("response size limit"))?;
        if needed > self.bytes.capacity() {
            let target = needed
                .max(self.bytes.capacity().saturating_mul(2))
                .min(self.limit);
            self.bytes
                .try_reserve_exact(target - self.bytes.len())
                .map_err(io::Error::other)?;
        }
        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn encode(value: &impl serde::Serialize, limit: usize) -> std::result::Result<Vec<u8>, Error> {
    let mut writer = BoundedWriter {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut writer, value).map_err(|_| Error::Limit)?;
    Ok(writer.bytes)
}
fn json_response(bytes: impl Into<Body>) -> Response {
    let mut response = Response::new(bytes.into());
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json"),
    );
    response
}

impl App {
    pub fn new(config: Config) -> Result<Self> {
        Self::with_limits(config, Limits::default())
    }
    /// Also used to exercise resource exhaustion deterministically in tests.
    pub fn with_limits(config: Config, limits: Limits) -> Result<Self> {
        config.validate()?;
        ensure!(
            limits.response_bytes > 0 && limits.working_bytes > 0,
            "byte budgets must be positive"
        );
        let settings = config.search_settings();
        let mut pool = Vec::new();
        let mut metadata = None;
        for _ in 0..config.concurrency {
            let conn = database::open_read_only(&config.database)
                .context("opening ready read-only database")?;
            let current = database::metadata(&conn)?;
            ensure!(
                metadata.as_ref().is_none_or(|first| first == &current),
                "database changed during startup; stop service before replacing artifacts"
            );
            metadata = Some(current);
            query::initialize(&conn, &limits)
                .context("initializing connection-local query workspace")?;
            pool.push(conn);
        }
        let metadata = metadata.context("empty connection pool")?;
        let info = Info {
            dataset: Dataset {
                snapshot: metadata.build.source_snapshot,
                built_at: metadata.build.built_at,
                source_md5: metadata.build.source_md5,
                importer_version: metadata.build.importer_version,
                publication_count: metadata
                    .publication_count
                    .context("missing publication count")?,
                author_count: metadata.author_count.context("missing author count")?,
            },
            search: settings.clone(),
        };
        Ok(Self(Arc::new(Inner {
            ready: AtomicBool::new(true),
            pool: Mutex::new(pool),
            slots: Arc::new(Semaphore::new(config.concurrency)),
            limits,
            settings,
            info: Bytes::from(serde_json::to_vec(&info)?),
        })))
    }
    pub fn router(&self) -> Router {
        Router::new()
            .route("/api/v1/info", get(info))
            .route("/api/v1/authors", get(search))
            .route("/api/v1/publications", get(bibliography))
            .route("/readyz", get(ready))
            .fallback(|| async {
                Error::Api(
                    StatusCode::NOT_FOUND,
                    ErrorCode::NotFound,
                    "Endpoint not found.",
                    None,
                )
            })
            .method_not_allowed_fallback(|| async {
                Error::Api(
                    StatusCode::METHOD_NOT_ALLOWED,
                    ErrorCode::MethodNotAllowed,
                    "Method not allowed.",
                    None,
                )
            })
            .layer(middleware::from_fn(headers_and_bounds))
            .with_state(self.clone())
    }
    pub fn stop(&self) {
        self.0.ready.store(false, Ordering::Relaxed);
    }
    fn check(&self) -> std::result::Result<(), Error> {
        if self.0.ready.load(Ordering::Relaxed) {
            Ok(())
        } else {
            Err(Error::unavailable())
        }
    }
    async fn run<F>(&self, work: F) -> Response
    where
        F: FnOnce(&mut Connection, &Inner) -> std::result::Result<Vec<u8>, Error> + Send + 'static,
    {
        if let Err(e) = self.check() {
            return e.into_response();
        }
        let permit = match self.0.slots.clone().try_acquire_owned() {
            Ok(permit) => permit,
            Err(_) => {
                return Error::Api(
                    StatusCode::TOO_MANY_REQUESTS,
                    ErrorCode::Overloaded,
                    "Too many concurrent requests.",
                    None,
                )
                .into_response();
            }
        };
        let app = self.clone();
        let result = tokio::task::spawn_blocking(move || {
            let conn = app.0.pool.lock().unwrap_or_else(|e| e.into_inner()).pop();
            let mut lease = Lease {
                app: app.clone(),
                conn,
            };
            let result = match lease.conn.as_mut() {
                Some(conn) => work(conn, &app.0),
                None => Err(Error::internal()),
            };
            if result.as_ref().is_err_and(Error::fatal) {
                app.stop();
            }
            // Return the DB connection before HTTP transmission; retain the
            // capacity permit until response bytes have actually been dropped.
            drop(lease);
            (result, permit)
        })
        .await;
        match result {
            Ok((Ok(bytes), permit)) => {
                json_response(Body::from(Bytes::from_owner(ResponseBytes {
                    bytes,
                    _permit: permit,
                })))
            }
            Ok((Err(error), _permit)) => error.into_response(),
            Err(error) => {
                self.stop();
                eprintln!("database worker failed: {error}");
                Error::internal().into_response()
            }
        }
    }
}

async fn headers_and_bounds(request: Request, next: Next) -> Response {
    let mut response = if request.uri().to_string().len() > 8192 {
        Error::invalid("Request URI exceeds transport size limit.", "query").into_response()
    } else {
        next.run(request).await
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

/// Strict decoding, including percent escapes and UTF-8. Never silently replace
/// malformed bytes, and reject repetitions after decoding parameter names.
fn parameter(uri: &Uri, expected: Option<&str>) -> std::result::Result<Option<String>, Error> {
    fn decode(text: &str) -> std::result::Result<String, Error> {
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                if i + 2 >= bytes.len()
                    || !bytes[i + 1].is_ascii_hexdigit()
                    || !bytes[i + 2].is_ascii_hexdigit()
                {
                    return Err(Error::invalid("Malformed query encoding.", "query"));
                }
                i += 3;
            } else {
                i += 1;
            }
        }
        percent_encoding::percent_decode_str(&text.replace('+', " "))
            .decode_utf8()
            .map(|s| s.into_owned())
            .map_err(|_| Error::invalid("Malformed UTF-8 query.", "query"))
    }
    let mut result = None;
    for pair in uri
        .query()
        .unwrap_or("")
        .split('&')
        .filter(|s| !s.is_empty())
    {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = decode(key)?;
        if expected != Some(key.as_str()) {
            return Err(Error::invalid("Unknown query parameter.", &key));
        }
        if result.is_some() {
            return Err(Error::invalid("Repeated query parameter.", &key));
        }
        result = Some(decode(value)?);
    }
    if let Some(key) = expected
        && result.is_none()
    {
        return Err(Error::invalid("Missing query parameter.", key));
    }
    Ok(result)
}
async fn info(State(app): State<App>, uri: Uri) -> std::result::Result<Response, Error> {
    parameter(&uri, None)?;
    app.check()?;
    Ok(json_response(Body::from(app.0.info.clone())))
}
async fn ready(State(app): State<App>, uri: Uri) -> std::result::Result<Response, Error> {
    parameter(&uri, None)?;
    app.check()?;
    Ok(json_response(Body::from(r#"{"status":"ready"}"#)))
}
async fn search(State(app): State<App>, uri: Uri) -> std::result::Result<Response, Error> {
    let raw = parameter(&uri, Some("q"))?.expect("required parameter checked");
    Ok(app
        .run(move |conn, state| {
            encode(
                &query::search(conn, &raw, &state.settings, &state.limits)?,
                state.limits.response_bytes,
            )
        })
        .await)
}
async fn bibliography(State(app): State<App>, uri: Uri) -> std::result::Result<Response, Error> {
    let pid = parameter(&uri, Some("author"))?.expect("required parameter checked");
    if !query::valid_pid(&pid) {
        return Err(Error::invalid("Invalid bare DBLP PID.", "author"));
    }
    Ok(app
        .run(move |conn, state| {
            encode(
                &query::bibliography(conn, &pid, &state.limits)?,
                state.limits.response_bytes,
            )
        })
        .await)
}

#[cfg(test)]
mod tests;
