<!-- SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
     SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Tiny DBLP

A lightweight, Publines-specific backend built from official DBLP RDF snapshots.
See [the design document](tiny_dblp.md) for requirements and planned architecture,
and [the accepted schema](docs/schema.md) for tables, constraints, and RDF mappings.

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

Run the importer (see [RDF import instructions](docs/import.md) for arguments).
The service executable is still a scaffold:

```sh
cargo run -p tiny-dblp-setup -- <arguments>
cargo run -p tiny-dblp-service -- <arguments>
```

Release executables are written to `target/release/tiny-dblp-setup` and
`target/release/tiny-dblp-service`.

**Current status:** `shared` implements storage-domain types, the accepted
SQLite schema, atomic initialization/finalization, FTS rebuilding, validation,
and read-only database opening. `setup` streams a local `.nt.gz` dump through
disk-backed staging and normalization, then publishes a validated database without
overwriting existing files. Sorted/shuffled development imports match (117
publications, 248 creators). A full-snapshot import completed successfully in
about 3 h 47 min, producing 8,738,175 publications and 4,244,698 creators in a
4.08 GiB database; see [import results and warnings](docs/import.md#full-snapshot-baseline).
HTTP endpoints and search ranking in `service` are not implemented yet.

Database lifecycle helpers are in `tiny_dblp_shared::database`:

- `initialize`: create an empty, versioned database with incomplete build metadata.
- `finalize`: validate content, rebuild/check FTS, collect statistics, and atomically
  mark the build complete; return nonfatal diagnostic counts.
- `open_read_only`: open an existing completed database with cheap compatibility
  checks, without creating files or running full integrity scans.

Importers must still enforce RDF policies (withdrawn/type filtering, preferred
names, signature consistency, affiliation selection, and external URL choice).
Builders supply UTC RFC 3339 build timestamps and checkpoint/close any WAL files
before publishing an artifact. Internal integer keys are never API identities.

A [development dataset extractor](setup/examples/README.md) is available as a
Cargo example. It selects a small feature-oriented graph from a local DBLP
snapshot and produces sorted and shuffled `.nt.gz` files with a coverage report.
Local datasets live outside the repository in `/workspace/data/dblp/development`.
Run its tests with `cargo test --workspace --all-targets`.

Commit the workspace `Cargo.lock` to keep application builds reproducible.
