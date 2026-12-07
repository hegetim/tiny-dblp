<!-- SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de> -->
<!-- SPDX-License-Identifier: CC-BY-SA-4.0 -->

# API v1 fixtures

These hand-authored JSON documents illustrate the [agreed wire contract](../api.md)
and are consumed by Rust service serialization/HTTP tests, not captured from
production. Author identities,
affiliations, publications, and example.org links are synthetic, not assertions
about actual DBLP records. `info.json` uses the real first-import provenance and
counts as a concrete desired metadata example; that original schema-1 full
artifact is left unchanged. A separate schema-2 full rebuild has since completed;
see [import results](../import.md#full-snapshot-v2-benchmark). The fixture retains
illustrative first-import provenance rather than describing the current serving
artifact. Its totals do not describe the synthetic bibliography in this directory.

| Fixture | HTTP | Purpose |
| --- | --- | --- |
| `info.json` | 200 | Required checksum/counts and actual search settings |
| `search.json` | 200 | Homonyms, ambiguous identity, former hints, alias explanation |
| `search-empty.json` | 200 | Ordinary no matches, no optional flags |
| `search-partial-truncated.json` | 200 | Both input shortening and best-effort processing flags |
| `bibliography.json` | 200 | All publication/creator kinds, dictionary references, repeated PID, unresolved credit, joined schools, raw metadata, DBLP fallback |
| `error-invalid-request.json` | 400 | Minimal code/message with optional details |
| `error-author-not-found.json` | 404 | Unknown identity, no replacement |
| `error-overloaded.json` | 429 | Also requires response header `Retry-After: 1` |
| `error-unavailable.json` | 503 | Readiness failure or inability to serve a complete bibliography |
| `ready.json` | 200 | Cached readiness success |

All application responses use `Cache-Control: no-store`; HTTP headers are not
embedded as fake JSON fields. Messages are illustrative human-readable text,
not extra machine-readable enums. Compare parsed JSON, not member ordering or
whitespace.

Rust tests in `service/src/tests.rs` consume these examples for wire-model
roundtrips and HTTP responses from synthetic schema-2 databases. The implemented
TypeScript adapter has also been checked with these examples through Playwright,
alongside real full-v2 browser checks. No frontend unit-test framework was added.
Checks cover referential integrity, profile/core consistency, ordering, omission
rules, and frontend membership deduplication. Do not silently replace source
credits with deduplicated bibliography data. Do not expect fuzzy matching or
custom ranking tiers. Types are maintained by hand; this is not schema-generation
machinery.

## Shared input-boundary cases

- `a b`: 2 minimum-length characters, although 3 total code points.
- `Müller`: 6 minimum-length characters; `Mu\u0308ller`: also 6, despite the
  additional combining mark in its code-point length. Here `\u0308` denotes an
  actual combining diaeresis for the test, not six literal escape characters.
- `𐐀𐐁𐐂`: 3 letter/code points, 6 JavaScript UTF-16 code units, 12 UTF-8 bytes.
- 64 copies of `界`: allowed length cap of 64 code points, despite 192 UTF-8 bytes;
  the 65th copy is truncated. Linguistic word counts are not assumed for FTS5.
- Nine whitespace-separated Latin words: only the first eight tokens are used.
- Trimming outer whitespace alone does not set `truncated`.
- Minimum length is checked after both input caps; an effective too-short query
  is HTTP 400, not a successful empty search.
