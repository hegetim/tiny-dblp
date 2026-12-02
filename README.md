<!-- SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
     SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Tiny DBLP

A lightweight, Publines-specific backend built from official DBLP RDF snapshots.
See [the design document](tiny_dblp.md) for requirements and planned architecture.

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

Use a Rust toolchain supporting edition 2024 (Rust 1.85 or newer).

```sh
cargo build --workspace
cargo test --workspace
cargo fmt --all -- --check
cargo build --workspace --release
```

Once implemented, run each executable with:

```sh
cargo run -p tiny-dblp-setup -- <arguments>
cargo run -p tiny-dblp-service -- <arguments>
```

Release executables are written to `target/release/tiny-dblp-setup` and
`target/release/tiny-dblp-service`.

**Current status:** workspace scaffold only. Both executables report that their
functionality is not implemented and exit unsuccessfully. No RDF import,
database schema, API, or search implementation exists yet.

Commit the workspace `Cargo.lock` to keep application builds reproducible.
