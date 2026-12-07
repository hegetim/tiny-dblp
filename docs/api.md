<!-- SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de> -->
<!-- SPDX-License-Identifier: CC-BY-SA-4.0 -->

# Publines JSON API v1

This consolidates the agreements in [the decision register](api-decisions.md).
The [Rust service](service.md) and Publines snapshot adapter implement this
contract. All identified wire decisions, including the final alias tie-break,
are settled. Full-v2 browser smoke checks pass; cold-cache, large-bibliography,
and sustained-load benchmark follow-ups are listed below.

## Routes and deployment

| Method | Service route | Required query parameters |
| --- | --- | --- |
| GET | `/api/v1/info` | None |
| GET | `/api/v1/authors` | `q` |
| GET | `/api/v1/publications` | `author` |
| GET | `/readyz` | None |

Unknown and repeated query parameters are errors, including repeated identical
values. A client-supplied result limit, pagination, and publication filters are
not supported. Search and lookup parameters are URL-encoded normally; decoding
must not change PID case, leading zeros, or slash components.

Production examples:

- Frontend origin: `https://publines.github.io`.
- Public v1 base: `https://hegetim.uber.space/tiny-dblp/api/v1/`.
- Example lookup:
  `https://hegetim.uber.space/tiny-dblp/api/v1/publications?author=250%2F0548`.

Configure the absolute v1 base at **frontend build time**. Preserve its deployment
prefix and trailing slash when resolving relative endpoint names; do not resolve
`/authors` against the origin and accidentally discard `/tiny-dblp/api/v1/`.
The reverse proxy maps public prefixed routes to the service routes above.
Readiness is unversioned; its public prefix mapping is deployment configuration.

The API is public and unauthenticated. The backend reverse proxy handles TLS,
CORS, and response compression. Allow the frontend origin and expose
`Retry-After` if the frontend reads it across origins. Rust does not implement
these proxy features initially.

Application JSON responses use UTF-8 JSON and `Cache-Control: no-store`. No ETags
or conditional requests initially. Application 429 responses also include
`Retry-After: 1`. Proxy/transport failures may not have application JSON bodies;
the frontend must handle those failures too.

## Common conventions and compatibility

- Use camelCase field names; the checksum field is specifically **`sourceMD5`**.
- Omit unavailable optional fields. Return empty collections as `[]`, not `null`.
  The intentional null exception is an unresolved credit's `id`.
- API identities are DBLP PIDs and publication keys, never SQLite integer keys.
  They are case-sensitive opaque identifiers, not person-name identities.
- Display strings preserve source/preferred spelling. JSON strings are not a
  license to interpret titles, names, or error messages as trusted HTML.
- Additional response fields may be introduced within v1; clients ignore unknown
  fields. Removing fields, changing types, or adding enum values requires a new
  API version. The enums documented below are closed.
- Object member order is not significant. Array order follows the rules below.

The following TypeScript notation describes the wire shapes, not a generated SDK:

```ts
type CreatorKind = "person" | "group" | "ambiguous" | "unknown";
type PublicationKind = "article" | "inproceedings" | "incollection" | "phdthesis";
type AffiliationStatus = "primary" | "former";

interface Author {
  id: string;                 // bare DBLP PID
  name: string;               // preferred name
  kind: CreatorKind;
}
interface Affiliation {
  name: string;
  status: AffiliationStatus;
}
interface AuthorProfile extends Author {
  affiliations: Affiliation[];
}
interface AuthorSearchHit extends AuthorProfile {
  matchedName?: string;       // best alias, only if different from name
}
interface SearchResponse {
  authors: AuthorSearchHit[];
  truncated?: true;           // input shortened by a query cap
  partial?: true;             // processing stopped before ranked results established
}

type Credit = { id: string } | { id: null; name: string };
interface Publication {
  key: string;
  kind: PublicationKind;
  title: string;
  year: number;               // positive integer
  informal: boolean;
  url: string;                // absolute HTTP(S), including server-side fallback
  authors: Credit[];
  journal?: string;
  booktitle?: string;
  school?: string;
  volume?: string;
  issue?: string;
  pages?: string;
  publicationNumber?: string;
}
interface BibliographyResponse {
  author: AuthorProfile;
  authorsById: Record<string, Author>;
  publications: Publication[];
}
interface InfoResponse {
  dataset: {
    snapshot: string;
    builtAt: string;          // UTC RFC 3339 build timestamp
    sourceMD5: string;        // 32 hexadecimal digits, mandatory
    importerVersion: string;
    publicationCount: number; // nonnegative integer
    authorCount: number;      // nonnegative integer
  };
  search: {
    minQueryLength: number;
    maxQueryLength: number;
    maxQueryTokens: number;
    resultLimit: number;
  };
}
```

