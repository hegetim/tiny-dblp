/* SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
 * SPDX-License-Identifier: AGPL-3.0-or-later
 */

//! Extract a feature-oriented, real-data development graph from DBLP N-Triples.
//! This samples the snapshot's contiguous resource blocks; it is NOT the importer.
//! Every emitted graph is RDF-parsed and checked for missing structural links.

use flate2::{Compression, GzBuilder, read::MultiGzDecoder};
use oxrdfio::{RdfFormat, RdfParser};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;
use std::time::Instant;

const D: &str = "https://dblp.org/rdf/schema#";
const TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
const MAX_BLOCK: usize = 8 * 1024 * 1024;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Default)]
struct Sample {
    lines: BTreeSet<String>,
    reasons: BTreeMap<String, BTreeSet<String>>,
    required: BTreeSet<String>,
    subjects: HashSet<String>,
    seeds: BTreeSet<String>,
    protagonists: BTreeSet<String>,
    bibliography_examples: BTreeMap<String, usize>,
}

// Fast lexical framing only, for the official dump's one-triple-per-line layout.
// Literal contents remain opaque. A conforming parser validates the final graph.
fn terms(line: &str) -> Option<(&str, &str, &str)> {
    let mut t = line.trim_end().splitn(3, ' ');
    Some((
        t.next()?,
        t.next()?.strip_prefix('<')?.strip_suffix('>')?,
        t.next()?,
    ))
}

fn iri_object(object: &str) -> Option<&str> {
    object
        .strip_prefix('<')?
        .split_once('>')
        .map(|(iri, _)| iri)
}

fn local_predicate(predicate: &str) -> &str {
    predicate.strip_prefix(D).unwrap_or(predicate)
}

fn structural(predicate: &str) -> bool {
    matches!(
        local_predicate(predicate),
        "authoredBy"
            | "editedBy"
            | "createdBy"
            | "hasSignature"
            | "signatureCreator"
            | "signatureInstitution"
            | "hasAffiliation"
            | "affiliatedWith"
            | "affiliationInstitution"
            | "affiliationSpan"
            | "hasLocation"
            | "publishedInStream"
            | "publishedAsPartOf"
            | "thesisAcceptedBy"
            | "hasVersion"
            | "isVersion"
            | "isVersionOf"
            | "versionConcept"
            | "versionInstance"
    ) || matches!(
        predicate,
        "http://purl.org/spar/datacite/hasIdentifier"
            | "http://www.w3.org/2006/time#hasBeginning"
            | "http://www.w3.org/2006/time#hasEnd"
            | "http://www.opengis.net/ont/geosparql#hasGeometry"
    )
}

impl Sample {
    fn add(&mut self, root: &str, block: &[String], reason: &str) {
        self.reasons
            .entry(reason.into())
            .or_default()
            .insert(root.into());
        for line in block {
            // Inverse institution membership can list tens of thousands of
            // unrelated people. The forward person links suffice for our graph.
            if terms(line).is_some_and(|(_, p, _)| local_predicate(p) == "affiliates") {
                continue;
            }
            if let Some((subject, predicate, object)) = terms(line) {
                self.subjects.insert(subject.into());
                // All blank-node objects are local structural dependencies.
                if object.starts_with("_:") {
                    if let Some(id) = object.split_whitespace().next() {
                        self.required.insert(id.into());
                    }
                } else if structural(predicate)
                    && let Some(iri) = iri_object(object)
                    && iri.starts_with("https://dblp.org/")
                {
                    self.required.insert(format!("<{iri}>"));
                }
            }
            self.lines.insert(line.clone());
        }
    }

    fn feature(&mut self, root: &str, block: &[String], feature: &str) {
        let count = self.reasons.get(feature).map_or(0, BTreeSet::len);
        if count < 2 {
            self.add(root, block, feature);
            if root.starts_with("<https://dblp.org/pid/") {
                self.seeds.insert(root.into());
            }
        }
    }

