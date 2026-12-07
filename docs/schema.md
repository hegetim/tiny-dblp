<!-- SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
     SPDX-License-Identifier: CC-BY-SA-4.0
-->

# SQLite schema

Status: accepted. The serving schema and database lifecycle are implemented in
[`shared`](../shared/src/lib.rs). The [RDF importer](import.md) implements staging
and normalization in `setup`; the [HTTP service](service.md) reads this artifact.
This refines the storage model in [the design document](../tiny_dblp.md),
informed by the real development dataset.

Schema version 2 implements the [API v1 contract](api.md)'s cached publication/
author counts in `database_metadata` and mandatory source MD5. Setup verifies that
checksum against the compressed input. Existing version-1 artifacts are not
modified or migrated; rebuild to a new path when adopting version 2.

## 1. Design decisions

- Separate the final serving database from temporary RDF staging tables.
- Use compact integer keys internally; preserve DBLP PIDs and publication keys
  as unique external identifiers. Integer keys may change between rebuilds and
  must never appear as API identities.
- Use preferred names consistently in responses. Keep aliases separately for
  search; never identify or merge people by name.
- Preserve ordered author credits, not just unordered person/publication edges.
- Treat every author as having a PID under normal operation. Retain the agreed
  nullable-person fallback for unexpected source records and diagnose its use.
- Store only valid supported publications and creators who author at least one
  such publication. Groups and ambiguous creators are not excluded.
- Prefer explicitly primary affiliation hints; if none are available, retain
  explicitly former affiliations as clearly labeled fallback hints.
- Keep bibliographic metadata as ordinary columns, not an opaque JSON blob.
- Serve an immutable database. Updates are complete rebuilds, not migrations of
  a live database.

The `people` name is shorthand for searchable creator identities, including
consortia and ambiguous proxies; it does not assert that every row is a person.

## 2. Relationships

```text
people ──< person_names ──> person_name_fts
   │
   ├─────< person_affiliations
   │
   └─────< publication_authors >───── publications
                  │
                  └── nullable person reference for an unresolved credit
```

A single person can have many aliases and affiliations. A publication has an
ordered list of credits and at most one selected external link. Author lookup
finds publications through `publication_authors`, then retrieves all their
credits, not only the requested author's credit.

## 3. Serving DDL

This is the accepted **final database**, not a staging schema. The executable DDL
is in [`shared/src/schema.sql`](../shared/src/schema.sql), with transactional
connection setup/version stamping in `shared::database`. SQLite `STRICT`
tables catch accidental storage-type errors; semantic RDF validation remains
an importer responsibility. SQLite 3.37 or newer is required for `STRICT`;
bundled SQLite must also include FTS5.

```sql
PRAGMA foreign_keys = ON;
PRAGMA application_id = 0x54444250; -- ASCII TDBP
PRAGMA user_version = 2;           -- serving schema version

CREATE TABLE database_metadata (
    id               INTEGER PRIMARY KEY CHECK (id = 1),
    source_snapshot  TEXT NOT NULL,
    source_filename  TEXT NOT NULL,
    source_md5       TEXT NOT NULL CHECK (
        length(source_md5) = 32 AND source_md5 NOT GLOB '*[^0-9a-fA-F]*'
    ),                              -- verified by setup against compressed input
    built_at         TEXT NOT NULL,  -- UTC RFC 3339
    importer_version TEXT NOT NULL,
    publication_count INTEGER CHECK (publication_count >= 0),
    author_count     INTEGER CHECK (author_count >= 0),
    complete         INTEGER NOT NULL DEFAULT 0 CHECK (complete IN (0, 1)),
    CHECK (complete = 0 OR (publication_count IS NOT NULL AND author_count IS NOT NULL))
) STRICT;

CREATE TABLE people (
    id             INTEGER PRIMARY KEY,
    pid            TEXT NOT NULL UNIQUE CHECK (length(trim(pid)) > 0),
    preferred_name TEXT NOT NULL CHECK (length(trim(preferred_name)) > 0),
    kind           TEXT NOT NULL CHECK (
        kind IN ('person', 'group', 'ambiguous', 'unknown')
    )
) STRICT;

CREATE TABLE person_names (
    id        INTEGER PRIMARY KEY,
    person_id INTEGER NOT NULL REFERENCES people(id),
    name      TEXT NOT NULL CHECK (length(trim(name)) > 0),
    UNIQUE (person_id, name)
) STRICT;

CREATE TABLE person_affiliations (
    person_id INTEGER NOT NULL REFERENCES people(id),
    name      TEXT NOT NULL CHECK (length(trim(name)) > 0),
    status    TEXT NOT NULL CHECK (status IN ('primary', 'former')),
    PRIMARY KEY (person_id, name)
) STRICT, WITHOUT ROWID;

CREATE TABLE publications (
    id                 INTEGER PRIMARY KEY,
    dblp_key           TEXT NOT NULL UNIQUE CHECK (length(trim(dblp_key)) > 0),
    kind               TEXT NOT NULL CHECK (
        kind IN ('article', 'inproceedings', 'incollection', 'phdthesis')
    ),
    title              TEXT NOT NULL CHECK (length(trim(title)) > 0),
    year               INTEGER NOT NULL CHECK (year > 0),
    informal           INTEGER NOT NULL CHECK (informal IN (0, 1)),
    journal            TEXT,
    booktitle          TEXT,
    school             TEXT,
    volume             TEXT,
    issue              TEXT,
    pagination         TEXT,
    publication_number TEXT,
    link_url           TEXT CHECK (link_url IS NULL OR length(trim(link_url)) > 0)
) STRICT;

CREATE TABLE publication_authors (
    publication_id INTEGER NOT NULL REFERENCES publications(id),
    position       INTEGER NOT NULL CHECK (position >= 1),
    person_id      INTEGER REFERENCES people(id),
    unresolved_name TEXT,
    PRIMARY KEY (publication_id, position),
    CHECK (
        (person_id IS NOT NULL AND unresolved_name IS NULL)
        OR
        (person_id IS NULL AND unresolved_name IS NOT NULL
            AND length(trim(unresolved_name)) > 0)
    )
) STRICT, WITHOUT ROWID;

CREATE INDEX publication_authors_by_person
    ON publication_authors (person_id, publication_id)
    WHERE person_id IS NOT NULL;

CREATE VIRTUAL TABLE person_name_fts USING fts5 (
    name,
    content = 'person_names',
    content_rowid = 'id',
    tokenize = 'unicode61 remove_diacritics 2'
);
```

