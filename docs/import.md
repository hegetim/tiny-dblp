<!-- SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
     SPDX-License-Identifier: CC-BY-SA-4.0
-->

# RDF import

`tiny-dblp-setup` builds a complete serving database from a local official DBLP
RDF snapshot. Input is gzip-compressed N-Triples (`.nt.gz`), including concatenated
gzip members. Downloads, RDF-store provisioning, and preprocessing are not needed
by the importer. Download the source separately and verify its checksum first.

## Usage

```sh
cargo build --release -p tiny-dblp-setup

target/release/tiny-dblp-setup \
  --input /workspace/data/dblp/development/development-shuffled.nt.gz \
  --output /workspace/data/dblp/output/development.sqlite \
  --staging-dir /workspace/data/dblp/staging \
  --snapshot 2026-12-01 \
  > /workspace/data/dblp/output/development-import-report.json
```

The output path must not already exist. Choose a new path for each build; replace
an installed database separately while the service is stopped. Published files
retain owner-only temporary-file permissions; grant the service user read access
when deploying. The output parent and staging directories are created if
necessary. Relative paths also work.

`--snapshot` is a validated source date, not the current build date. The tool
records the actual input filename, current UTC RFC 3339 build time, and importer
version in database metadata.

`--source-md5 HEX` optionally records checksum provenance. It **does not verify**
the checksum; verify the input separately. In particular, do not attach the full
dump's checksum to an extracted development subset.

Progress goes to stderr, with total elapsed seconds on every message. Reading
and normalization updates include counts and phase-average processing rates.
Updates are checked every 1,000 triples/candidates and emitted after roughly five
seconds, as well as at million-triple/100,000-candidate milestones and phase end.
A slow individual record or SQLite operation can delay the next update.

Explicit messages identify candidate-list construction, data validation,
diagnostic counting, FTS building/checking, ANALYZE, SQLite integrity checking,
commit, and file synchronization/publication. Long SQLite operations have start
and completion/next-phase messages, not an internal percentage or ETA.

On successful completion, stdout contains a JSON report
with input/fact counts, publication/creator counts, exclusion and warning event
counts, and up to three examples per diagnostic category (at most 50 categories).
Examples are bounded so ordinary unsupported publications cannot hide all
examples of another problem. Counts describe diagnostic events; repeated resource
resolution after bounded-cache eviction can repeat a resource-level warning.

`--help` describes the command-line options. The importer does not configure or
start the HTTP service.

