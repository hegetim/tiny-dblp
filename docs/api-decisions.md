<!-- SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de> -->
<!-- SPDX-License-Identifier: CC-BY-SA-4.0 -->

# API decision register

This records the decisions for the tiny-dblp/Publines JSON contract. All 46 main
questions have been answered; [api.md](api.md) consolidates the agreements and
[API fixtures](api-fixtures/README.md) illustrate them. The original provisional
API sketch has been superseded. The ranking tie-break found during the audit
is also settled below; implementation/benchmark details are separate work.

The decisions were collected one question at a time, deriving dependent choices
and skipping questions made irrelevant by earlier answers. Reopen settled choices
only for a reason, and do not silently treat recommendations as agreements. Keep
`api.md` and the fixtures in sync with any subsequent decisions.

## Already agreed: do not reopen without a reason

- A purpose-built, public, unauthenticated JSON API; no XML or DBLP API emulation.
- Author search and by-author bibliography retrieval; health/readiness reporting.
- DBLP PIDs and publication keys are external identities. SQLite integer keys
  stay private. Never merge identities by name or invent replacement PIDs.
- Preferred names for resolved identities throughout. Search includes aliases,
  returns one result per PID, and distinguishes homonyms.
- Ambiguous identities remain usable ordinary author objects, with an additive
  warning; affiliation hints are the initial disambiguation information.
- Multiple primary affiliations, otherwise explicitly former affiliations; return
  status separately from the name. The client labels former hints appropriately.
- Default search result limit 25 and minimum query length 3, configurable through
  service environment variables. Token behavior must allow `thomas d` to find
  `Thomas C. van Dijk`. V1 uses prefix/alias matching; typo tolerance is deferred,
  not an implemented or scheduled feature.
- Return the complete supported bibliography, without pagination or silent
  truncation. Unknown/removed PIDs produce an explicit error, never a substitute
  identity. Valid finalized artifacts retain no people without publications.
- Supported kinds: article, inproceedings, incollection, phdthesis. Withdrawn
  publications and editor-only credits are excluded during import.
- Preserve ordered source author credits, including repeated PIDs at different
  positions. Unresolved credits have `id: null` and retain their source names.
  They are not navigable identities or storyline members.
- Storyline membership/coauthor counts use unique non-null PIDs per publication.
  Filtering and storyline algorithms stay in the frontend initially.
- Optional metadata does not invalidate a publication. Storage preserves textual
  pagination, article numbers, volume, and issue rather than forcing integers.
- Distinct school names are joined with ` and ` by current imports; older
  artifacts retain their historical single-school selection.
- One selected external publication link, with a constructed DBLP fallback when
  no external link exists. No alternate external-link collection is needed.
- TLS and CORS are handled by a reverse proxy. Bound resource use; overload uses
  HTTP 429. Native resource budgets and configuration internals are not wire
  protocol decisions.
- Existing Publines shared links should remain usable where practical. Runtime
  frontend API-base configuration and automatic identity redirects are not goals.

## Decision checklist

The main decisions are recorded below. The Rust service now implements them;
see `service.md` for operational defaults/tests. Q41 is an initial policy that
may be revisited after practical testing. The frontend adapter and Playwright
smoke checks are implemented; no frontend unit-test framework was added.

### Routes and common representation

- **Q01 — Versioning — decided:** use `/api/v1/...`. Future incompatible API
  versions can coexist; protocol versions are independent of dataset snapshots.
- **Q02 — Search route — decided:** `GET /api/v1/authors?q=...`.
- **Q03 — Bibliography route — decided:**
  `GET /api/v1/publications?author=250/0548`; transport the PID unchanged in a
  query parameter, avoiding slash-sensitive path routing.
- **Q04 — PID input — decided:** accept bare PIDs only, not full DBLP profile
  URLs. Apply minimal structural validation: reject empty values, whitespace or
  control characters, `?`, `#`, leading/trailing slashes, and empty slash-separated
  components. Do not enforce numeric groups or a fixed segment count. Preserve
  case and leading zeros; a structurally valid but absent PID is unknown, not
  malformed.
- **Q05 — Query parameter strictness — decided:** reject unknown or repeated
  query parameters with a structured client error, even if repeated values are
  identical. The exact error envelope and HTTP status are decided separately.
- **Q06 — Response envelopes — decided:** search returns `{"authors": [...]}`;
  bibliography lookup returns `{"author": {...}, "publications": [...]}`,
  including the requested author's profile. Do not return bare arrays.
