<!-- SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
     SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Tiny DBLP: Publines backend design

Status: architecture agreed; the serving schema in `docs/schema.md` is accepted.
The shared model/schema, database lifecycle, and RDF importer are implemented.
Sorted/shuffled development imports match. The original full import took about
3 h 47 min; the cache-tuned schema-2 rebuild took about 1 h 17 min with 4.87 GiB
peak RSS and a 4.08 GiB database. Peak staging space is still unknown. The HTTP
service is implemented and tested against dev-v2; frontend
adaptation and full-data serving benchmarks remain. See `docs/import.md` and
`docs/service.md` for implemented behavior; other provisional details below are
not guarantees.
Target: a new, separate repository, not a Rust workspace inside Publines.

## 1. Purpose and scope

Restore Publines author search and bibliography retrieval without depending on live DBLP API access. Build a compact SQLite database from an official DBLP RDF dump and serve a purpose-built JSON API.

- Functional compatibility, not DBLP wire-format compatibility.
- Preserve DBLP PIDs and publication keys, including backlinks to DBLP.
- Preserve existing Publines shared URLs where practical; restoring functionality takes precedence over strict compatibility.
- No SPARQL service at runtime. Prefer direct streaming RDF import over provisioning Jena.
- Two Rust executables: database builder and HTTP server (names TBD).
- Native, self-contained amd64 GNU/Linux binaries; Axum and rusqlite with bundled SQLite/FTS5 are acceptable.
- SQLite database is the only required serving data artifact; configuration may be supplied separately.

## 2. Agreed first-release scope

### Import

- Input: a local official DBLP `.nt.gz` dump. Downloading is a separate documented step; document any additional preprocessing.
- Stream the source; do not materialize the complete RDF graph in RAM.
- Full offline rebuilds; restarting a failed import is acceptable.
- Manual updates initially; CI automation is future work.
- Retain normalized application data only, not raw RDF records.
- Import the publication types currently supported by Publines: article, inproceedings, incollection, and phdthesis. Determine these using source bibliographic type information, not an assumed one-to-one mapping from broad RDF classes.
- Authorship only; editorship does not establish membership in a bibliography.
- Retain title, type, year, ordered authors, venue, pages/article number, volume/issue, one selected external publication link, and informal status. Prefer an explicit `primaryDocumentPage`; otherwise prefer a DOI URL over other document URLs. If no external link exists, construct the DBLP record URL for the frontend entry. Do not retain alternate links.
- Retain person aliases and multiple primary affiliation hints. When no usable primary affiliation is available, retain explicitly former affiliations as fallback hints labeled `formerly`. Store/return affiliation status separately from the name. Generic affiliations do not establish current/former status. ORCID support is not required.
- Include people only if they author at least one valid, supported publication.
- A valid publication must have a meaningful title, a year, and authors. Missing optional bibliographic fields must not cause rejection.
- Exclude publications explicitly typed `dblp:Withdrawn`, regardless of other fields/types. Count these exclusions in import diagnostics. Retain a person only if they author at least one valid, supported, non-withdrawn publication.
- Retain publications with partially unresolved authors, including consortia/group names. Preserve their author-list positions and source names for bibliography display; exclude unresolved entries from storyline membership and coauthor counting. Never fabricate a DBLP PID.
- Use preferred names consistently for resolved people in search and bibliography responses; retain all aliases for searching. Unresolved entries retain their source names.
- Agreed representation: nullable person reference/PID on each author-list entry, rather than a shared synthetic person identity. JSON uses `id: null` for unresolved credits.
- Preserve ambiguous-creator status and return these identities with an additive warning flag. Clients ignoring the flag must still process ordinary fields successfully.

### Serving

- Author search: partial input, alias-aware, homonym-aware, case/accent normalization, ranking primarily by name match.
- Example requirement: `thomas d` must be able to find `Thomas C. van Dijk`.
- Return one result per PID, even if several aliases match.
- Disambiguation display: affiliation only initially.
- Default search result limit: 25. Default minimum query length: 3 characters. Both configurable.
- Publication lookup: complete supported bibliography for a PID, without pagination.
- Keep all publication filters and storyline/coauthor algorithms in the frontend initially.
- Unknown or removed PID: explicit error; frontend should show an error/empty storyline rather than silently selecting another identity.
- Public, unauthenticated service behind a reverse proxy handling TLS and CORS.
- Bound resource consumption; HTTP 429 is acceptable under overload.