On SELinux hosts, correct Unix ownership alone is insufficient for bind mounts.
If multiple containers share the output directory, configure a shared label
(e.g. Docker's `:z`) as appropriate, rather than independently relabeling it with
private `:Z` mounts. A nested mount relabeled by another container can make the
builder's output directory inaccessible. The importer does not change security
labels or disable SELinux.

## Pipeline and resource use

1. Parse/decompress incrementally using a conforming RDF parser. Literal escapes
   are decoded; no regex or source-line adjacency assumptions are used.
2. Project only relevant predicates/classes into a disposable SQLite `facts`
   table, keyed by `(subject, predicate, value)`. This deduplicates RDF graph facts.
   Compact predicate/class codes reduce staging overhead. Resources and literals
   remain distinguishable through predicate shape validation and tagged resource
   keys; blank-node labels are preserved across the entire input stream.
3. Scan staged facts to build a disk-backed publication-candidate list. Candidates
   have `bibtexType` or an explicit withdrawal marker. No global author or
   publication collection is held in RAM.
4. Visit candidate subjects in deterministic order, resolve forward references
   through staging, and write eligible publications plus their authors to a
   separate private serving database. Person/profile caches have fixed entry
   limits, and writes are batched.
5. Run the shared finalizer: validate relations, rebuild/check FTS, collect query
   statistics, check SQLite integrity, and mark the build complete.
6. Close/sync the database, publish it without overwriting an existing path, and
   sync the destination directory. Staging is not shipped with the artifact.

Setup uses fixed workstation-oriented defaults: a 4 GiB staging SQLite cache,
a 512 MiB serving-database writer cache, and up to 262,144 entries in each of the
person-profile and PID-to-row-ID caches. Ordinary SQLite temporary work uses disk.
Allow several GiB of RAM for a full import; the low-memory serving target does
not apply to setup. These are cache budgets, allocated as needed, not hard
process-memory limits; parser buffers, cached profiles, individual large
resources, and SQLite internal structures use additional memory. Resource
processing is bounded by the largest individual publication/profile and fixed
caches, not the full graph. The generated artifact does not carry these setup
cache settings into the service.

Staging is deliberately disposable and uses disabled journaling/synchronization
for speed. The serving database does **not**: it uses normal transactions and
DELETE journaling. A build/validation failure before publication leaves the public
output path untouched. Normal error unwinding removes private files; abrupt
termination can leave `tiny-dblp-stage-*` or `.tiny-dblp-build-*` files. Remove such
files only after confirming that no active importer owns them. Imports restart
from scratch rather than resuming these files.

A complete snapshot has been imported successfully; see the baseline below.
Peak memory and staging disk usage were not recorded. Staging stores only a
projection, but textual resource keys and its B-tree can still require many GB. Allow room for staging, temporary work, the new database, and any old
installed database. Do not extrapolate full-snapshot time/space from the tiny
fixture or assume the workstation's initial 150 GB allowance is sufficient.

## Normalization rules

See [the accepted schema](schema.md) for the full storage contract.

- Supported `bibtexType` values: Article, Inproceedings, Incollection, Phdthesis.
  Broad classes such as Reference or Book do not override those values.
- Exclude explicit `Withdrawn` records first. Keep informal publications, marked
  as such; publication filtering remains a frontend responsibility otherwise.
- Require nonblank title, a positive year, ordered author credits, and at least
  one resolved DBLP PID. Missing optional fields do not invalidate a paper.
  Parse valid gYear timezone suffixes without changing the displayed year.
- Only author signatures establish authorship; editor-only people are not retained.
  Signature/publication links, positive ordinals, unique positions, and agreement
  with `authoredBy` are checked. Inconsistent publications are skipped with
  diagnostics, never reordered using triple encounter order. Repeated PIDs at
  distinct positions are retained and counted by the finalizer.
- Resolved authors always display their preferred names. If absent, choose the
  lexicographically first usable creator alias and warn. A named DBLP PID with
  neither a preferred name nor an alias **fails the build** rather than silently
  dropping or changing its identity. This is the conservative policy for the
  remaining exceptional missing-name case; no signature-name heuristic is applied.
- A genuinely missing/non-PID creator can be retained as a nullable credit with
  its signature name (or available creator name). All-unresolved publications are
  excluded because they cannot be retrieved by the PID endpoint. No synthetic PIDs
  are minted. Proper group PIDs and ambiguous PIDs remain ordinary identities.
- Creator classification precedence is ambiguous, group, person, unknown.
  Conflicting classes are diagnosed. Aliases never merge different PIDs.
- Primary affiliations win over former hints. If no primary description exists,
  retain explicitly former hints with their status. Generic affiliations do not
  imply current or former status. Resolve institution primary names where linked;
  otherwise use raw descriptions, including legacy primary-affiliation strings.
- For a journal, prefer a linked Journal stream's title, then the legacy journal
  literal. For a chapter/conference paper, prefer containing-publication titles,
  then Conference stream titles, then the legacy book-title field. For a thesis,
  prefer linked institution names, then legacy school descriptions. Join distinct
  school names in lexical order with ` and `, recording `multiple_schools_joined`
  as an informational diagnostic. Do not mix in legacy names when usable linked
  names exist. Other venue conflicts use lexical selection with diagnostics.
- Keep one usable external link: explicit primary, otherwise DOI, otherwise another
  document URL. Accept HTTP(S) URLs without embedded credentials. DOI resolver
  URLs are normalized to `https://doi.org/`; raw DOI strings are also accepted in
  the DOI field. Invalid links are diagnosed and ignored, not grounds for dropping
  a valid paper. If no link remains, store NULL for the eventual DBLP-backlink
  fallback in the API/adapter.
- Preserve text volume/issue, pagination, and article-number fields. Resolve core
  conflicts conservatively: multiple types or inconsistent year values exclude
  the record; alternate scalar titles/metadata use lexical order with warnings.

Only creators attached to finalized publications are inserted, so unsupported,
withdrawn, and inconsistent records cannot leave orphan people in the artifact.
Names and literals are Unicode-whitespace-trimmed; optional empty values are
omitted. Staging does not preserve language/datatype annotations in the normalized
projection, nor unrelated RDF properties.

## Tests and development results

```sh
cargo test --workspace --all-targets

# Requires the local real-data subset; override its directory if necessary.
TINY_DBLP_TEST_DATA=/workspace/data/dblp/development \
  cargo test -p tiny-dblp-setup --test import development_graphs_match -- --ignored
```

Synthetic fixtures test missing-PID credits, aliases and homonyms, group/ambiguous
identities, primary/former affiliation handling, author/editor roles, title
escaping, structured venue/school resolution, link selection, malformed input,
truncated/concatenated gzip, duplicate/conflicting triples, and safe publication.

Both real development graphs (sorted and shuffled) produce identical relational
content:

- 54,053 input triples; 16,781 projected distinct facts.
- 206 candidates; 117 publications and 248 creators retained.
- 2 withdrawn, 81 unsupported, 2 invalid/missing-year, and 4 authorless records
  excluded; zero unresolved credits in the real subset.
- Tim Hegemann: 13 retained publications. His other 5 source-authored records have
  unsupported Misc/data-artifact type.
- Thomas C. van Dijk: 54 retained publications.

The initial development artifact is about 184 KiB; size is not a full-dataset
estimate. Build timestamps and input filenames naturally differ between imports;
comparison tests exclude metadata, not domain data.

## Full-snapshot baseline

The 2026-12-01 snapshot completed successfully on 2026-12-03, with runner exit 0.
That run used the earlier conservative budgets (128 MiB staging, 32 MiB writer,
and 4,096 entries per person/ID cache). The larger defaults above have not yet
been benchmarked on the full snapshot.
Build log/report: `/workspace/data/dblp/output/full-2026-12-01.{log,sqlite}` and
`full-2026-12-01-report.json` in the same directory.

- 613,868,348 parsed triples; 322,042,356 projected distinct facts.
- 8,910,155 candidates; 8,738,175 publications and 4,244,698 creators retained.
- 171,980 exclusions: 120,002 unsupported types, 16,762 withdrawn records,
  32,604 authorless records, and 2,612 invalid/missing-year records. These sum
  exactly to candidates minus retained publications.
- Zero unresolved credits and zero unknown creator classifications.
- Database size: 4,380,299,264 bytes (4.08 GiB).
- Logged monotonic elapsed time: 13,607.3 seconds (about 3 h 47 min).
  Reading/staging: 8,088.2 s; candidate construction: 813.2 s; normalization:
  4,458.5 s; validation/indexing/publication: 247.4 s.
- Full foreign-key/semantic validation, FTS rebuild/integrity checking, and SQLite
  integrity checking passed. Build metadata is complete and schema version is 1.
  Post-build smoke tests verified protagonist counts (13/54) and a Tim Hegemann
  FTS lookup. This is not a concurrency/serving performance benchmark.
- Staging files were cleaned up. Peak staging space and peak RAM are unknown.

Nonfatal diagnostics were 7,533 affiliation-status warning events, 1,402
multiple-school selections, and 148 rejected link candidates. That baseline used
lexical single-school selection; subsequent imports now join multiple school
names as described above. The existing full database has not been rewritten.
Primary affiliation status and deterministic link fallback rules were applied;
these warnings are not necessarily errors in the source. Event counts need not
represent distinct creators.

The finalizer also found 521 repeated `(publication, PID)` credit groups. Credits
were preserved as designed. Storyline construction and coauthor-frequency counts
must deduplicate PIDs per publication; otherwise repeated source credits can
inflate counts or create duplicate members in a meeting. This should be handled
in service/frontend integration, not by guessing new author identities.