- **Q07 — Naming — decided:** use camelCase for JSON fields. Author identity
  and display name fields are `id` and `name`: resolved IDs are DBLP PIDs and
  resolved names are preferred names; unresolved credits use `id: null` and
  their source names.
- **Q08 — Missing values — decided:** omit unavailable optional fields, matching
  TypeScript optional-property (`?`) semantics. Retain the agreed explicit
  `id: null` exception for unresolved credits. Return empty collections as `[]`,
  not omitted fields or `null`.
- **Q09 — Dataset provenance — decided:** `GET /api/v1/info` returns a `dataset`
  object containing `snapshot`, `builtAt`, mandatory `sourceMD5`, `importerVersion`,
  `publicationCount`, and `authorCount`. Cache the final retained publication and
  author counts in `database_metadata`, not through request-time table scans.
  Q21 additionally requires a sibling `search` settings object. Setup must compute
  the actual compressed `.nt.gz` input's MD5 and match it
  against the required supplied expected checksum before publication; abort on
  mismatch.
- **Q10 — Compatibility — decided:** additive response fields are allowed
  within v1; clients ignore unknown fields. Removing fields, changing their types,
  or introducing new enum values requires a new API version. Enums are closed.

### Author and search-hit objects

- **Q11 — Creator classification — decided:** expose `kind` only, with the
  closed values `person`, `group`, `ambiguous`, and `unknown`. Do not add a
  redundant `ambiguous` boolean. `kind: "ambiguous"` triggers the warning;
  classification remains additive to ordinary `id`/`name` fields.
- **Q12 — Affiliation scope — decided:** include affiliation hints on search
  hits and the requested author's profile only, not on every credited coauthor.
  This preserves the frontend's existing search-hint behavior without expanding
  bibliography credits.
- **Q13 — Affiliation representation — decided:** `affiliations` is an array
  of `{name, status}` objects in lexical name order. Status is the closed enum
  `primary` or `former`; no hints means `[]`. The frontend adds the “formerly”
  label, not the stored/returned name. Source order is not retained.
- **Q14 — Matching explanation — decided:** search hits include optional
  `matchedName` only when the best-matching alias differs from the preferred
  `name`. Omit it otherwise; always retain the preferred name in `name`.
- **Q15 — Alias visibility — decided:** keep full alias lists server-internal;
  expose only the optional `matchedName` explanation defined in Q14. Do not
  include an `aliases` array.

### Observable search semantics

- **Q16 — Normalization — decided:** accept the existing SQLite FTS5
  `unicode61 remove_diacritics 2` tokenizer's normalization: case folding, Latin
  accent folding, and its whitespace/punctuation token boundaries. Do not add
  custom normalization rules initially. Preserve original display strings and
  treat user input as literal text, never executable FTS query syntax.
- **Q17 — Token matching — decided:** require every query token to match a word
  prefix within one indexed name variant; allow gaps and arbitrary token order.
  Search aliases independently, without combining tokens across different aliases.
  Do not use any-token OR matching or require a literal phrase.
- **Q18 — Initials — decided:** use ordinary token prefixes only, including
  single-letter tokens. Do not expand concatenated initials: `t c v d` can match
  Thomas C. van Dijk, but `tcvd` requires an indexed alias that already matches.
- **Q19 — Transliteration — resolved by Q16:** no custom first-release
  transliteration beyond FTS5 normalization and aliases already present in DBLP.
  The user's choice to accept the tokenizer's existing behavior resolves this
  question without another prompt.
- **Q20 — Ranking — decided:** use FTS5 relevance (BM25), retaining the best
  matching name per PID. Break equal scores by preferring a preferred-name match,
  then lexical PID order. No custom exact/preferred/alias ranking tiers initially;
  exact-name matches are not guaranteed to outrank every prefix match.
- **Q21 — Too-short queries — decided:** return a structured client error
  without running a search. Count Unicode letter and number code points only,
  excluding whitespace, punctuation, and other characters; frontend and backend
  use the same rule. Expose the configured minimum as `search.minQueryLength`
  in `/api/v1/info`; the frontend reads it before enabling search and avoids
  sending requests below that minimum.