### Non-goals for first release

- Exact reproduction of DBLP endpoint paths or nested JSON structures.
- XML responses, a public SPARQL endpoint, arbitrary RDF queries, or a full RDF database.
- Automatic author disambiguation or inference of new identities.
- Incremental refreshes or zero-downtime database replacement.
- Runtime configuration of the frontend API base URL as a priority feature.
- Backend publication filtering, publication-count search hints, ORCID support, or generalized use by other projects.

## 3. Resource and deployment assumptions

Importer workstation:

- AMD Zen 4, 8 cores / 16 threads.
- 64 GB RAM.
- About 150 GB free disk; an additional 2 TB can be made available.

Serving target: 2 CPUs and approximately 1 GB RAM, as a soft resource budget on shared hardware, not a strict container cap. Avoid excessive sustained use or large transient spikes. Bound connection pools, SQLite caches, search candidates, and concurrent requests; report both process memory and available container/cache measurements during benchmarks.

The full import has completed once (see `docs/import.md`), but peak staging disk and memory were not recorded. Do not promise that 150 GB is sufficient: staging tables, indexes, SQLite temporary files, and simultaneous old/new databases must be included in measurements. Stream decompression to avoid storing an uncompressed full dump.

Manual deployment may stop the server, replace the database, and restart it. Read-only serving simplifies concurrency and prevents accidental database modifications.

## 4. Source findings and import implications

Inspected official listings, DTD/schema, changelogs, and bounded 64 KiB compressed prefixes of XML and N-Triples. No full dump was downloaded during planning.

Sources:

- https://dblp.org/rdf/
- https://dblp.org/rdf/schema.ttl
- https://dblp.org/rdf/KNOWN_ISSUES.txt
- https://dblp.org/rdf/STATISTICS.txt
- https://dblp.org/rdf/CHANGES.txt
- https://dblp.org/rdf/README.txt

The inspected statistics describe about 4.26 million creators, 8.91 million publications, and 614 million triples. Compressed listings were approximately 5.1 GB for N-Triples, 2.3 GB for Turtle, and 2.6 GB for RDF/XML; sizes change with snapshots. Metadata is CC0.

Important modeling details:

- Publication `authoredBy` links point directly to DBLP PIDs.
- Authorship signatures contain publication, person, source name, and ordinal position. Preserve author order using these ordinals, not triple encounter order.
- Person names/aliases and person identities are separate concepts.
- `AmbiguousCreator` represents a DBLP identity potentially conflating several actual people.
- Inverse links such as `authorOf` are omitted from the dump. Build the person-to-publication index locally.
- Venue and affiliation descriptions may require joins through additional resources.
- The schema evolves: some older direct venue-name properties are deprecated. Select an explicit predicate allowlist and test against a real snapshot.
- RDF source order is not a contractual guarantee; neither forward references nor blank-node statements may be assumed to arrive together.
- Use a conforming RDF parser. Line splitting/regular expressions are not sufficient for literal escaping, datatypes, and RDF syntax.

## 5. Proposed import pipeline

These are proposals, not yet implementation commitments.

1. Accept a local `.nt.gz` file, decompress as a stream, and parse N-Triples. Downloading is handled separately.
2. Record source filename/snapshot identity and importer/schema version. Require an expected source MD5 and verify it against the actual compressed input before publication.
3. Extract only relevant predicates into disk-backed staging tables. Keep parser buffers and write batches bounded. Temporary staging may include normalized source identifiers needed for joins but must not retain the whole RDF graph.
4. Resolve supported publication types, author signatures/PIDs, aliases, venues, affiliations, and metadata into final tables. Do not assume all relevant resources occur before publications.
5. Restrict finalized data to valid, supported publications and their authors. Do not retain/search people without a valid supported publication.
6. Build search and relational indexes after bulk loading where beneficial.
7. Validate foreign keys, person IDs, author order, required fields, bibliography membership, and search consistency. Missing/partial source data needs an explicit validation policy rather than silent corruption.
8. Remove staging data and produce a finalized database. Measure file size and any compaction space requirements; avoid assuming a final VACUUM is free.
9. Publish only a successfully validated database, with a completion marker and metadata. Interrupted output must never be treated as a serving artifact.