### Why these constraints?

- Source MD5 is required and must be 32 hexadecimal digits. File verification
  belongs to setup; SQL cannot prove which input a caller used.
- `publication_count`/`author_count` are NULL while building and populated from
  the final tables within finalization's transaction. A complete marker requires
  both nonnegative counts; a failure rolls back the counts and marker together.
  Author counts include all retained creator kinds, not aliases or credit rows.
- PID and publication-key uniqueness prevent identity duplication.
- Names are deliberately **not globally unique**: homonyms are valid.
- `(person_id, name)` removes repeated aliases for the same identity without
  merging different identities or spellings.
- Author positions are unique per publication. Gaps are allowed; preserve source
  ordinals rather than requiring consecutive numbering.
- There is deliberately no uniqueness constraint on `(publication_id, person_id)`:
  preserve source credits and report repeated PIDs rather than silently deleting
  or merging credits. Distinct-publication lookup must not return duplicates.
- A credit has either a resolved identity or an unresolved display name. No
  shared synthetic PID, and no repeated preferred name in each resolved credit.
- Select one external publication link during import and store it directly on
  the publication. There is no separate link table or link collection in the API.
- Optional metadata is nullable. For example, an article without volume/pages is
  still retained when title, year, and authors are meaningful.
- SQLite foreign keys do not enforce minimum child counts. Final validation
  checks that every publication has credits and every retained person has a
  supported, valid authored publication.

## 4. RDF mapping and retention rules

### People and names

- PID: strip the exact `https://dblp.org/pid/` prefix from creator IRIs; preserve
  the remaining identifier verbatim. Validate unexpected URI forms explicitly.
- Preferred name: `primaryCreatorName`.
- Aliases: distinct `creatorName` values plus the preferred name, which must
  always have a `person_names` row so preferred-name search cannot miss it.
- Classification: `AmbiguousCreator` takes precedence; otherwise `Group`, then
  `Person`, otherwise `unknown`. Diagnose unexpected combinations of classes.
- If a referenced PID has no usable preferred name, use a deterministic
  alias fallback with an import warning. The importer fails with a diagnostic
  if a required PID has no usable preferred name or alias; it does not silently
  relabel that identity or turn it into a missing-PID credit. See `import.md`.
- Decode RDF literal escapes with the RDF parser. SQL strings contain actual
  Unicode, not source `\\u` escape sequences.
- Preserve display spelling. Search normalization is separate from identity.

### Affiliations

Retain distinct descriptions from typed `PrimaryAffiliation` resources and
legacy `primaryAffiliation` values. Prefer an institution's primary name when
an explicit affiliation-to-institution link is available; otherwise use the
raw affiliation description.