### Author identity and hints

Resolved people, groups, and ambiguous identities all have ordinary `id`, `name`,
and `kind` fields. `kind: "ambiguous"` triggers a warning; do not add a redundant
boolean. Never disambiguate by merging equal names or inventing a PID.

Only search hits and the requested author's profile have `affiliations`.
Use `{name, status}` entries in lexical name order. Return usable primary hints
when present, otherwise explicitly former hints, otherwise `[]`. Do not mix in
former hints when primary hints exist. The frontend adds the label “formerly”;
that label is not part of `name`. “Primary” does not promise independently
verified current employment.

No full alias lists are returned. Search hits may explain an alias match through
`matchedName`, omitted when the selected matching name equals the preferred name.
The requested-author profile and dictionary values do not carry search-only
`matchedName`.

## Information: `GET /api/v1/info`

Return the dataset metadata and actual active search settings. Example:

```json
{
  "dataset": {
    "snapshot": "2026-12-01",
    "builtAt": "2026-12-07T12:02:42.575917525Z",
    "sourceMD5": "30e77551019726c87fd30cca222c4aab",
    "importerVersion": "0.2.0",
    "publicationCount": 8738175,
    "authorCount": 4244698
  },
  "search": {
    "minQueryLength": 3,
    "maxQueryLength": 64,
    "maxQueryTokens": 8,
    "resultLimit": 25
  }
}
```

`builtAt` is the recorded build timestamp, not necessarily import completion time.
Counts describe retained publications and distinct retained author identities,
including group/ambiguous identities, not source totals, aliases, or credit rows.
Cache both counts in `database_metadata` during finalization; do not scan domain
tables per information request.

The importer must compute MD5 over the **actual compressed `.nt.gz` bytes** and
compare it with the required supplied expected checksum before publication.
Abort on mismatch. The API checksum is mandatory, not merely an optional
provenance annotation. MD5 supports checking source consistency, not adversarial
authenticity or proof of semantically correct transformation into SQLite.

The frontend reads the search settings before enabling search. Minimum length
and result limit default to 3 and 25 and remain service-environment configurable;
64 code points and 8 tokens are the agreed fixed input caps initially.

## Search: `GET /api/v1/authors?q=...`

### Input processing

1. Trim outer whitespace.
2. Retain the first `maxQueryLength` Unicode **code points**, including internal
   whitespace and punctuation. This is not a byte or UTF-16 code-unit count. A
   cut final word is retained as a usable prefix.
3. Tokenize with SQLite FTS5's existing `unicode61 remove_diacritics 2` rules;
   retain the first `maxQueryTokens` tokens.
4. Check minimum searchable length on the retained input: count Unicode letter
   and number code points only (general-category groups L and N), excluding
   separators, punctuation, and other characters. If below `minQueryLength`,
   return 400 `invalid_request` without running the author search.

Shared counting examples are recorded in [the fixture notes](api-fixtures/README.md).
Validation counting is not custom search normalization. Set `truncated: true`
when step 2 or 3 removes input; whitespace trimming alone does not set it. Omit
the flag otherwise. The frontend prechecks Unicode letters/numbers after the
code-point cap to suppress too-short requests; backend FTS tokenization and
minimum-length validation after both caps remain authoritative.