- **Q22 — Input bounds — decided:** limit input to 64 Unicode code
  points, including whitespace and punctuation, and at most 8 FTS5 tokens.
  Trim outer whitespace, take the first 64 code points (retaining a cut final
  word), then keep the first 8 FTS5 tokens. Check minimum searchable length after
  shortening. Include optional top-level `truncated: true` if either cap removes
  input, not for whitespace trimming alone; omit otherwise. Publish
  `search.maxQueryLength: 64` and `search.maxQueryTokens: 8` alongside
  `search.minQueryLength` in `/api/v1/info`. This flag concerns input shortening,
  not the result-count cap.
- **Q23 — Result metadata — decided:** return the capped distinct-author list,
  without `hasMore` or an exact total count. Do not query/read extra hits solely
  to detect additional matches. Publish the configured cap as
  `search.resultLimit` in `/api/v1/info`; default 25. Input `truncated` remains a
  separate flag under Q22.
- **Q24 — Work-budget exhaustion — decided:** prefer available search results
  marked `partial: true` when bounded processing stops before ranked results are
  established. Search may be incomplete/unreliable. Keep implementation burden
  low: favor stricter query/candidate limits over elaborate deadline recovery or
  custom work accounting. No additional limit values or deadline mechanism are
  agreed yet.

### Publication and credit representation

- **Q25 — Publication identity/type — decided:** use top-level `key` for the
  unchanged DBLP publication key and top-level `kind` with closed values
  `article`, `inproceedings`, `incollection`, and `phdthesis`. Missing optional
  metadata does not change the source kind.
- **Q26 — Metadata layout — decided:** use flat publication fields alongside
  `title`, `year`, and `kind`. Omit unavailable fields; do not introduce a nested
  `metadata` object or kind-specific nested metadata schemas.
- **Q27 — Bibliographic field mapping — decided:** optional flat fields
  `journal`, `booktitle`, `school`, `volume`, `issue`, `pages`, and
  `publicationNumber`, all strings. Preserve source text rather than converting
  numeric-looking values or introducing parsed page-range objects.
- **Q28 — Incomplete metadata display — decided:** no completeness indicator.
  Return the source kind and available fields, omitting unavailable optional
  values. The frontend decides presentation; missing metadata does not change
  the underlying publication's supported kind.
- **Q29 — URL fields — decided:** expose one mandatory `url`, the selected
  external link when available or otherwise the DBLP record URL. Do not include
  a separate `dblpUrl`; clients can construct a backlink from `key` if needed.
- **Q30 — Fallback ownership — resolved by Q29:** the server constructs the
  final URL, including the DBLP fallback, so `url` is always present.
- **Q31 — Publication order — decided:** descending year, then ascending
  lexical DBLP key for ties. Do not rely on titles or internal integer IDs.
- **Q32 — Credit position — decided:** encode source order through credit-array
  order only; do not expose a `position` field. Preserve repeated PIDs and
  unresolved entries. Original ordinal numbers/gaps remain internal storage data.
- **Q33 — Author packing — decided:** use response-level `authorsById`, keyed
  by DBLP PID, storing `{id, name, kind}` once per resolved author. Retain `id`
  inside each value, matching its dictionary key. No affiliations in dictionary
  entries. Publications contain ordered `{id: "..."}` references; unresolved
  credits retain `{id: null, name: "..."}` inline. Preserve repeated PIDs and
  credit order; the separate requested-author profile retains affiliation hints.

### Errors and resource-limit behavior

- **Q34 — Error body — decided:** use
  `{"error": {"code": "...", "message": "...", "details": {...}}}`. `code` is
  machine-readable, `message` human-readable, and `details` optional/omitted when
  unnecessary. Keep this simple, without an elaborate error framework or extra
  correlation machinery. Use the small code vocabulary agreed with Q35.
- **Q35 — HTTP status mapping — decided:** 400 `invalid_request` for parameter
  errors (including missing, invalid, unknown, repeated, or too-short input);
  404 `author_not_found` for an absent valid PID; 404 `not_found` for an unknown
  endpoint; 405 `method_not_allowed`; 429 `overloaded`; 503 `unavailable` for
  not-ready/temporarily unservable requests; 500 `internal_error` for unexpected
  failure. Details/messages explain specifics without proliferating codes.
- **Q36 — Overload/retry — decided:** application HTTP 429 responses include
  fixed `Retry-After: 1`, advising a one-second wait rather than predicting or
  guaranteeing capacity. Frontend retry behavior is covered in Q45.
- **Q37 — Time limits — decided:** no fixed timeout duration in the API
  contract; choose implementation limits after benchmarking. An application
  timeout preventing a complete bibliography returns 503 `unavailable`, never
  partial publications. Search follows Q24's best-effort `partial: true` policy
  where possible, without elaborate interrupted-query recovery.
