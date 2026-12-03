/* SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
 * SPDX-License-Identifier: AGPL-3.0-or-later
 */

//! Human-readable stderr progress; never mixed into the JSON report on stdout.

use std::time::{Duration, Instant};

pub(crate) struct Progress {
    started: Instant,
    phase_started: Instant,
    last_update: Instant,
}

impl Progress {
    pub(crate) fn new() -> Self {
        let now = Instant::now();
        Self {
            started: now,
            phase_started: now,
            last_update: now,
        }
    }

    pub(crate) fn message(&self, message: impl std::fmt::Display) {
        eprintln!(
            "[elapsed {:.1}s] {message}",
            self.started.elapsed().as_secs_f64()
        );
    }

    pub(crate) fn phase(&mut self, message: impl std::fmt::Display) {
        self.phase_started = Instant::now();
        self.last_update = self.phase_started;
        self.message(message);
    }

    /// Called at bounded batch intervals, not for each RDF triple.
    pub(crate) fn count(
        &mut self,
        done: u64,
        unit: &str,
        detail: impl std::fmt::Display,
        force: bool,
    ) {
        if force || self.last_update.elapsed() >= Duration::from_secs(5) {
            let rate = done as f64 / self.phase_started.elapsed().as_secs_f64().max(0.001);
            self.message(format_args!(
                "{done} {unit}; {rate:.0} {unit}/s (phase average); {detail}"
            ));
            self.last_update = Instant::now();
        }
    }
}
