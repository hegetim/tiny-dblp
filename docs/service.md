<!-- SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de> -->
<!-- SPDX-License-Identifier: CC-BY-SA-4.0 -->

# Running the JSON service

`tiny-dblp-service` implements the [API v1 contract](api.md) using Axum and bundled
SQLite/FTS5. The frontend adapter is separate follow-up work. No XML, RDF parser,
TLS stack, external SQLite server, or runtime download is required for serving.

## Local development

From the workspace root:

```sh
cargo build --release -p tiny-dblp-service
TINY_DBLP_DB=/workspace/data/dblp/output/development-v2.sqlite \
  target/release/tiny-dblp-service
```

The default listener is `127.0.0.1:8080`. Use `TINY_DBLP_BIND=0.0.0.0:8080` only
when intentional container/network exposure is needed. Stop with SIGINT or
SIGTERM; both initiate graceful shutdown. Stderr records the triggering signal
and a completion message after draining.

```sh
curl -i http://127.0.0.1:8080/readyz
curl -s http://127.0.0.1:8080/api/v1/info
curl -sG --data-urlencode 'q=thom d' http://127.0.0.1:8080/api/v1/authors
curl -sG --data-urlencode 'author=34/1878' http://127.0.0.1:8080/api/v1/publications
```

`--help` lists settings; `--version` reports the package version. Other command
arguments are rejected. There is no configuration file.

## Environment

| Variable | Default | Meaning |
| --- | --- | --- |
| `TINY_DBLP_DB` | Required | Path to an existing, complete schema-2 artifact |
| `TINY_DBLP_BIND` | `127.0.0.1:8080` | Numeric listener socket address |
| `TINY_DBLP_CONCURRENCY` | `2` | Expensive-request/response slots and read-only connections; accepted range 1–8 |
| `TINY_DBLP_MIN_QUERY_LENGTH` | `3` | Minimum Unicode letter/number count; accepted range 1–64 |
| `TINY_DBLP_SEARCH_LIMIT` | `25` | Maximum distinct author hits; accepted range 1–100 |

Invalid settings fail startup. `/api/v1/info` publishes active search settings,
including the fixed 64-code-point and 8-token input caps. Request parameters
cannot override limits. Default concurrency is deliberately conservative; raising
it changes the process memory/CPU envelope and needs measurement.

Schema-1, incomplete, incompatible, and missing databases are rejected. Nothing
is migrated, created, or modified in the main database. All pool connections
must see the same build metadata at startup. Stop the service before manually
replacing the immutable artifact. Full integrity scans stay in setup, not startup
or readiness requests.

## Read-only queries and admission

SQLite main connections use read-only open flags, a **16 MiB cache per worker**,
and disabled mmap. Connection-local TEMP tables are permitted with a 4 MiB temp
cache; larger temporary work may spill to files instead of consuming unbounded
RAM. Ordinary query-token/publication-ID work is tiny. The importer cache
settings do not carry into this service.

A semaphore admits expensive requests without an unbounded queue; excess load
gets 429 `overloaded` with `Retry-After: 1`. SQLite and response serialization run
on blocking workers, not async executor threads. Permits remain held while a
cancelled HTTP handler's blocking job finishes, and then follow serialized bytes
until HTTP buffers release them. Slow consumers cannot bypass the expensive
response-memory admission bound simply by letting the query finish.

`/api/v1/info` serves cached startup metadata/settings, including counts from
`database_metadata`. `/readyz` serves cached readiness and remains usable when
expensive slots are occupied. Known fatal SQLite corruption/I/O/open failures
mark readiness false; ordinary overload, validation errors, and per-request
limits do not. Unexpected failures are logged privately; search text is not
logged. No extra tracing/diagnostic-ID framework is used.

## Search implementation

- Tokenize the bounded input with a tiny TEMP FTS5 index and `fts5vocab`, using
  exactly `unicode61 remove_diacritics 2`. No unsafe tokenizer FFI or separately
  approximated Unicode tokenizer is needed.
- When there are more than eight tokens, bounded prefix probes locate the ninth
  token's original-text boundary. This preserves original letter/number counting
  after truncation. Ordinary names require only one TEMP tokenization.
- Generate quoted literal token-prefix expressions joined by AND. SQL parameters
  bind the expression; users cannot inject SQL or unrestricted FTS query syntax.
- Read bounded alias candidates with native FTS5 BM25 scores, then retain the
  best name per PID and sort by the agreed score/preferred-name/PID/alias rules.