    fn discover(&mut self, root: &str, block: &[String]) {
        let publication = root.starts_with("<https://dblp.org/rec/");
        let person = root.starts_with("<https://dblp.org/pid/");
        let mut names = 0;
        let mut authors = 0;
        let mut signatures = 0;
        let mut creators = 0;
        let mut dois = 0;
        let mut pages = false;
        let mut affiliations = 0;
        let mut title = String::new();
        let mut features = BTreeSet::new();
        for line in block {
            let Some((subject, predicate, object)) = terms(line) else {
                continue;
            };
            let pred = local_predicate(predicate);
            if predicate == TYPE
                && subject == root
                && let Some(class) = iri_object(object).and_then(|i| i.strip_prefix(D))
            {
                features.insert(format!("class:{class}"));
            }
            match pred {
                "bibtexType" if subject == root => {
                    if let Some(kind) = iri_object(object) {
                        features.insert(format!(
                            "bibtex:{}",
                            kind.rsplit('#').next().unwrap_or(kind)
                        ));
                    }
                }
                "authoredBy" if subject == root => authors += 1,
                "hasSignature" if subject == root => signatures += 1,
                "signatureCreator" => creators += 1,
                "doi" if subject == root => dois += 1,
                "pagination" if subject == root => pages = true,
                "creatorName" if subject == root => names += 1,
                "hasAffiliation" if subject == root => affiliations += 1,
                "title" if subject == root => title = object.into(),
                "signatureDblpName" | "creatorName" | "primaryCreatorName" => {
                    if object == "\"Tim Hegemann\" ." || object == "\"Thomas C. van Dijk\" ." {
                        features.insert("named-protagonist".into());
                        if person {
                            self.protagonists.insert(root.into());
                        }
                    }
                    if !object.is_ascii() || object.contains("\\u") || object.contains("\\U") {
                        features.insert("unicode-name".into());
                    }
                    if pred == "primaryCreatorName" && person {
                        for name in ["Wei Wang", "Manish Singh"] {
                            if object == format!("\"{name}\" .") {
                                features.insert(format!("homonym-name:{name}"));
                            }
                        }
                    }
                }
                "homonymousCreator" if person => {
                    features.insert("homonym".into());
                    // One counterpart per sampled profile is enough; do not expand
                    // all homonym links recursively into an enormous name cluster.
                    if self.reasons.get("homonym").map_or(0, BTreeSet::len) < 2
                        && let Some(iri) = iri_object(object)
                    {
                        self.seeds.insert(format!("<{iri}>"));
                        self.required.insert(format!("<{iri}>"));
                    }
                }
                "publicationNumber"
                | "publishedInJournalVolumeIssue"
                | "thesisAcceptedBy"
                | "thesisAcceptedBySchool"
                | "publishedInStream"
                | "publishedInBookChapter"
                | "isVersionOf"
                | "hasVersion"
                | "isVersion"
                | "monthOfPublication" => {
                    features.insert(format!("predicate:{pred}"));
                }
                _ => {}
            }
        }
        if publication {
            if authors == 0 {
                features.insert("no-authors".into());
            }
            if authors == 1 {
                features.insert("single-author".into());
            }
            if authors >= 3 {
                features.insert("multiple-authors".into());
            }
            if authors >= 100 {
                features.insert("large-team".into());
            }
            if signatures > creators {
                features.insert("signature-without-creator".into());
            }
            if dois == 0 {
                features.insert("no-doi".into());
            }
            if dois > 1 {
                features.insert("multiple-dois".into());
            }
            if !pages {
                features.insert("no-pagination".into());
            }
            if !title.is_ascii() || title.contains("\\u") || title.contains("\\U") {
                features.insert("unicode-title".into());
            }
            if title.contains("\\\"") {
                features.insert("escaped-quote-title".into());
            }
            if title.contains("\\\\") {
                features.insert("escaped-backslash-title".into());
            }
            if title.contains("<sub>") || title.contains("<sup>") {
                features.insert("markup-title".into());
            }
        }
        if person {
            if names > 1 {
                features.insert("multiple-aliases".into());
            }
            if affiliations > 1 {
                features.insert("multiple-affiliations".into());
            }
            if affiliations == 0 {
                features.insert("no-affiliation".into());
            }
        }
        for feature in features {
            if feature == "named-protagonist" {
                self.add(root, block, &feature);
            } else {
                self.feature(root, block, &feature);
            }
        }
    }