User input is literal text, never an unrestricted FTS query expression. FTS5
handles case folding, Latin accents, and its own punctuation boundaries. No
extra transliteration, fuzzy matching, concatenated-initial expansion, or custom
normalization initially.

### Matching and ranking

All retained tokens must match word prefixes **within one name variant**.
Allow gaps and arbitrary token order. Search preferred names and aliases
independently; do not combine terms across different aliases of a person.

- `thom d` and `d thom` can find Thomas C. van Dijk.
- `t c v d` can match that name with ordinary one-letter prefixes.
- `tcvd` needs an already matching indexed alias; initials are not synthesized.
- `Müller`/`Muller` and `Jean-Luc`/`Jean Luc` follow tokenizer equivalences.

Use FTS5 BM25 relevance, selecting the best-matching name for each PID. Return
one hit per PID, at most `resultLimit`. Equal scores prefer a preferred-name
match, then lexical PID order. Exact names do not have a guaranteed special tier
above all prefix matches. For equally scoring nonpreferred aliases within the
same PID, choose the lexically first original alias text. This last tie-break
keeps `matchedName` deterministic without another relevance tier.

Do not return exact totals or `hasMore`, or read extra hits solely to produce
such an indicator. The normal result cap does not set `truncated` or `partial`.

### Best-effort search

If processing is stopped by an implementation work limit before ranked results
are established, available results may be returned with `partial: true`, even
if better matches were missed. Omit the flag for an ordinary completed search.
An empty ordinary result is `{"authors": []}`. Both flags can occur together.

Favor simple input/candidate bounds over complicated deadline accounting or
interrupted-query recovery. A SQLite interruption fails its statement; partial
policy is not a promise that useful rows can always be recovered. Mechanisms,
limits, and deadlines are implementation details documented in [service.md](service.md);
their tuning remains benchmark work. Unexpected
failures are still errors, not an excuse to label arbitrary failures “partial”.

Show a small explanatory frontend hint for successful partial or truncated
responses. Never silently treat these indicators as publication-list truncation.

## Bibliography: `GET /api/v1/publications?author=...`

Accept a **bare PID only**, not a full DBLP profile URL. Reject empty values,
whitespace/control characters, `?`, `#`, leading/trailing slashes, and empty path
components. Do not restrict numeric versus letter-based IDs or segment count.
Preserve case and leading zeros. Missing or malformed input is 400
`invalid_request`; a structurally valid but absent PID is 404 `author_not_found`.

Return the requested author profile, a dictionary of resolved authors, and the
complete supported bibliography. There is no pagination or backend publication
filtering. Valid artifacts retain no authors with zero supported publications.

- Dictionary keys are PIDs; each value's `id` equals its key. Values contain
  `id`, preferred `name`, and `kind`, not affiliations.
- Each resolved credit's `id` must have a dictionary entry. The requested author
  appears in its own bibliography and has consistent core data in both places.
- Each publication's `authors` array is in source order. Retain repeated PIDs;
  do not expose source ordinal numbers or gaps.
- Unresolved credits are inline `{id: null, name: "source name"}` objects, not
  dictionary identities. Do not fabricate a PID or add a navigation target.
- The frontend resolves references and deduplicates non-null PID membership per
  publication for storyline/coauthor calculations, while preserving bibliography
  credits for display. It must not turn every null credit into one character.
- Sort publications by descending `year`, then ascending lexical DBLP `key`.
- All bibliographic fields are flat. Omit missing optional fields; no `metadata`
  object, completeness flag, or presentation-specific `incomplete` kind.
- Preserve `pages`, `volume`, `issue`, and `publicationNumber` as strings. School
  names already joined by the importer remain one school string.
- `url` is always present: explicit primary document page first, otherwise DOI,
  otherwise another usable HTTP(S) document link, otherwise the constructed
  `https://dblp.org/rec/{key}`. Do not include an additional `dblpUrl` or alternate
  external links. A client can construct a DBLP backlink from the key.