- **Q38 — Huge bibliographies — decided:** construct a complete response within
  a bounded resource budget, with generous implementation limits chosen through
  benchmarking. If the budget is exceeded, return 503 `unavailable`, never
  partial publications. Do not implement response streaming initially.
- **Q39 — Diagnostic disclosure — decided:** validation errors may identify
  parameter names and relevant limits. Unexpected failures use generic public
  messages; no SQL, filesystem paths, or stack traces. Detailed failures stay in
  server logs, without raw search text by default. No extra diagnostic/request
  IDs initially.

### Readiness, transport, and frontend boundary

- **Q40 — Probe routes — decided:** one unversioned `GET /readyz` endpoint,
  outside `/api/v1`. No separate liveness endpoint initially; operational
  monitoring is independent of protocol versions.
- **Q41 — Readiness meaning/body — agreed for initial implementation:** validate
  database compatibility/completion at startup and report cached readiness,
  without a SQLite query per probe. Ready: 200 `{"status": "ready"}`. Not ready,
  including known fatal database failure: 503 with the `unavailable` error
  envelope. Ordinary overload does not mark the service unready.
- **Q42 — Compression — decided:** reverse proxy handles response compression
  (e.g. gzip), alongside TLS/CORS. The Rust service returns ordinary JSON; do not
  add service compression dependencies or CPU work initially.
- **Q43 — HTTP caching — decided:** send `Cache-Control: no-store` initially.
  No ETags or conditional-request handling in the first implementation. Frontend
  reuse of already-loaded data within the page is allowed. HTTP validators can
  be added later without a new API version.
- **Q44 — Frontend addressing — decided:**
  production uses different origins: frontend `https://publines.github.io`,
  backend under `https://hegetim.uber.space/tiny-dblp/api`. Public v1 endpoints
  therefore live under `/tiny-dblp/api/v1/`. Configure the absolute API base URL
  at frontend build time; no runtime configuration file initially. The backend
  reverse proxy handles CORS for the frontend origin, as already agreed.
- **Q45 — Frontend recovery — decided:** clear errors with manual retry, not
  automatic retry loops. Respect `Retry-After` before enabling retry after 429.
  Unknown PID means an error and empty storyline, never identity substitution.
  Failed bibliographies must not appear as valid incomplete storylines. Show
  successful partial/truncated search results with a small explanatory hint.
- **Q46 — Contract artifact — decided:** written API specification plus JSON
  fixtures for Rust serialization and frontend-adapter tests. Maintain types
  directly; no JSON Schema/OpenAPI or type-generation infrastructure initially.

## Answers

### Q01 — Versioning

Use `/api/v1/...`: little overhead, permits incompatible versions to coexist,
and keeps protocol versions independent of database snapshot dates.

### Q02 — Search route

Use `GET /api/v1/authors?q=...`.

### Q03 — Bibliography route

Use `GET /api/v1/publications?author=250/0548`. Query parameters avoid special
routing for slash-containing PIDs while preserving their identity unchanged.

### Q04 — PID input

Accept bare PIDs only, e.g. `250/0548`; do not normalize full DBLP profile URLs.
Use minimal structural validation, rejecting empty values, whitespace/control
characters, `?`, `#`, leading/trailing slashes, and empty slash-separated
components. Do not restrict numeric versus letter-based IDs or segment count.
Preserve the identifier exactly, including case and leading zeros. A structurally
valid PID absent from the database is an unknown identity, not malformed input.

### Q05 — Query parameter strictness

Reject unknown query parameters with a structured client error, rather than
silently ignoring typos or unsupported options. Also reject repeated query
parameters, even when their values are identical; do not select a first/last
value. Use the error envelope and status/code vocabulary agreed in Q34/Q35.

### Q06 — Response envelopes

Search returns `{"authors": [...]}`. Bibliography lookup returns
`{"author": {...}, "publications": [...]}`, including the requested author's
profile so old shared links can refresh preferred names without another search.
Named envelopes leave room for additive response metadata.

### Q07 — Naming

Use camelCase for JSON field names, matching the TypeScript frontend's
conventions. Author objects use `id` and `name`. Resolved IDs are DBLP PIDs and
resolved names are preferred names; unresolved credits use `id: null` and their
source names. Rust serialization can map internal names to the wire names.