If any usable primary descriptions exist, retain those hints. Otherwise retain
usable descriptions from explicit `FormerAffiliation` nodes as fallback hints,
with `status = 'former'`. Do **not** infer that generic `Affiliation` or
`affiliatedWith` means current or former: their schema semantics allow both.
Return an empty list only when neither category supplies a usable description.
Multiple primary or fallback former affiliations are allowed. Without reliable
source dates, do not claim a former affiliation is the most recent one.

Store the status separately from the name, not as a `formerly ` prefix in the
database. The proposed API returns objects such as
`{"name": "Example University", "status": "former"}`; the frontend displays
`formerly Example University`. This keeps historical status explicit and avoids
presenting an old affiliation as current. Conflicting primary/former descriptions
prefer the primary designation, with an import diagnostic.

No institution table is proposed initially. The RDF staging phase can resolve
institution names and then store just the descriptions needed for disambiguation.
This avoids retaining institution graphs, locations, and inverse membership lists
in the serving database. We can normalize institutions later if size measurements
justify it; multiple descriptions referring to the same institution may remain
separate initially if the source provides no reliable identity link.

### Publications

- External key: strip `https://dblp.org/rec/` from the publication IRI.
- Select type using `bibtexType`, not only broad RDF classes: a `Reference` can
  have supported `Incollection` type; a thesis can have RDF class `Book`.
- Required data: supported type, nonblank title after Unicode whitespace trimming,
  parseable positive integer year, and author credits. Avoid arbitrary title-length
  or punctuation heuristics that could discard valid titles.
- Propose retaining only publications with at least one resolved PID, because an
  all-unresolved publication cannot be reached through this service's author-ID
  endpoint. Diagnose such an exception; it should not occur under our working
  assumption. Partially unresolved publications remain intact.
- `Informal` sets the informal flag independently of the bibliographic type.
- Exclude any publication explicitly typed `dblp:Withdrawn`, even if it has a
  supported bibliographic type and otherwise complete metadata. Apply this
  exclusion before finalizing publications and determining which people to retain.
  Record the exclusion count in import diagnostics; do not retain withdrawn
  records, their credits, or their links in the serving database.
- Withdrawal is determined by the explicit RDF class, not by guessing from titles
  or notes. Do not equate withdrawal with `Informal`, and do not automatically
  exclude other publications sharing a title or a version relationship.
- Keep optional fields when available; missing venue/DOI/pages never makes an
  otherwise valid supported publication invalid.
- `pagination`, `publication_number`, `volume`, and `issue` are text: preserve
  ranges and nonnumeric designators without inventing integer interpretations.
- Resolve venue/school names from structured source links when possible, with
  legacy literal fields as fallbacks. For theses, join distinct resolved school
  names in lexical order with ` and ` (for example `School A and School B`). If
  no linked institution supplies a name, apply the same rule to legacy school
  descriptions. Keep the single `school` column; no schema migration is needed.
  Other venue conflicts retain a deterministic selection rule rather than
  concatenating unrelated venues.
- Select the relevant journal or containing-book/conference title for the existing
  frontend model. Full stream/series graphs, arbitrary notes, ORCIDs, and version
  relations are not stored initially. Version relations can be added when backend
  duplicate/version filtering is implemented.

### Author credits

Use `AuthorSignature` nodes, `signatureCreator`, and `signatureOrdinal` to build
ordered credits. `editedBy`, `createdBy`, and editor signatures do not establish
authorship. Use `authoredBy` as a consistency check against signature membership.

All resolved credits display `people.preferred_name`; original signature spelling
is not stored per publication because name unification was agreed. If an
exceptional signature lacks a resolvable PID, retain its source name in
`unresolved_name` and report it. The API returns `id: null` for that credit; the
frontend displays it without navigation and excludes it from storyline algorithms.

Conflicting ordinals, signature/publication inconsistencies, and disagreement
between `authoredBy` and signatures must be reported, not silently repaired using
triple encounter order.

### Links

Select one usable external URL during import, in this order:

1. An explicitly designated `primaryDocumentPage`.
2. A DOI URL from `doi` (or a DOI-resolver URL among `documentPage` values).
3. Another `documentPage` URL.

An explicitly primary non-DOI URL wins over a non-primary DOI: DOI preference is
only a fallback when no usable primary URL is designated. Validate URL candidates
in the importer. If a preference level contains multiple candidates, choose
lexicographically after deduplication for deterministic output; diagnose multiple
conflicting primary URLs. Do not retain the discarded alternatives.

Store the result in `publications.link_url`. If no usable external URL exists,
store NULL and have the API construct the DBLP record URL as the entry's link. Thus the frontend still receives exactly one usable entry link.
DBLP backlinks are constructed from PIDs/keys, not duplicated in storage.

## 5. Search indexing

The FTS table is an **external-content index** of `person_names`; names are not
stored a second time as FTS content. Keep its default positional information for
now; storage reductions or dedicated prefix indexes need measurement first.

