<!-- SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
     SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Development dataset extraction

`extract_dev_dataset` selects a small, feature-oriented graph of real DBLP
triples. It is an offline development utility, **not** the production importer.
Its sampling code is compiled only as a Cargo example, not into the normal setup
or service executable. It shares setup's RDF dependencies; the service does not
link those dependencies.

```sh
cargo run --release -p tiny-dblp-setup --example extract_dev_dataset -- \
  /workspace/data/dblp/source/dblp-2026-12-01.nt.gz \
  /workspace/data/dblp/development
```

The utility makes multiple streaming passes over the gzip source with bounded
resource-block buffering. It selects examples of publication classes and BibTeX
types, optional metadata, Unicode/escaped titles, author-team sizes, aliases,
homonyms, ambiguous identities, groups, affiliations, and version links.
It also selects the bibliographies of Tim Hegemann and Thomas C. van Dijk,
and explicitly samples distinct PIDs with preferred names `Wei Wang` and
`Manish Singh` to exercise homonyms even if the source omits homonym links.

Linked author, signature, venue, institution, affiliation, identifier, and
version resources are included through a restricted structural closure. External
URLs and inverse collections are deliberately not crawled. Inverse institution
`affiliates` triples are omitted to avoid filling the subset with unrelated
membership lists. Most coauthors have
only a partial bibliography: this is a development sample, not a local mirror.

Outputs:

- `development.nt.gz`: source triples, deduplicated and lexically sorted.
- `development-shuffled.nt.gz`: the same triples in deterministic shuffled order.
- `coverage.json`: selected resource IDs, selection reasons, class/predicate
  counts, provenance, and unresolved structural references.

To add newly implemented feature selectors to an existing subset without
throwing away its selected examples, append `--extend` to the command. This
checks the source filename/size against the existing report and uses the existing
subset as a starting point. Without that flag, extraction starts from scratch.

Both gzip files have deterministic timestamps. N-Triples comments and blank lines
from the source are not retained. Literals and blank-node labels are preserved.
The final graph is validated using a conforming RDF parser; an unresolved
structural dependency causes extraction to exit unsuccessfully.

Discovery uses the inspected official dump's resource-block organization (a
named resource followed by its associated blank-node statements). This sampling
optimization is **not a guarantee about RDF ordering**. The production importer
must handle arbitrary triple order; the shuffled sample exists to test that.

A feature may not occur in the source sample. In particular, do not manufacture
an unresolved author by deleting an inconvenient PID from real data. Synthetic
edge cases should live in separate, clearly identified test fixtures.

Source metadata is CC0. Generated datasets should have CC0 `.license` sidecars;
keep the full dump and generated data outside the repository. See the dataset's
README and coverage report for snapshot-specific results.