### Q08 — Missing values

Omit unavailable optional fields rather than sending `null`, matching TypeScript
optional-property (`?`) semantics. Unresolved credits retain the explicitly
agreed `id: null` exception. Return empty collections as `[]`, not omitted fields
or `null`, so clients can iterate without an extra check.

### Q09 — Dataset provenance

Expose dataset provenance through `GET /api/v1/info` rather than repeating it
in successful data-response envelopes. The `info` route can accommodate other
public service information later. Return:

```json
{
  "dataset": {
    "snapshot": "2026-12-01",
    "builtAt": "2026-12-03T17:10:30Z",
    "sourceMD5": "30e77551019726c87fd30cca222c4aab",
    "importerVersion": "0.1.0",
    "publicationCount": 8738175,
    "authorCount": 4244698
  }
}
```

`builtAt` is the recorded UTC build timestamp, not a claim about completion time.
`sourceMD5` is mandatory (revising the original optional proposal); use that exact
field spelling. This is a required field, not an exception to the optional-field
omission rule in Q08. The purpose is to make source-data consistency checkable.
Setup must compute the MD5 of the actual compressed `.nt.gz` input and require
it to match the supplied expected checksum before publishing the database. Abort
on mismatch; merely recording the supplied value is insufficient. MD5 identifies
the source for accidental corruption/provenance checks, not adversarial
authenticity or semantic import correctness.

Counts describe retained publications and distinct retained author identities,
not source totals or credit occurrences;
author identities include resolved group/ambiguous identities as retained by the
importer.

Implemented in 0.2.0/schema version 2: cache actual retained counts during
transactional finalization, expose them through shared metadata helpers, require
an expected MD5, and verify it against the compressed input stream. Counts are
absent in incomplete builds and committed atomically with completion.

The user subsequently chose not to update old databases. Separate development-v2
and full-v2 artifacts have now been built, with the cache benchmark recorded in
`import.md`. Do not implement an in-place backfill/migration or modify existing
artifacts.
The old full artifact has a user-supplied, independently checked MD5, but its
historical importer did not verify it; the new helpers reject that old schema.

### Q10 — Compatibility

Allow additive response fields within v1; clients ignore unknown fields. Removing
fields or changing their types requires a new API version. Enums are closed:
introducing a new value also requires a new API version, supporting precise
TypeScript unions and exhaustive handling rather than silent fallbacks.

### Q11 — Creator classification

Expose `kind` with the closed values `person`, `group`, `ambiguous`, and `unknown`.
Do not add a redundant `ambiguous` boolean. `kind: "ambiguous"` triggers the
warning; clients ignoring `kind` can still process `id` and `name` normally.

### Q12 — Affiliation scope

Return affiliation hints on search hits and the requested author's profile only,
not on every credited coauthor. This agrees with the existing frontend's use of
search hints; the new service implements the agreed profile/credit distinction.

### Q13 — Affiliation representation

Use `affiliations: [{"name": "Example University", "status": "primary"}]`.
The closed status enum is `primary` or `former`. Sort multiple hints by lexical
name order; return `[]` for none. The frontend adds “formerly” for former hints,
without modifying the returned name.

### Q14 — Matching explanation

Search hits always use the preferred `name`. Include optional `matchedName` only
when the best-matching alias differs from it; omit redundant identical values.

### Q15 — Alias visibility

Keep full alias lists server-internal. Expose only optional `matchedName` on
search hits as agreed in Q14; no `aliases` array is needed.

### Q16 — Normalization

Use the existing SQLite FTS5 `unicode61 remove_diacritics 2` tokenizer's behavior
rather than custom normalization rules. This supplies case folding, Latin accent
folding (e.g. Müller/Muller), and its own whitespace/punctuation token boundaries
(e.g. Jean-Luc/Jean Luc). Preserve display names unchanged. User input is literal
text, never executable FTS query syntax. Stronger transliteration is not implied.

### Q17 — Token matching

Require all query tokens to match word prefixes within one indexed name variant.
Allow gaps and arbitrary order: both `thom d` and `d thom` can find
Thomas C. van Dijk. Search aliases independently; do not combine tokens across
different aliases. No any-token OR fallback or literal-phrase requirement.

### Q18 — Initials

Use ordinary token-prefix matching only, including single-letter tokens. For
example, `t c v d` can match Thomas C. van Dijk; `tcvd` does not match unless an
indexed alias already matches it. Do not add custom initials expansion.