    fn include(&mut self, root: &str, block: &[String], discovery: bool, bibliography: bool) {
        if discovery {
            self.discover(root, block);
        }
        let wanted = self.required.contains(root)
            || block
                .iter()
                .filter_map(|l| terms(l))
                .any(|(s, _, _)| self.required.contains(s));
        if wanted {
            self.add(root, block, "linked-metadata");
        }
        if bibliography && root.starts_with("<https://dblp.org/rec/") {
            let mut selected = false;
            for line in block {
                let Some((_, predicate, object)) = terms(line) else {
                    continue;
                };
                if local_predicate(predicate) != "authoredBy" {
                    continue;
                }
                let Some(iri) = iri_object(object) else {
                    continue;
                };
                let pid = format!("<{iri}>");
                if self.protagonists.contains(&pid) {
                    selected = true;
                }
                if self.seeds.contains(&pid) {
                    let n = self.bibliography_examples.entry(pid).or_default();
                    if *n < 2 {
                        *n += 1;
                        selected = true;
                    }
                }
            }
            if selected {
                self.add(root, block, "seed-author-publication");
            }
        }
    }

    fn missing(&self) -> Vec<String> {
        self.required
            .iter()
            .filter(|id| !self.subjects.contains(*id))
            .cloned()
            .collect()
    }
}