- Fetch affiliation hints for selected hits in one bulk query. Do not query extra
  hits solely for a total or `hasMore` indicator.

The initial implementation caps work at **5,000 alias candidates** and uses a
**500 ms SQLite execution budget**. Candidate/budget exhaustion yields available
results with `partial: true`; this may include an empty list. Candidate selection
is bounded before global ranking, so flagged results do **not** promise the global
best hits. A conservative `partial` flag is possible when the candidate cap is
reached exactly. The ordinary result cap alone does not set it.

Execution budgets use SQLite progress callbacks, not a hard end-to-end network
deadline; blocking filesystem operations or work inside a virtual-table call may
not stop immediately. Interrupted statements are not restarted. Progress hooks
are reset before pool reuse. Unexpected database failures are errors, not partial
success. These guardrails need full-artifact benchmarking, not more promises
based on the tiny development graph.

## Complete bibliographies and memory bounds

Look up the requested profile, materialize its distinct publication IDs in a
bounded TEMP table, and bulk-read publications/ordered credits. There is no
per-publication or per-coauthor application query loop. `authorsById` stores each
resolved identity once; shared PID allocations back repeated references. Arrays
preserve source credit order, duplicates, and null unresolved entries. Publication
order and flat optional-field omission match the contract.

Initial engineering guardrails (not additional wire guarantees):

| Guardrail | Initial limit |
| --- | --- |
| Selected publications | 10,000 |
| Credit rows | 1,000,000 |
| Accounted construction memory | 64 MiB per expensive request |
| Serialized JSON body | 64 MiB per expensive request |
| Bibliography SQLite execution budget | 10 seconds |
| Application URI transport bound | 8 KiB, before semantic query truncation |

Construction accounting includes estimated vector/map/node overhead as well as
text, but is not a hard RSS cap. SQLite also limits individual row/text size.
Serialization writes into a bounded buffer; an oversized response is rejected
before sending successful response headers. A bibliography exceeding any limit
returns 503 `unavailable`, never a partial successful publication list. No
publication streaming initially. Limits should be tuned on real large
bibliographies before claiming the approximately 1 GB serving target is met.

## Reverse proxy

The frontend and backend have different origins. Example mapping:

```text
https://hegetim.uber.space/tiny-dblp/api/v1/authors
                    -> http://127.0.0.1:8080/api/v1/authors
```

Strip only the deployment prefix `/tiny-dblp`, retaining `/api/v1/...`. Map an
unversioned public readiness path separately if one is exposed. The frontend's
build-time API base should be
`https://hegetim.uber.space/tiny-dblp/api/v1/`.

Configure HTTPS, JSON compression, and CORS in the proxy, not Rust. In particular:

- Allow origin `https://publines.github.io`.
- Expose `Retry-After` for cross-origin browser code.
- Handle any required preflight OPTIONS requests at the proxy.
- Preserve `Cache-Control: no-store`; no ETags/conditional requests initially.
- Set connection, header/body, idle, and write timeouts/rate limits in the proxy.
  The Rust worker semaphore is not a substitute for public transport protection.

Standard GET/HEAD are supported; unsupported methods and unknown service routes
use the agreed JSON errors. Low-level HTTP/proxy failures can have other bodies;
the future frontend must not assume every failed fetch contains application JSON.

## Tests and first smoke check

```sh
cargo test --workspace --all-targets
cargo test -p tiny-dblp-service real_dev_database_bibliographies_and_search -- --ignored
cargo clippy --workspace --all-targets -- -D warnings
```

Service tests consume the shared JSON fixtures and create their own temporary
schema-2 databases. They cover aliases/homonyms, ranking ties, Unicode/literal
queries, truncation, minimums, parameter errors, dictionary references, all
publication/creator kinds, duplicate/unresolved credits, response limits,
interruption cleanup, cancellation, overload, cached probes, and startup rejection.
The ignored test reads the local `development-v2.sqlite` artifact without changes.

The release binary was also tested over TCP against that artifact: counts
117/248, Tim Hegemann 13 publications, Thomas C. van Dijk 54 publications, and
`thom d` finds the latter. A 120-request/10-client development smoke burst returned
85 successful responses and 35 intentional 429s with default two-slot admission;
no unexpected failures. Observed peak RSS was about 7.2 MiB. The process exited
cleanly on SIGTERM, and the database file was unchanged. These observations are
**not a full-snapshot performance or memory benchmark**. No server is left running
by that smoke test.
