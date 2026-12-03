/* SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
 * SPDX-License-Identifier: AGPL-3.0-or-later
 */

//! Shared data types, database schema definitions, and utilities for Tiny DBLP.
//!
//! Keep RDF import logic in `tiny-dblp-setup` and HTTP/search implementation in
//! `tiny-dblp-service` so their dependencies remain independent.

pub mod database;
pub mod model;