Build it once after loading aliases:

```sql
INSERT INTO person_name_fts(person_name_fts) VALUES ('rebuild');
INSERT INTO person_name_fts(person_name_fts, rank)
    VALUES ('integrity-check', 1);
```

No maintenance triggers are needed because the serving database is immutable.
Any subsequent builder changes to names require another rebuild.

For partial input, construct quoted/escaped token-prefix expressions, conceptually
`"thomas"* AND "d"*`, rather than treating user input as raw FTS syntax. Tokens can
match anywhere in the name, so `Thomas C. van Dijk` is a candidate. Rank candidate
aliases with FTS5 BM25 scores, then select the best name per PID and apply the
agreed score/preferred-name/PID/alias tie-breaks in Rust.

`unicode61` provides its documented case handling and Latin diacritic removal;
it is not general transliteration or full Unicode case folding. Matching uses
the tokenizer's defined prefix behavior for initials and non-Latin scripts;
custom transliteration and concatenated-initial expansion are deferred.

No typo-specific index is included in the current schema. Add one only after prefix/alias
search works and full-scale measurements justify its design.

## 6. Lookup/index strategy

Existing primary/unique keys support:

1. PID -> `people.id` via the unique PID index.
2. Person -> distinct publication IDs via `publication_authors_by_person`.
3. Publication -> ordered credits via `(publication_id, position)`.
4. Person -> aliases/affiliations via their person-leading keys.

Retrieve the target's publication IDs once, then bulk-join metadata, credits,
preferred names, and the selected publication link in a few queries. Avoid a query
per paper or author. Do not join credits and affiliations into an unrestricted
Cartesian product. A request-local temporary table of selected publication IDs is
one option that avoids enormous `IN` parameter lists on read-only main databases.

No year/title/venue index is proposed yet: there are no corresponding backend
filters, and indexing unused access paths increases database size. The API
orders publications by `(year DESC, dblp_key ASC)` and credits by source position;
this ordering is not a dependency of the storyline algorithm.

No `ON DELETE CASCADE` is needed for an immutable artifact. Resolve/prune staging
records before populating final tables, rather than relying on runtime deletion.

## 7. Staging and publication of a build

Staging is a separate, disposable SQLite file or equivalent disk-backed store.
It handles arbitrary triple order and forward references. The implemented
`facts` projection and `candidates` table retain only selected predicates and
identifiers needed to resolve people, author signatures, affiliations, venues,
and supported publications; see [the importer](import.md).

Do not ship staging tables or raw RDF. Populate publication and identity parents
before their credits, resolving each retained publication without first loading
all people into memory. Insert only people participating in retained publications.

Before publication:

- Verify all foreign keys and SQLite integrity.
- Validate required fields, credit ordinals, and authored-publication membership.
- Confirm every person's preferred name is in the alias table.
- Report skipped records, missing optional metadata, unknown classifications,
  unresolved credits, duplicate PIDs within a paper, and source inconsistencies.
- Rebuild/check FTS; run optimizer statistics collection (`ANALYZE`/appropriate
  `PRAGMA optimize`) after loading/indexing.
- Cache retained publication/author counts and set `complete = 1` atomically
  after successful validation. Close/sync the DELETE-journal database cleanly
  before publication.

The service opens the main database read-only and checks `application_id`,
`user_version`, and the singleton complete marker at startup. Full integrity
scans belong in the builder, not every startup or health request. Database schema
mismatches are explicit errors, never silently accepted.

## 8. Accepted decisions

1. **Affiliations:** prefer explicitly primary descriptions; when none are
   available, use explicitly former descriptions labeled `formerly`. Preserve
   the status separately and never display former affiliations as current.
2. **Bibliography fields:** retain simple nullable columns and one selected link;
   defer institution/venue dictionaries and version-relation tables.
3. **Exceptional credits:** retain nullable references as a diagnosed fallback;
   omit all-unresolved publications from this PID-indexed database.
4. **Preferred-name fallback:** use a deterministic available alias with a warning
   when the preferred-name field is absent. The importer conservatively aborts
   if a retained publication requires a PID with no usable name at all; no
   signature-name heuristic or silent identity substitution is applied.
5. **Ordering:** return publications by descending year then ascending DBLP key,
   and credits by source ordinal. Publines sorts the received list by ascending
   year for storyline construction; that frontend order is not the API order.

The development dataset can validate all normal relationships, homonyms, aliases,
ambiguity/group classification, and primary/former affiliation handling. Separate
synthetic fixtures must cover missing PIDs, conflicting ordinals, and missing
preferred names. No implementation should assume sorted or adjacent RDF triples.
