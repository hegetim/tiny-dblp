/* SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
 * SPDX-License-Identifier: AGPL-3.0-or-later
 */

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Parser;
use time::{
    Date, OffsetDateTime,
    format_description::{self, well_known::Rfc3339},
};
use tiny_dblp_setup::{ImportOptions, import};
use tiny_dblp_shared::model::BuildMetadata;

#[derive(Parser)]
#[command(
    version,
    about = "Build a validated Publines SQLite database from a local DBLP .nt.gz dump"
)]
struct Args {
    /// Local gzip-compressed N-Triples snapshot (never downloaded automatically).
    #[arg(long)]
    input: PathBuf,
    /// New database path; existing files are never overwritten.
    #[arg(long)]
    output: PathBuf,
    /// Directory for disposable disk-backed staging, potentially many GB.
    #[arg(long)]
    staging_dir: PathBuf,
    /// Source snapshot date, YYYY-MM-DD.
    #[arg(long)]
    snapshot: String,
    /// Optional checksum provenance. Verify separately; this does not verify MD5.
    #[arg(long)]
    source_md5: Option<String>,
}

fn main() -> Result<()> {
    let args = Args::parse();
    Date::parse(
        &args.snapshot,
        &format_description::parse_borrowed::<2>("[year]-[month]-[day]")?,
    )
    .context("--snapshot must be a valid YYYY-MM-DD date")?;
    let metadata = BuildMetadata {
        source_snapshot: args.snapshot,
        source_filename: args
            .input
            .file_name()
            .context("input has no filename")?
            .to_string_lossy()
            .into(),
        source_md5: args.source_md5,
        built_at: OffsetDateTime::now_utc().format(&Rfc3339)?,
        importer_version: env!("CARGO_PKG_VERSION").into(),
    };
    let report = import(&ImportOptions {
        input: args.input,
        output: args.output,
        staging_dir: args.staging_dir,
        metadata,
    })?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