Start with bounded-memory staging in SQLite. Introduce parallel parsing, external sorting, or other preprocessing only when benchmarks justify the complexity.

## 6. Proposed logical SQLite model

The implemented SQL, internal surrogate keys, and indexes are documented in
`docs/schema.md`; the outline below is historical design context. Version 0.2.0
implements the API-driven metadata additions in schema version 2.

- `metadata`: database format version, source snapshot, build time, import completion.
- `people`: internal ID, unique DBLP PID, preferred name, ambiguity flag.
- `person_names`: person ID, original alias, normalized search form.
- `affiliations`: person ID and normalized display information; optionally shared institution records if useful for deduplication.
- `publications`: internal ID, unique DBLP key, type, title, year, informal flag, bibliographic metadata.
- `publication_authors`: publication ID, nullable person ID, ordinal, unresolved/source author name as needed. Resolved entries use the person's preferred name in responses. Unresolved entries remain distinct ordered credits, not one shared person.
- Search structures: FTS5 plus any additional candidate index shown necessary by benchmarks.

Core indexes:

- Unique PID and publication-key lookup.
- Authorship index beginning with person ID for bibliography retrieval.
- Authorship index beginning with publication ID and ordinal for ordered coauthor retrieval.
- Search indexes over aliases, with deduplication by person ID.

Avoid one query per publication/author during request handling; retrieve bibliographies and their authors in bulk.

## 7. Proposed author search strategy

Deliver token/prefix/alias matching first, then add typo tolerance in a subsequent milestone. Initials and transliteration behavior are not yet specified.

1. Normalize input for matching while preserving original display strings.
2. Enforce configurable minimum length, maximum input length, result count, and bounded candidate work.
3. Retrieve token/prefix candidates through FTS5. Matching should allow gaps and token reordering rather than requiring a full-name prefix.
4. Add a bounded typo-tolerant candidate path if required. Standard FTS5 does not automatically provide edit-distance search. Its trigram tokenizer is not by itself a complete approximate-name matcher.
5. For v1, use FTS5 BM25 relevance without custom exact-match or spelling-distance tiers. Prefer preferred-name matches for equal scores, then lexical PID order.
6. Deduplicate results by PID, preserving the best matching alias as optional `matchedName` only when different from the preferred name. See `docs/api.md` for the agreed token/prefix behavior, limits, and best-effort partial-search policy.
7. Return distinct homonymous identities with affiliations and ambiguity flags.

Self-contained deployment is required. Prefer bundled FTS5 and Rust logic; a statically compiled extension remains possible if justified. Avoid dynamically loaded native extensions.

Performance aspiration: under 1 second, preferably under 100 ms, at 10 concurrent search requests. Correctness and initial functionality take precedence. Benchmark full-scale data rather than extrapolating only from tiny fixtures.

## 8. Agreed JSON API v1

The provisional sketch is superseded by the [consolidated contract](docs/api.md),
[decision register](docs/api-decisions.md), and [JSON fixtures](docs/api-fixtures/README.md).
The Rust service is implemented; the frontend adapter remains follow-up work.
See [running the service](docs/service.md).

- `GET /api/v1/info`: dataset provenance, cached counts, and search settings.
- `GET /api/v1/authors?q=...`: preferred names/aliases, one hit per PID.
- `GET /api/v1/publications?author=...`: complete bibliography, requested-author
  profile, and `authorsById` dictionary. Query parameters preserve slash-containing
  PIDs without wildcard routes.
- `GET /readyz`: unversioned cached readiness status.
- Use `id`, `name`, and creator `kind`; no redundant ambiguity boolean. Publication
  metadata is flat and optional fields are omitted. Only unresolved credits use
  `id: null`.
- Preserve source credit order/repeated PIDs, and use dictionary references for
  resolved authors. The frontend deduplicates storyline membership, not source
  bibliography credits.
- Search uses existing FTS5 normalization/ranking, 64-code-point/8-token input caps,
  explicit `truncated`/`partial` flags, and structured errors for too-short queries.
  There is no `hasMore` or exact match total.
- Complete bibliographies are bounded, non-streamed responses or explicit errors,
  never successful silently partial lists. Unknown PIDs are explicit errors.
- HTTP 429 includes `Retry-After: 1`; error bodies use the small agreed code set.
- The information endpoint requires source MD5, importer version, and retained
  counts cached in `database_metadata`. New imports must verify the compressed
  input against the required expected MD5. Implemented in 0.2.0/schema version 2.