Construct a complete response within a bounded resource budget. If a timeout or
size/work limit prevents this, return 503 `unavailable`, never a successful
partial bibliography. Do not stream publication responses initially. Generous
numeric resource limits will be chosen through benchmarking, not specified by
this protocol. Frontend filtering and storyline algorithms stay client-side.

## Errors

```ts
type ErrorCode =
  | "invalid_request" | "author_not_found" | "not_found"
  | "method_not_allowed" | "overloaded" | "unavailable" | "internal_error";
interface ErrorResponse {
  error: {
    code: ErrorCode;
    message: string;
    details?: Record<string, unknown>;
  };
}
```

| HTTP | Code | Meaning |
| --- | --- | --- |
| 400 | `invalid_request` | Missing/invalid/unknown/repeated or too-short parameters |
| 404 | `author_not_found` | Valid PID absent from the dataset |
| 404 | `not_found` | Unknown endpoint |
| 405 | `method_not_allowed` | Unsupported method |
| 429 | `overloaded` | Rejected due to load; include `Retry-After: 1` |
| 503 | `unavailable` | Not ready, temporarily unable to serve, or unable to complete a bibliography within limits |
| 500 | `internal_error` | Unexpected failure |

Example: `{"error": {"code": "invalid_request", "message": "Unknown query parameter: limti", "details": {"parameter": "limti"}}}`.

Use codes/statuses for machine behavior; messages explain specifics. Details
are optional and deliberately not an elaborate family of per-error schemas.
Validation errors may identify parameter names and limits. Unexpected failures
have generic public messages, without SQL, paths, or stack traces. Detailed
failures stay in server logs; do not log raw search text by default. No extra
request/diagnostic IDs initially.

Frontend recovery uses clear errors and manual retry, not automatic retry loops.
Respect `Retry-After` before permitting retry after 429. An unknown PID shows an
error and empty storyline, never an inferred replacement identity. Failed or
incomplete bibliography downloads must not become valid storylines. Refresh
preferred names from the returned requested-author profile when opening old
shared links.

## Readiness: `GET /readyz`

Initial agreed policy, revisitable after practical testing:

- Validate database compatibility/completion at startup.
- Report cached readiness without a SQLite query per probe; keep it independent
  of busy search workers. Ordinary overload does not mark the service unready.
- Ready: 200 `{"status": "ready"}`.
- Not ready, including a known fatal database failure: 503 with the ordinary
  `unavailable` error envelope.
- No separate liveness endpoint initially. A failure before the HTTP listener
  starts naturally cannot produce an HTTP readiness response.

## Fixtures and implementation follow-ups

[API fixtures](api-fixtures/README.md) are hand-authored synthetic examples used
by Rust serialization/HTTP tests and Playwright checks of the frontend adapter.
They are not captured production records. Types are maintained directly; no OpenAPI, JSON Schema, or type generation initially. Tests compare
JSON structure, not object member order.

Storage/importer prerequisites are implemented in version 0.2.0/schema version 2:

- Finalization caches actual publication/author row counts in `database_metadata`,
  atomically with the completion marker; shared metadata reads expose them.
- New imports require an expected MD5 and verify it against the compressed stream
  during ingestion, before normalization/publication.
- Existing version-1 artifacts are left untouched. Separate dev-v2 and full-v2
  builds completed, rather than backfilling/migrating older files. New storage
  helpers reject old schema versions.

The frontend adapter is implemented with build-time API-base configuration,
settings-driven search gating, dictionary resolution, manual retry/backoff,
partial/truncated hints, and stale-response protection. It retains a selectable
legacy DBLP adapter and existing shared-link encoding. Playwright checks cover
contract fixtures and real full-v2 search/bibliographies; no frontend unit-test
framework was added.

Remaining measurement work: cold-cache search, very large/concurrent
bibliographies, sustained load, and memory use. [Service documentation](service.md)
lists the initial worker/candidate/byte/time budgets and observed smoke results;
these need full-scale measurement and tuning, not protocol changes.