### Q19 — Transliteration (derived from Q16)

Q16's explicit acceptance of FTS5's existing normalization resolves this item:
no additional custom transliteration initially. Existing indexed aliases remain
searchable. Skip a redundant question unless the user reopens the decision.

### Q20 — Search ranking

Use FTS5 relevance (BM25), retaining the best-matching name for each PID. Break
equal scores by preferring a preferred-name match, then lexical PID order. No
custom ranking tiers initially; the user accepted that FTS5 does not strictly
guarantee every exact-name match outranks every prefix match. For equally
scoring nonpreferred aliases within the same PID, use ascending lexical order
of the original alias text (G01), keeping `matchedName` deterministic.

### Q21 — Too-short queries

Return a structured client error for input below the configured minimum length;
do not run a search or return a successful empty result. The frontend must avoid
sending such requests. Exact error codes/statuses remain under Q34/Q35.

Measure length by counting Unicode letter and number code points in the input,
not bytes, UTF-16 code units, whitespace, punctuation, or other characters. Thus
`a b` has length 2. This is input validation, not a change to the agreed FTS5
normalization/matching rules. Frontend and backend must use the same counting
rule, with shared test cases.

Expose the server-configured minimum through `GET /api/v1/info`, adding a
sibling object alongside `dataset`:

```json
{
  "search": {
    "minQueryLength": 3
  }
}
```

The frontend reads the configured minimum before enabling search, rather than
hard-coding its default. This is additive to the dataset metadata agreed in Q09.

### Q22 — Input bounds

Limit input to 64 Unicode code points, including whitespace and punctuation,
and 8 FTS5 tokens. Do not count UTF-8 bytes or UTF-16 code units for the length
cap. Truncate over-limit input instead of returning a client error.
Include optional top-level `truncated: true` in the search result when input was
shortened; omit the flag otherwise. This refers to the query, not result-list
truncation; Q23 will cover result metadata separately.

Use this agreed pipeline:

1. Trim outer whitespace.
2. Retain the first 64 Unicode code points, even if a word is cut; the final word
   fragment remains usable as a prefix.
3. Retain only the first 8 FTS5 tokens.
4. Check minimum searchable length on what remains, using Q21's letter/number
   counting rule; return the agreed structured client error if too short.

Set `truncated: true` when step 2 or 3 removes input, but not for whitespace
trimming alone. FTS5 tokenization is not necessarily linguistic word segmentation,
particularly for non-Latin scripts.

Publish the bounds together in `/api/v1/info`:

```json
{
  "search": {
    "minQueryLength": 3,
    "maxQueryLength": 64,
    "maxQueryTokens": 8
  }
}
```

The minimum counts Unicode letters/numbers; the maximum counts all Unicode code
points after trimming. The displayed values are defaults; expose the actual
configured minimum. These settings supplement the dataset object from Q09.

### Q23 — Search-result limits

Return at most the configured number of distinct authors (default 25). Expose
that cap as `search.resultLimit` in `/api/v1/info`. Do not include an exact total
or `hasMore`: the user does not consider the latter worth extra database work.
Fetching one extra distinct hit could be done without a separate SQL query, but
we will not do extra work solely for this indicator. This does not preclude
internal candidate processing needed for correct deduplication/ranking.

Input shortening still uses the separate `truncated` flag from Q22. Its presence
must not imply that the result list is exhaustive.

### Q24 — Search work-budget exhaustion

The user prefers B: available search results with optional `partial: true`,
even if better matches may have been missed. Search may be unreliable; complete
bibliography requirements are unchanged. Omit the flag for an ordinary completed
search. Reaching the normal result cap alone does not mean budget exhaustion.

Keep implementation burden low and favor stricter query/candidate limits. Do not
build elaborate recovery around interrupted SQLite statements or custom scoring
work counters merely to produce partial results. A SQLite progress-handler
interruption fails a statement; rows may already have been delivered, or none
may be available because ranking has not produced any yet. Partial-result policy
does not guarantee useful rows after interruption. Exact mechanisms and extra
limit values remain implementation/profiling follow-ups, not approved defaults.

### Q25 — Publication identity and kind

Use top-level `key` (the unchanged DBLP publication key) and `kind`. Kind is the
closed enum `article`, `inproceedings`, `incollection`, or `phdthesis`. Preserve
the source kind even when optional bibliographic metadata is missing.

### Q26 — Bibliographic metadata layout

