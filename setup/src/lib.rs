/* SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
 * SPDX-License-Identifier: AGPL-3.0-or-later
 */

//! Offline, bounded-memory RDF projection and serving-database construction.

mod normalize;
mod progress;
mod stage;

use std::{collections::BTreeMap, fs, path::PathBuf};

use anyhow::{Context, Result, ensure};
use rusqlite::Connection;
use serde::Serialize;
use tempfile::NamedTempFile;
use tiny_dblp_shared::{database, model::BuildMetadata};

pub struct ImportOptions {
    pub input: PathBuf,
    pub output: PathBuf,
    pub staging_dir: PathBuf,
    pub metadata: BuildMetadata,
}

/// Aggregate counts are unbounded in coverage, but example messages are capped.
#[derive(Debug, Default, Serialize)]
pub struct ImportReport {
    pub triples_read: u64,
    pub facts_staged: u64,
    pub publication_candidates: u64,
    pub publications_written: u64,
    pub people_written: u64,
    pub unresolved_credits: i64,
    pub duplicate_author_pid_groups: i64,
    pub unknown_creator_kinds: i64,
    pub diagnostics: BTreeMap<String, u64>,
    pub examples: BTreeMap<String, Vec<String>>,
}

impl ImportReport {
    pub(crate) fn note(&mut self, kind: &str, subject: impl AsRef<str>) {
        *self.diagnostics.entry(kind.into()).or_default() += 1;
        if self.examples.len() < 50 || self.examples.contains_key(kind) {
            let examples = self.examples.entry(kind.into()).or_default();
            if examples.len() < 3 {
                examples.push(
                    subject
                        .as_ref()
                        .strip_prefix('I')
                        .unwrap_or(subject.as_ref())
                        .into(),
                );
            }
        }
    }
}

/// Never overwrites an existing output. All work remains private until a fully
/// validated artifact is closed, synced, and published without clobbering a file.
/// Staging and unfinished output are removed on normal error unwinding.
pub fn import(options: &ImportOptions) -> Result<ImportReport> {
    let mut progress = progress::Progress::new();
    progress.phase("Initializing import");
    ensure!(
        !options.output.try_exists()?,
        "output already exists: {}",
        options.output.display()
    );
    ensure!(
        options.input.is_file(),
        "input is not a file: {}",
        options.input.display()
    );
    let parent = options
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    fs::create_dir_all(parent)?;
    fs::create_dir_all(&options.staging_dir)?;
    let stage_file = NamedTempFile::with_prefix_in("tiny-dblp-stage-", &options.staging_dir)?;
    let output_file = NamedTempFile::with_prefix_in(".tiny-dblp-build-", parent)?;
    let mut output = Connection::open(output_file.path())?;
    // Fail on invalid metadata before processing an expensive source.
    database::initialize(&mut output, &options.metadata)?;
    output.execute_batch(
        "PRAGMA journal_mode = DELETE; PRAGMA cache_size = -1048576;
                          PRAGMA temp_store = FILE;",
    )?;
    let mut staging = Connection::open(stage_file.path())?;
    let mut report = ImportReport::default();
    progress.message(format_args!(
        "Staging database: {}",
        stage_file.path().display()
    ));
    progress.phase(format_args!(
        "Reading and staging {}",
        options.input.display()
    ));
    stage::load(
        &options.input,
        &options.metadata.source_md5,
        &mut staging,
        &mut report,
        &mut progress,
    )?;
    progress.phase("Normalizing supported publications");
    normalize::populate(&staging, &mut output, &mut report, &mut progress)?;
    ensure!(
        report.publications_written > 0,
        "no valid supported publications; diagnostics: {:?}",
        report.diagnostics
    );
    let validation = database::finalize_with_progress(&mut output, |step| progress.phase(step))
        .context("finalizing serving database")?;
    report.unresolved_credits = validation.unresolved_credits;
    report.duplicate_author_pid_groups = validation.duplicate_author_pid_groups;
    report.unknown_creator_kinds = validation.unknown_creator_kinds;
    database::check_ready(&output)?;
    progress.phase("Closing, syncing, and publishing serving database");
    output.close().map_err(|(_, error)| error)?;
    staging.close().map_err(|(_, error)| error)?;
    output_file.as_file().sync_all()?;
    output_file
        .persist_noclobber(&options.output)
        .map_err(|error| error.error)
        .with_context(|| format!("publishing {} without overwrite", options.output.display()))?;
    // The target platform is GNU/Linux: sync the directory entry as well.
    fs::File::open(parent)?.sync_all()?;
    progress.message(format_args!(
        "Published {} publications and {} creators to {}",
        report.publications_written,
        report.people_written,
        options.output.display()
    ));
    Ok(report)
}
