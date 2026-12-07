/* SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
 * SPDX-License-Identifier: AGPL-3.0-or-later
 */

//! Storage-domain types. Integer keys are private to a database build, not API IDs.
//! These types deliberately do not define the eventual HTTP JSON contract.

use std::{fmt, str::FromStr};

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown {kind} value: {value:?}")]
pub struct InvalidEnumValue {
    pub kind: &'static str,
    pub value: String,
}

macro_rules! sql_enum {
    ($(#[$meta:meta])* pub enum $name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name { $($variant),+ }

        impl $name {
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl FromStr for $name {
            type Err = InvalidEnumValue;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                match value {
                    $($text => Ok(Self::$variant)),+,
                    _ => Err(InvalidEnumValue { kind: stringify!($name), value: value.into() }),
                }
            }
        }

        impl ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
                Ok(ToSqlOutput::Borrowed(ValueRef::Text(self.as_str().as_bytes())))
            }
        }

        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                value.as_str()?.parse().map_err(|error| FromSqlError::Other(Box::new(error)))
            }
        }
    };
}

sql_enum! {
    /// A DBLP creator classification, not a classification inferred from its name.
    pub enum PersonKind {
        Person => "person",
        Group => "group",
        Ambiguous => "ambiguous",
        Unknown => "unknown",
    }
}

sql_enum! {
    pub enum PublicationKind {
        Article => "article",
        Inproceedings => "inproceedings",
        Incollection => "incollection",
        Phdthesis => "phdthesis",
    }
}

impl PublicationKind {
    /// Broad RDF types such as Book and Reference are insufficient for this mapping.
    pub fn from_bibtex_iri(iri: &str) -> Option<Self> {
        match iri.strip_prefix("http://purl.org/net/nknouf/ns/bibtex#")? {
            "Article" => Some(Self::Article),
            "Inproceedings" => Some(Self::Inproceedings),
            "Incollection" => Some(Self::Incollection),
            "Phdthesis" => Some(Self::Phdthesis),
            _ => None,
        }
    }
}

sql_enum! {
    pub enum AffiliationStatus {
        Primary => "primary",
        Former => "former",
    }
}

/// Supplied by the builder. Dates are UTC RFC 3339. The source MD5 is required;
/// setup verifies it against the compressed input before finalization/publication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildMetadata {
    pub source_snapshot: String,
    pub source_filename: String,
    pub source_md5: String,
    pub built_at: String,
    pub importer_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseMetadata {
    pub build: BuildMetadata,
    /// Retained row counts, absent until finalization; always present when ready.
    pub publication_count: Option<i64>,
    pub author_count: Option<i64>,
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub id: i64,
    pub pid: String,
    pub preferred_name: String,
    pub kind: PersonKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonName {
    pub id: i64,
    pub person_id: i64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Affiliation {
    pub person_id: i64,
    pub name: String,
    pub status: AffiliationStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publication {
    pub id: i64,
    pub dblp_key: String,
    pub kind: PublicationKind,
    pub title: String,
    pub year: i64,
    pub informal: bool,
    pub journal: Option<String>,
    pub booktitle: Option<String>,
    pub school: Option<String>,
    pub volume: Option<String>,
    pub issue: Option<String>,
    pub pagination: Option<String>,
    pub publication_number: Option<String>,
    /// One selected external URL; None means the frontend uses a DBLP backlink.
    pub link_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreditAuthor {
    Resolved { person_id: i64 },
    Unresolved { name: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorCredit {
    pub publication_id: i64,
    /// One-based source ordinal. Gaps are permitted.
    pub position: i64,
    pub author: CreditAuthor,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_sql_round_trips() -> rusqlite::Result<()> {
        let conn = rusqlite::Connection::open_in_memory()?;
        for value in [
            PersonKind::Person,
            PersonKind::Group,
            PersonKind::Ambiguous,
            PersonKind::Unknown,
        ] {
            assert_eq!(
                conn.query_row("SELECT ?1", [value], |row| row.get::<_, PersonKind>(0))?,
                value
            );
        }
        for value in [
            PublicationKind::Article,
            PublicationKind::Inproceedings,
            PublicationKind::Incollection,
            PublicationKind::Phdthesis,
        ] {
            assert_eq!(
                conn.query_row("SELECT ?1", [value], |row| row.get::<_, PublicationKind>(0))?,
                value
            );
        }
        for value in [AffiliationStatus::Primary, AffiliationStatus::Former] {
            assert_eq!(
                conn.query_row("SELECT ?1", [value], |row| row
                    .get::<_, AffiliationStatus>(0))?,
                value
            );
        }
        assert!(
            conn.query_row("SELECT 'editor'", [], |row| row.get::<_, PersonKind>(0))
                .is_err()
        );
        assert!(
            conn.query_row("SELECT 1", [], |row| row.get::<_, PersonKind>(0))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn only_supported_bibtex_types_are_mapped() {
        for (name, expected) in [
            ("Article", PublicationKind::Article),
            ("Inproceedings", PublicationKind::Inproceedings),
            ("Incollection", PublicationKind::Incollection),
            ("Phdthesis", PublicationKind::Phdthesis),
        ] {
            assert_eq!(
                PublicationKind::from_bibtex_iri(&format!(
                    "http://purl.org/net/nknouf/ns/bibtex#{name}"
                )),
                Some(expected)
            );
            assert_eq!(
                expected.to_string().parse::<PublicationKind>().unwrap(),
                expected
            );
        }
        assert_eq!(
            PublicationKind::from_bibtex_iri("http://purl.org/net/nknouf/ns/bibtex#Proceedings"),
            None
        );
        assert_eq!(
            PublicationKind::from_bibtex_iri("https://dblp.org/rdf/schema#Book"),
            None
        );
        assert!("Article".parse::<PublicationKind>().is_err());
    }
}