Use flat publication fields, alongside `title`, `year`, and `kind`, rather than
a nested `metadata` object. Omit unavailable fields as agreed in Q08. Do not
introduce kind-specific nested metadata schemas.

### Q27 — Bibliographic field mapping

Use optional flat string fields `journal`, `booktitle`, `school`, `volume`,
`issue`, `pages`, and `publicationNumber`. Omit unavailable values. Preserve raw
source values, including page strings such as `12-19`/`7:1-7:14` and issues such
as `3-4`. Do not parse them into JSON numbers or page-range objects; presentation
formatting belongs in the frontend.

### Q28 — Metadata completeness

Do not add a completeness flag or classification. Return the source kind and
available fields; the frontend decides how to present missing details. Missing
optional metadata does not invalidate or reclassify the publication.

### Q29 — Publication links

Return one mandatory `url`: the selected external link if available, otherwise
the DBLP record URL. Do not include a separate `dblpUrl`. The frontend can still
construct a DBLP backlink from `key` when needed. This matches its current
external-link-first title-link behavior.

### Q30 — Fallback ownership (resolved by Q29)

The server supplies the final selected URL, including the DBLP fallback. The
`url` field is always present; do not require frontend fallback logic or another
question on this already resolved choice.

### Q31 — Publication ordering

Sort by year descending (newest first), then by DBLP key in ascending lexical
order for ties. Do not rely on titles or internal database IDs.

### Q32 — Author-credit positions

Use credit-array order only; do not expose a separate `position` field. Preserve
relative source order, repeated PIDs, and unresolved entries. Original source
ordinal numbers (including any gaps) remain in the database, not the wire format.

### Q33 — Author packing

Use a response-level author dictionary keyed by DBLP PID, rather than repeating
resolved author names/classifications on every publication. Each publication
retains its ordered credit array of `{id: "..."}` references, including repeated
PIDs. Unresolved credits remain inline as `{id: null, name: "..."}`.

This reduces repeated data in large bibliographies, especially collaboration
papers; the frontend adapter resolves references before constructing its domain
model. Requested-author profile and affiliation-scope decisions are unchanged.

Name the dictionary `authorsById`. Values are ordinary `{id, name, kind}` author
objects, including `id` even though it duplicates the dictionary key, so frontend
adapters can reuse them directly. The key must match the value's PID. Dictionary
entries omit affiliations; only the separate requested-author profile includes
those hints. Resolved references must have corresponding dictionary entries.

### Q34 — Error envelope

Use a top-level `error` object containing a stable machine-readable `code`, a
human-readable `message`, and optional structured `details`, omitted when not
needed. Example: code `invalid_request`, message `Unknown query parameter:
limti`, and details `{"parameter": "limti"}`.

The user explicitly requests low implementation burden: do not overengineer this
with an elaborate framework, per-error nested schemas, or extra correlation
machinery. Use the small vocabulary agreed alongside HTTP statuses below rather
than a code for every parameter validation failure.

### Q35 — Error codes and HTTP mapping

| HTTP | Code | Meaning |
| --- | --- | --- |
| 400 | `invalid_request` | Missing, invalid, unknown, repeated, or too-short parameters |
| 404 | `author_not_found` | Structurally valid PID absent from the dataset |
| 404 | `not_found` | Unknown endpoint |
| 405 | `method_not_allowed` | Unsupported HTTP method |
| 429 | `overloaded` | Rejected due to load |
| 503 | `unavailable` | Database/service not ready or temporarily unable to serve |
| 500 | `internal_error` | Unexpected failure |

Optional `details` may identify a parameter. Human-readable messages explain
specifics; do not proliferate machine codes for individual validation rules.

### Q36 — Overload retry hint

Include `Retry-After: 1` on application HTTP 429 responses. This advises clients
to wait one second, without predicting when capacity will be available or
guaranteeing the next request succeeds. Keep it a fixed header, not a dynamic
capacity estimator. Frontend retry behavior remains under Q45.

### Q37 — Timeout behavior

Do not specify a fixed timeout duration in the API contract. Choose implementation
limits after benchmarking. If an application timeout prevents a complete
bibliography response, return HTTP 503 with code `unavailable`, never partial
publications. Search follows the agreed best-effort `partial: true` policy where
possible. Do not implement elaborate interrupted-query recovery.

### Q38 — Exceptionally large bibliographies

