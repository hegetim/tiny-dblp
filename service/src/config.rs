/* SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
 * SPDX-License-Identifier: AGPL-3.0-or-later
 */

use crate::wire::SearchSettings;
use anyhow::{Context, Result, ensure};
use std::{env, net::SocketAddr, path::PathBuf, time::Duration};

#[derive(Debug, Clone)]
pub struct Config {
    pub database: PathBuf,
    pub bind: SocketAddr,
    pub concurrency: usize,
    pub min_query_length: usize,
    pub search_limit: usize,
}
impl Config {
    pub fn from_env() -> Result<Self> {
        let database = env::var_os("TINY_DBLP_DB")
            .context("set TINY_DBLP_DB to a complete schema-2 SQLite database")?
            .into();
        let bind = match env::var("TINY_DBLP_BIND") {
            Ok(text) => text,
            Err(env::VarError::NotPresent) => "127.0.0.1:8080".into(),
            Err(error) => return Err(error.into()),
        }
        .parse()
        .context("invalid TINY_DBLP_BIND")?;
        let value = |key: &str, default| -> Result<usize> {
            match env::var(key) {
                Ok(text) => text.parse().with_context(|| format!("invalid {key}")),
                Err(env::VarError::NotPresent) => Ok(default),
                Err(error) => Err(error.into()),
            }
        };
        let config = Self {
            database,
            bind,
            concurrency: value("TINY_DBLP_CONCURRENCY", 2)?,
            min_query_length: value("TINY_DBLP_MIN_QUERY_LENGTH", 3)?,
            search_limit: value("TINY_DBLP_SEARCH_LIMIT", 25)?,
        };
        config.validate()?;
        Ok(config)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=8).contains(&self.concurrency),
            "concurrency must be 1..=8"
        );
        ensure!(
            (1..=64).contains(&self.min_query_length),
            "minimum query length must be 1..=64"
        );
        ensure!(
            (1..=100).contains(&self.search_limit),
            "search result limit must be 1..=100"
        );
        Ok(())
    }
    pub fn search_settings(&self) -> SearchSettings {
        SearchSettings {
            min_query_length: self.min_query_length,
            max_query_length: 64,
            max_query_tokens: 8,
            result_limit: self.search_limit,
        }
    }
}

/// Implementation guardrails, not additional API guarantees. Benchmark on full data.
#[derive(Debug, Clone)]
pub struct Limits {
    pub search_candidates: usize,
    pub search_time: Duration,
    pub bibliography_time: Duration,
    pub publications: usize,
    pub credits: usize,
    pub response_bytes: usize,
    pub working_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            search_candidates: 5_000,
            search_time: Duration::from_millis(500),
            bibliography_time: Duration::from_secs(10),
            publications: 10_000,
            credits: 1_000_000,
            response_bytes: 64 * 1024 * 1024,
            working_bytes: 64 * 1024 * 1024,
        }
    }
}