## 9. Serving, configuration, and overload

Proposals:

- Axum HTTP server; blocking SQLite work runs outside async executor workers.
- Small, bounded read-only connection pool and bounded concurrent expensive requests.
- No unbounded request queue. Reject excess load rather than exhaust memory.
- Configure database path, bind address/port, minimum query length, result limit, and concurrency through environment variables. An INI file is not required.
- Parameterized SQL only; user input must not be interpreted as unrestricted FTS query syntax.
- Reverse proxy handles TLS/CORS and can add rate limits. Application concurrency protection is still necessary.
- Conservative request-size limits and query time budgets.
- Validate database compatibility/completion at startup; fail clearly on unsupported schema versions.
- Use the agreed unversioned `/readyz` endpoint and cached-readiness semantics in `docs/api.md`.
- Minimal structured logs; do not log search text by default without a reason.

## 10. Frontend integration

- Replace the live DBLP adapter with a JSON adapter.
- Keep application author IDs equal to DBLP PIDs.
- Map returned publications into the existing frontend model.
- Adapt author-list handling to support unresolved credits: show their original names in the bibliography without author-navigation links, and exclude them from storyline construction and coauthor counting. Existing `Author.id: string` cannot directly represent a nullable PID; introduce a distinct credit representation or an explicit adapter/filter. Never allow a shared placeholder ID to become a storyline character.
- Retain frontend filtering and storyline algorithms initially.
- Display affiliation hints in search and ambiguity warnings when implemented. Responses remain usable before warning UI support lands.
- Preserve DBLP backlinks.
- Exercise existing URL serialization/deserialization against representative old shared links.

## 11. Deferred filtering decisions

Not part of initial endpoints, but record intended direction:

- Eventually expose an explicit inclusive year range, rather than only relative publication age.
- Rank/select coauthors using only the selected publication set.
- Prefer source version relationships for repeated-work handling where available and semantically appropriate; otherwise normalized titles. Do not assume RDF version links provide complete duplicate detection.
- Current frontend filter ordering does not need exact reproduction when filters move later.

## 12. Validation and implementation milestones

1. Resolve open scope/API/search questions and select RDF parser and input format.
2. Build small fixtures covering aliases, homonyms, ambiguous creators, author order, unsupported types, missing fields, linked venues/affiliations, RDF escaping, and shuffled triple ordering.
3. Prototype streaming extraction and staging; measure resource usage on a bounded representative dataset.
4. Implement complete import and final schema; benchmark a full snapshot on the workstation.
5. Implement bibliography lookup and JSON-to-frontend adaptation; restore end-to-end rendering first.
6. Implement prefix/alias search and affiliation hints, then typo tolerance as agreed.
7. Add bounded concurrency/429 behavior, configuration, packaging, operational documentation, and end-to-end regression tests.

## 13. Frontend identity audit

The existing frontend distinguishes real authors by PID, not name:

- `src/model/Storyline.ts`: `countCoauthors` keys its map by `contributor.id`; storyline membership uses IDs; protagonist removal uses PID.
- `src/components/StorylineComponent.tsx`: names are labels resolved from the PID-keyed author map.
- `src/model/Metadata.ts`: shared URLs serialize both ID and name, but identity in storyline construction remains the ID.
- `src/components/Bibliography.tsx`: names are display text; selecting an author passes their ID along with the name.

Name unification is therefore not necessary for correct coauthor identity. However, the current storyline map keeps the first encountered spelling for each PID, so source-specific names can produce inconsistent labels across selections. Agreed policy: use preferred names consistently for resolved authors. Preserve source names for unresolved credits. Never unify people by matching names.

## 14. API implementation follow-ups

The main wire decisions are settled in `docs/api.md`; any remaining small audit
question is explicit there and in `docs/api-decisions.md`.

1. Metadata count caching and mandatory compressed-source MD5 verification are
   implemented in 0.2.0/schema 2.
2. Leave old artifacts unchanged. Build a new dev database, then rebuild the full
   database later for cache-performance benchmarking, as requested by the user.
3. Service wire types/queries and fixture/HTTP tests are implemented. Next is
   the frontend adapter with build-time cross-origin API-base configuration.
4. Benchmark serving memory, search, large bibliographies, and resource limits.
   Proxy configuration supplies TLS, CORS, and compression.