Construct a complete response within a bounded resource budget. If it exceeds
that budget, return HTTP 503 with code `unavailable`, without partial publications.
Use generous implementation limits chosen through benchmarking; no numeric cap
has been agreed yet. Do not implement response streaming initially. The
response-level author dictionary reduces repetition in large bibliographies.

### Q39 — Error disclosure

Validation errors may identify parameter names and relevant limits. Unexpected
failures return generic messages without SQL, filesystem paths, or stack traces.
Detailed failures stay in server logs. Do not log raw search text by default or
add diagnostic/request IDs initially.

### Q40 — Health/readiness endpoint

Use one unversioned `GET /readyz`, outside `/api/v1`. Do not add a separate
liveness endpoint initially. Operational monitoring stays independent of API
protocol versions.

### Q41 — Readiness semantics

The user tentatively accepts this initial policy ("i think so"): validate database
compatibility and completion at startup, then report cached readiness without
querying SQLite on every probe. Ready responses are HTTP 200 with
`{"status": "ready"}`. Not-ready responses, including known fatal database
failure, are HTTP 503 using the `unavailable` error envelope. Ordinary overload
does not mark the service unready. Keep the probe cheap and independent of busy
search workers; revisit if implementation/testing reveals a practical problem.

### Q42 — Response compression

Let the reverse proxy handle response compression, such as gzip, alongside TLS
and CORS. The Rust service returns ordinary JSON; do not add service compression
dependencies or CPU work initially.

### Q43 — HTTP caching

Send `Cache-Control: no-store` initially. Do not implement ETags or conditional
requests yet. The frontend can reuse already-loaded data within the current
page. Validators can be added later without a new API version; when doing so,
account for changed builds of the same source snapshot rather than using only
the snapshot date as a cache identity.

### Q44 — Frontend addressing

The user confirms different production origins, giving these deployment examples:

- Frontend: `https://publines.github.io`.
- Public backend API root: `https://hegetim.uber.space/tiny-dblp/api`.
- With Q01, the public v1 base is
  `https://hegetim.uber.space/tiny-dblp/api/v1/`.

The same-origin proposal is not adopted. Public path-prefix routing must be
handled at the reverse proxy without losing `/tiny-dblp` when constructing
frontend requests. These public URLs do not change the service's agreed internal
`/api/v1/...` routes. Configure CORS at the backend reverse proxy for the frontend
origin; no CORS implementation is required in Rust. If browser code reads
`Retry-After` across origins, the proxy must expose that response header too.

Configure the absolute API base URL when building Publines (A). Do not add a
runtime configuration file initially. Include the deployment prefix and API
version in the configured base, preserving its trailing slash when resolving
relative endpoint names such as `authors` or `publications`.

### Q45 — Frontend failure handling

Show clear errors with manual retry, not automatic retry loops. For HTTP 429,
respect `Retry-After` before allowing retry. Unknown PIDs show an error and empty
storyline, never a substituted identity. A failed bibliography must not be shown
as an incomplete but valid storyline. Successful search responses with `partial`
or `truncated` retain their results and display a small explanatory hint.

### Q46 — Contract artifacts

Write the complete contract in `api.md`, with JSON fixtures used by Rust
serialization and frontend-adapter tests. Maintain types directly. Do not add
JSON Schema/OpenAPI or type-generation infrastructure initially.

All main questions are answered (Q41 is an initial policy open to practical
revision). The consolidated contract is in `api.md`, with examples under
`api-fixtures/`. Rust wire-model and HTTP fixture tests are implemented in
`service/src/tests.rs`; Playwright smoke checks of the implemented frontend
adapter exercised these fixtures and the real full-v2 service. There is no
additional frontend unit-test framework.

## Audit follow-ups

### G01 — Equally scoring aliases within one PID — decided

Choose the lexically first original alias text when multiple nonpreferred aliases
of the same PID have identical FTS5 scores. This keeps `matchedName` deterministic,
without additional normalization, relevance tiers, or ranking heuristics. Q20's
preferred-name tie rule and ordering between different PIDs remain unchanged.

All identified wire-protocol questions are now settled.

Metadata caching and checksum verification are implemented in 0.2.0/schema 2.
Existing artifacts remain unchanged by user request. The service now implements
the contract with initial bounded-resource defaults documented in `service.md`.
The frontend snapshot adapter is implemented, with legacy lookup retained as an
explicit alternate provider. Cold-cache, very-large-bibliography, and sustained
full-data benchmark/tuning remain engineering follow-ups, not additional agreed
wire behavior.