fn scan(path: &Path, sample: &mut Sample, pass: usize) -> Result<()> {
    let started = Instant::now();
    let mut input = BufReader::with_capacity(1024 * 1024, MultiGzDecoder::new(File::open(path)?));
    let mut line = String::new();
    let mut root = String::new();
    let mut block = Vec::new();
    let mut block_size = 0;
    let mut count = 0u64;
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            break;
        }
        count += 1;
        if count.is_multiple_of(50_000_000) {
            eprintln!(
                "pass {pass}: {count} lines, {:.0}s, {} selected triples",
                started.elapsed().as_secs_f64(),
                sample.lines.len()
            );
        }
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let subject = line.split_whitespace().next().ok_or("missing subject")?;
        if subject.starts_with('<') && subject != root {
            if !block.is_empty() {
                let before = sample.lines.len();
                sample.include(&root, &block, pass == 1, pass == 2);
                // Discovery and bibliography passes must visit the whole dump.
                // Later closure-only passes can stop once all links are filled.
                if pass >= 3 && sample.lines.len() != before && sample.missing().is_empty() {
                    block.clear();
                    break;
                }
            }
            root = subject.into();
            block.clear();
            block_size = 0;
        }
        block_size += line.len();
        if block_size > MAX_BLOCK {
            return Err(format!("resource block exceeds {MAX_BLOCK} bytes: {root}").into());
        }
        block.push(line.clone());
    }
    if !block.is_empty() {
        sample.include(&root, &block, pass == 1, pass == 2);
    }
    eprintln!(
        "pass {pass} complete: {count} lines, {:.1}s, {} selected triples, {} unresolved dependencies",
        started.elapsed().as_secs_f64(),
        sample.lines.len(),
        sample.missing().len()
    );
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 3 && !(args.len() == 4 && args[3] == "--extend") {
        return Err("usage: extract_dev_dataset INPUT.nt.gz OUTPUT_DIRECTORY [--extend]".into());
    }
    let input = Path::new(&args[1]);
    let output = Path::new(&args[2]);
    fs::create_dir_all(output)?;
    let mut sample = Sample::default();
    if args.len() == 4 {
        let report: serde_json::Value =
            serde_json::from_reader(File::open(output.join("coverage.json"))?)?;
        if report["source_bytes"].as_u64() != Some(input.metadata()?.len())
            || report["source"].as_str() != input.file_name().and_then(|n| n.to_str())
        {
            return Err("existing subset belongs to another source snapshot".into());
        }
        let old = BufReader::new(MultiGzDecoder::new(File::open(
            output.join("development.nt.gz"),
        )?))
        .lines()
        .map(|line| line.map(|s| s + "\n"))
        .collect::<std::io::Result<Vec<_>>>()?;
        sample.add("", &old, "retained-subset");
        sample.reasons = serde_json::from_value(report["selection_reasons"].clone())?;
        sample.seeds = serde_json::from_value(report["seed_authors"].clone())?;
        sample.protagonists = serde_json::from_value(report["protagonists"].clone())?;
        eprintln!("Extending {} existing triples", sample.lines.len());
    }
    scan(input, &mut sample, 1)?;
    scan(input, &mut sample, 2)?;
    for pass in 3..=6 {
        if sample.missing().is_empty() {
            break;
        }
        let before = sample.lines.len();
        scan(input, &mut sample, pass)?;
        if sample.lines.len() == before {
            break;
        }
    }
    let missing = sample.missing();
    let mut nt = Vec::new();
    for line in &sample.lines {
        nt.extend_from_slice(line.as_bytes());
    }
    let mut triples = 0;
    let mut predicates = BTreeMap::new();
    let mut classes = BTreeMap::new();
    for result in RdfParser::from_format(RdfFormat::NTriples).for_reader(nt.as_slice()) {
        let quad = result?;
        triples += 1;
        *predicates
            .entry(quad.predicate.as_str().to_string())
            .or_insert(0usize) += 1;
        if quad.predicate.as_str() == TYPE {
            *classes.entry(quad.object.to_string()).or_insert(0usize) += 1;
        }
    }
    let mut gzip = GzBuilder::new().mtime(0).write(
        BufWriter::new(File::create(output.join("development.nt.gz"))?),
        Compression::default(),
    );
    gzip.write_all(&nt)?;
    gzip.finish()?.flush()?;
    // Deterministic alternate order catches accidental assumptions about adjacency.
    let mut shuffled: Vec<_> = sample.lines.iter().collect();
    let mut state = 0x4d595df4d0f33173u64;
    for i in (1..shuffled.len()).rev() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        shuffled.swap(i, (state as usize) % (i + 1));
    }
    let mut gzip = GzBuilder::new().mtime(0).write(
        BufWriter::new(File::create(output.join("development-shuffled.nt.gz"))?),
        Compression::default(),
    );
    for line in shuffled {
        gzip.write_all(line.as_bytes())?;
    }
    gzip.finish()?.flush()?;
    let checksum = fs::read_to_string(format!("{}.md5", input.display()))
        .ok()
        .and_then(|text| text.split_whitespace().next().map(str::to_owned));
    let license = "SPDX-FileCopyrightText: Schloss Dagstuhl - Leibniz-Zentrum für Informatik GmbH\nSPDX-License-Identifier: CC0-1.0\n";
    for name in ["development.nt.gz", "development-shuffled.nt.gz"] {
        fs::write(output.join(format!("{name}.license")), license)?;
    }
    let report = json!({
        "source": input.file_name().unwrap().to_string_lossy(),
        "source_bytes": input.metadata()?.len(),
        "source_md5_sidecar": checksum,
        "checksum_validation": "not performed by this extractor; verify the source separately",
        "schema": "https://dblp.org/rdf/schema-2026-09-07",
        "triples": triples,
        "uncompressed_bytes": nt.len(),
        "subject_count": sample.subjects.len(),
        "protagonists": sample.protagonists,
        "seed_authors": sample.seeds,
        "selection_reasons": sample.reasons,
        "predicate_counts": predicates,
        "class_counts": classes,
        "missing_structural_subjects": missing,
        "limitations": [
            "Feature-oriented, not statistically representative; unrelated examples included.",
            "Only named protagonists have their complete source-authored bibliography selected; most other authors have partial bibliographies.",
            "External URLs, ontology terms, inverse collections, and recursively expanding homonym/organization/venue relationships are not followed.",
            "Extractor discovery assumes the official snapshot's contiguous resource blocks; final output is RDF-parsed and structural references are checked.",
            "Synthetic invalid/unsupported edge cases must be tested separately; this graph contains real source triples only."
        ]
    });
    fs::write(
        output.join("coverage.json"),
        serde_json::to_string_pretty(&report)? + "\n",
    )?;
    if !missing.is_empty() {
        return Err(format!(
            "{} unresolved structural subjects; inspect coverage.json",
            missing.len()
        )
        .into());
    }
    eprintln!(
        "Wrote {triples} triples ({} uncompressed bytes) to {}",
        nt.len(),
        output.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(text: &str) -> Vec<String> {
        text.lines().map(|line| format!("{line}\n")).collect()
    }

    #[test]
    fn preserves_literal_escaping_and_parses_selected_rdf() {
        let root = "<https://dblp.org/rec/example>";
        let lines = block(concat!(
            "<https://dblp.org/rec/example> <https://dblp.org/rdf/schema#title> \"A \\\"quoted\\\" title.\" .\n",
            "<https://dblp.org/rec/example> <https://dblp.org/rdf/schema#bibtexType> <http://purl.org/net/nknouf/ns/bibtex#Phdthesis> .\n"
        ));
        let mut sample = Sample::default();
        sample.discover(root, &lines);
        assert!(sample.reasons.contains_key("escaped-quote-title"));
        assert!(sample.reasons.contains_key("bibtex:Phdthesis"));
        let nt = sample.lines.into_iter().collect::<String>();
        assert_eq!(
            RdfParser::from_format(RdfFormat::NTriples)
                .for_reader(nt.as_bytes())
                .collect::<std::result::Result<Vec<_>, _>>()
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn recognizes_escaped_unicode_without_rewriting_source_literals() {
        let root = "<https://dblp.org/pid/example>";
        let lines = block(
            "<https://dblp.org/pid/example> <https://dblp.org/rdf/schema#primaryCreatorName> \"J\\u00FCrgen\" .",
        );
        let mut sample = Sample::default();
        sample.discover(root, &lines);
        assert!(sample.reasons.contains_key("unicode-name"));
        assert!(sample.lines.iter().any(|line| line.contains("\\u00FC")));
    }

    #[test]
    fn identical_preferred_names_keep_distinct_person_ids() {
        let mut sample = Sample::default();
        for pid in ["a", "b"] {
            let root = format!("<https://dblp.org/pid/{pid}>");
            let lines = block(&format!(
                "{root} <https://dblp.org/rdf/schema#primaryCreatorName> \"Manish Singh\" ."
            ));
            sample.discover(&root, &lines);
        }
        assert_eq!(sample.reasons["homonym-name:Manish Singh"].len(), 2);
        assert_eq!(sample.seeds.len(), 2);
    }

    #[test]
    fn retains_signatures_without_a_creator() {
        let root = "<https://dblp.org/rec/example>";
        let lines = block(concat!(
            "<https://dblp.org/rec/example> <https://dblp.org/rdf/schema#hasSignature> _:credit .\n",
            "_:credit <https://dblp.org/rdf/schema#signatureDblpName> \"Example Consortium\" .\n"
        ));
        let mut sample = Sample::default();
        sample.discover(root, &lines);
        assert!(sample.reasons.contains_key("signature-without-creator"));
        assert!(sample.missing().is_empty());
        assert_eq!(sample.lines.len(), 2);
    }

    #[test]
    fn structural_closure_excludes_external_documents_and_inverse_collections() {
        let root = "<https://dblp.org/pid/example>";
        let lines = block(concat!(
            "<https://dblp.org/pid/example> <https://dblp.org/rdf/schema#hasAffiliation> _:affiliation .\n",
            "_:affiliation <https://dblp.org/rdf/schema#affiliationInstitution> <https://dblp.org/inst/example> .\n",
            "<https://dblp.org/pid/example> <https://dblp.org/rdf/schema#homepage> <https://example.org> .\n",
            "<https://dblp.org/pid/example> <https://dblp.org/rdf/schema#authorOf> <https://dblp.org/rec/unselected> .\n"
        ));
        let mut sample = Sample::default();
        sample.add(root, &lines, "test");
        assert_eq!(
            sample.missing(),
            vec!["<https://dblp.org/inst/example>".to_string()]
        );
    }

    #[test]
    fn alias_seeds_receive_publication_examples_without_expanding_all_coauthors() {
        let mut sample = Sample::default();
        sample.seeds.insert("<https://dblp.org/pid/seed>".into());
        let lines = block(concat!(
            "<https://dblp.org/rec/example> <https://dblp.org/rdf/schema#authoredBy> <https://dblp.org/pid/seed> .\n",
            "<https://dblp.org/rec/example> <https://dblp.org/rdf/schema#authoredBy> <https://dblp.org/pid/coauthor> .\n"
        ));
        sample.include("<https://dblp.org/rec/example>", &lines, false, true);
        assert!(sample.reasons.contains_key("seed-author-publication"));
        assert!(sample.required.contains("<https://dblp.org/pid/coauthor>"));
        assert!(!sample.seeds.contains("<https://dblp.org/pid/coauthor>"));
    }
}
