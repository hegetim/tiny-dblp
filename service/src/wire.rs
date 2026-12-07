/* SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
 * SPDX-License-Identifier: AGPL-3.0-or-later
 */

//! API v1 DTOs. Storage row IDs never cross this boundary.

use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};
use tiny_dblp_shared::model;

macro_rules! wire_enum {
    ($name:ident, $storage:ident, $($variant:ident),+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "lowercase")]
        pub enum $name { $($variant),+ }
        impl From<model::$storage> for $name {
            fn from(value: model::$storage) -> Self {
                match value { $(model::$storage::$variant => Self::$variant),+ }
            }
        }
    };
}
wire_enum!(CreatorKind, PersonKind, Person, Group, Ambiguous, Unknown);
wire_enum!(
    PublicationKind,
    PublicationKind,
    Article,
    Inproceedings,
    Incollection,
    Phdthesis
);
wire_enum!(AffiliationStatus, AffiliationStatus, Primary, Former);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Author {
    pub id: Arc<str>,
    pub name: String,
    pub kind: CreatorKind,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Affiliation {
    pub name: String,
    pub status: AffiliationStatus,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    #[serde(flatten)]
    pub author: Author,
    pub affiliations: Vec<Affiliation>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    #[serde(flatten)]
    pub profile: Profile,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_name: Option<String>,
}

/// Constructors emit flags only as `Some(true)`, never `Some(false)` or null.
#[derive(Debug, Serialize, Deserialize)]
pub struct SearchResponse {
    pub authors: Vec<SearchHit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partial: Option<bool>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Credit {
    Resolved { id: Arc<str> },
    Unresolved { id: (), name: String },
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Publication {
    pub key: String,
    pub kind: PublicationKind,
    pub title: String,
    pub year: i64,
    pub informal: bool,
    pub url: String,
    pub authors: Vec<Credit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub booktitle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub school: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pages: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publication_number: Option<String>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bibliography {
    pub author: Profile,
    pub authors_by_id: BTreeMap<Arc<str>, Author>,
    pub publications: Vec<Publication>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dataset {
    pub snapshot: String,
    pub built_at: String,
    #[serde(rename = "sourceMD5")]
    pub source_md5: String,
    pub importer_version: String,
    pub publication_count: i64,
    pub author_count: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchSettings {
    pub min_query_length: usize,
    pub max_query_length: usize,
    pub max_query_tokens: usize,
    pub result_limit: usize,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Info {
    pub dataset: Dataset,
    pub search: SearchSettings,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidRequest,
    AuthorNotFound,
    NotFound,
    MethodNotAllowed,
    Overloaded,
    Unavailable,
    InternalError,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: ErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct ErrorResponse {
    pub error: ErrorBody,
}
