<!-- SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
     SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Tiny DBLP

A lightweight, [Publines](https://github.com/hegetim/publines)-specific backend built from official [DBLP](https://dblp.org/) RDF snapshots.
See [the design document](tiny_dblp.md) for requirements and architecture,
and [the accepted schema](docs/schema.md) for tables, constraints, and RDF mappings.
The [API v1 contract](docs/api.md), [decision register](docs/api-decisions.md), and
[JSON fixtures](docs/api-fixtures/README.md) define the implemented Publines protocol.

## Workspace

| Directory | Cargo package | Responsibility |
| --- | --- | --- |
| `service/` | `tiny-dblp-service` | Read SQLite and serve the JSON API |
| `setup/` | `tiny-dblp-setup` | Stream a local RDF dump into SQLite |
| `shared/` | `tiny-dblp-shared` | Shared types, schema definitions, and utilities |

The executable crates depend on the shared library, not on each other. Keep
RDF-specific dependencies in `setup` and HTTP-specific dependencies in `service`.
Dependency versions and package settings can be centralized in the root manifest.

## Development

Use Rust 1.89 or newer. SQLite (including FTS5) is bundled through rusqlite;
no separately installed SQLite library or extensions are needed.

```sh
cargo build --workspace
cargo test --workspace --all-targets
cargo fmt --all -- --check
cargo build --workspace --release
```

Run the importer (see [RDF import instructions](docs/import.md) for arguments)
or the [read-only JSON service](docs/service.md):

```sh
cargo run -p tiny-dblp-setup -- <arguments>
TINY_DBLP_DB=/workspace/data/dblp/output/development-v2.sqlite \
  cargo run -p tiny-dblp-service
```

The service defaults to `127.0.0.1:8080`. Try `/readyz`, `/api/v1/info`,
`/api/v1/authors?q=thom+d`, or `/api/v1/publications?author=34/1878`.

Native release executables are written to `target/release/tiny-dblp-setup` and
`target/release/tiny-dblp-service`. These link against the build environment's
C runtime; bundled SQLite does not imply a fully static executable. See
[GNU/Linux release compatibility](docs/service.md#gnulinux-release-compatibility)
for a tested glibc-2.17 build targeting older hosts.

**Current status:** `shared` implements storage-domain types, the accepted
SQLite schema, atomic initialization/finalization, FTS rebuilding, validation,
and read-only database opening. `setup` streams a local `.nt.gz` dump through
disk-backed staging and normalization, then publishes a validated database without
overwriting existing files. Sorted/shuffled development imports match (117
publications, 248 creators). A full-snapshot import completed successfully in
about 3 h 47 min, producing 8,738,175 publications and 4,244,698 creators in a
4.08 GiB database. The cache-tuned schema-2 rebuild completed in about 1 h 17 min
with 4.87 GiB peak RSS: roughly 3x faster, with unchanged retained counts. See
[import benchmarks and warnings](docs/import.md#full-snapshot-v2-benchmark).
Version 0.2.0 writes schema version 2: setup requires `--source-md5`, verifies
compressed input while streaming, and caches retained publication/author counts
in metadata during finalization. Old artifacts are not migrated or modified;
rebuild to a new path. `service` implements API v1 with bounded read-only queries,
FTS5 prefix/alias search, complete dictionary-packed bibliographies, cached
info/readiness, and explicit overload/errors. Contract fixtures and dev-v2 HTTP
checks pass. Publines now uses the snapshot adapter by default, retains a
selectable legacy DBLP adapter, and preserves existing shared-link encoding.
Playwright checks against full-v2 verify search, complete 13/54 bibliographies,
coauthor navigation, error/retry handling, and stale-request protection. Cold-cache,
very-large-bibliography, and sustained-load serving benchmarks remain.

Database lifecycle helpers are in `tiny_dblp_shared::database`:

- `initialize`: create an empty, versioned database with incomplete build metadata.
- `finalize`: validate content, cache publication/author row counts, rebuild/check
  FTS, collect statistics, and atomically mark complete; return nonfatal diagnostics.
- `open_read_only`: open an existing completed database with cheap compatibility
  checks, without creating files or running full integrity scans.

Importers must still enforce RDF policies (withdrawn/type filtering, preferred
names, signature consistency, affiliation selection, and external URL choice).
Builders supply UTC RFC 3339 build timestamps and close/sync the finalized
DELETE-journal database before publishing it. Internal integer keys are never API identities.

A [development dataset extractor](setup/examples/README.md) is available as a
Cargo example. It selects a small feature-oriented graph from a local DBLP
snapshot and produces sorted and shuffled `.nt.gz` files with a coverage report.
Local datasets live outside the repository in `/workspace/data/dblp/development`.
Run its tests with `cargo test --workspace --all-targets`.

Commit the workspace `Cargo.lock` to keep application builds reproducible.
