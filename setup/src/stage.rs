/* SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
 * SPDX-License-Identifier: AGPL-3.0-or-later
 */

//! Disposable, disk-backed, deduplicated RDF projection. No input-order assumptions.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, BufReader, Read},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use flate2::read::MultiGzDecoder;
use oxrdf::{NamedOrBlankNode, Term};
use oxrdfio::{RdfFormat, RdfParser};
use rusqlite::{Connection, params};

use crate::ImportReport;

pub(crate) const D: &str = "https://dblp.org/rdf/schema#";
const TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";

#[derive(Clone, Copy)]
#[repr(i64)]
pub(crate) enum Field {
    Type,
    Kind,
    Title,
    Year,
    HasSignature,
    AuthoredBy,
    SignatureCreator,
    SignatureOrdinal,
    SignaturePublication,
    SignatureName,
    PreferredName,
    Alias,
    PrimaryAffiliation,
    HasAffiliation,
    AffiliationInstitution,
    AffiliationRaw,
    InstitutionPrimaryName,
    InstitutionName,
    Journal,
    Booktitle,
    Stream,
    StreamPrimaryTitle,
    StreamTitle,
    PartOf,
    School,
    ThesisInstitution,
    Volume,
    Issue,
    Pages,
    PublicationNumber,
    PrimaryDocument,
    Document,
    Doi,
}

#[derive(Clone, Copy)]
enum Shape {
    Resource,
    Literal,
    Url,
    Class,
}

fn field(iri: &str) -> Option<(Field, Shape)> {
    if iri == TYPE {
        return Some((Field::Type, Shape::Class));
    }
    let (field, shape) = match iri.strip_prefix(D)? {
        "bibtexType" => (Field::Kind, Shape::Resource),
        "title" => (Field::Title, Shape::Literal),
        "yearOfPublication" => (Field::Year, Shape::Literal),
        "hasSignature" => (Field::HasSignature, Shape::Resource),
        "authoredBy" => (Field::AuthoredBy, Shape::Resource),
        "signatureCreator" => (Field::SignatureCreator, Shape::Resource),
        "signatureOrdinal" => (Field::SignatureOrdinal, Shape::Literal),
        "signaturePublication" => (Field::SignaturePublication, Shape::Resource),
        "signatureDblpName" => (Field::SignatureName, Shape::Literal),
        "primaryCreatorName" => (Field::PreferredName, Shape::Literal),
        "creatorName" => (Field::Alias, Shape::Literal),
        "primaryAffiliation" => (Field::PrimaryAffiliation, Shape::Literal),
        "hasAffiliation" => (Field::HasAffiliation, Shape::Resource),
        "affiliationInstitution" => (Field::AffiliationInstitution, Shape::Resource),
        "affiliationInstitutionRawString" => (Field::AffiliationRaw, Shape::Literal),
        "primaryInstitutionName" => (Field::InstitutionPrimaryName, Shape::Literal),
        "institutionName" => (Field::InstitutionName, Shape::Literal),
        "publishedInJournal" => (Field::Journal, Shape::Literal),
        "publishedInBook" => (Field::Booktitle, Shape::Literal),
        "publishedInStream" => (Field::Stream, Shape::Resource),
        "primaryStreamTitle" => (Field::StreamPrimaryTitle, Shape::Literal),
        "streamTitle" => (Field::StreamTitle, Shape::Literal),
        "publishedAsPartOf" => (Field::PartOf, Shape::Resource),
        "thesisAcceptedBySchool" => (Field::School, Shape::Literal),
        "thesisAcceptedBy" => (Field::ThesisInstitution, Shape::Resource),
        "publishedInJournalVolume" => (Field::Volume, Shape::Literal),
        "publishedInJournalVolumeIssue" => (Field::Issue, Shape::Literal),
        "pagination" => (Field::Pages, Shape::Literal),
        "publicationNumber" => (Field::PublicationNumber, Shape::Literal),
        "primaryDocumentPage" => (Field::PrimaryDocument, Shape::Url),
        "documentPage" => (Field::Document, Shape::Url),
        "doi" => (Field::Doi, Shape::Url),
        _ => return None,
    };
    Some((field, shape))
}

fn class(iri: &str) -> Option<&str> {
    match iri.strip_prefix(D)? {
        "AuthorSignature" => Some("author"),
        "EditorSignature" => Some("editor"),
        "Person" => Some("person"),
        "Group" => Some("group"),
        "AmbiguousCreator" => Some("ambiguous"),
        "PrimaryAffiliation" => Some("primary"),
        "FormerAffiliation" => Some("former"),
        "Informal" => Some("informal"),
        "Withdrawn" => Some("withdrawn"),
        "Journal" => Some("journal"),
        "Conference" => Some("conference"),
        "Series" => Some("series"),
        _ => None,
    }
}

fn subject(value: &NamedOrBlankNode) -> String {
    match value {
        NamedOrBlankNode::NamedNode(node) => format!("I{}", node.as_str()),
        NamedOrBlankNode::BlankNode(node) => format!("B{}", node.as_str()),
    }
}

fn value(term: &Term, shape: Shape) -> Option<String> {
    match (shape, term) {
        (Shape::Resource, Term::NamedNode(n)) => Some(format!("I{}", n.as_str())),
        (Shape::Resource, Term::BlankNode(n)) => Some(format!("B{}", n.as_str())),
        (Shape::Literal | Shape::Url, Term::Literal(l)) => Some(l.value().trim().into()),
        (Shape::Url, Term::NamedNode(n)) => Some(n.as_str().into()),
        (Shape::Class, Term::NamedNode(n)) => class(n.as_str()).map(str::to_owned),
        _ => None,
    }
}

/// Hash exactly the compressed bytes read, below gzip buffering/decompression.
struct Md5Reader<R> {
    inner: R,
    context: md5::Context,
}

impl<R: Read> Read for Md5Reader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buffer)?;
        self.context.consume(&buffer[..count]);
        Ok(count)
    }
}

pub(crate) fn load(
    path: &Path,
    expected_md5: &str,
    conn: &mut Connection,
    report: &mut ImportReport,
    progress: &mut crate::progress::Progress,
) -> Result<()> {
    // Setup targets the import workstation, not the low-memory serving host.
    // OFF is limited to disposable staging, never the serving database.
    conn.execute_batch(
        "PRAGMA journal_mode = OFF; PRAGMA synchronous = OFF;
        PRAGMA temp_store = FILE; PRAGMA cache_size = -16777216;
        CREATE TABLE facts(subject TEXT NOT NULL, predicate INTEGER NOT NULL,
        value TEXT NOT NULL, PRIMARY KEY(subject, predicate, value)) STRICT, WITHOUT ROWID;",
    )?;
    let mut input = Md5Reader {
        inner: File::open(path)?,
        context: md5::Context::new(),
    };
    let reader = BufReader::with_capacity(
        1024 * 1024,
        MultiGzDecoder::new(BufReader::with_capacity(1024 * 1024, &mut input)),
    );
    let parser = RdfParser::from_format(RdfFormat::NTriples).for_reader(reader);
    conn.execute_batch("BEGIN")?;
    {
        let mut insert = conn.prepare("INSERT OR IGNORE INTO facts VALUES (?1, ?2, ?3)")?;
        for quad in parser {
            let quad =
                quad.context("reading compressed N-Triples (syntax, I/O, or gzip integrity)")?;
            report.triples_read += 1;
            if let Some((predicate, shape)) = field(quad.predicate.as_str()) {
                if let Some(value) = value(&quad.object, shape) {
                    if !value.is_empty() {
                        report.facts_staged += insert.execute(params![
                            subject(&quad.subject),
                            predicate as i64,
                            value
                        ])? as u64;
                    }
                } else if !matches!(shape, Shape::Class) {
                    report.note("invalid_fact_shape", quad.subject.to_string());
                }
            }
            if report.triples_read.is_multiple_of(100_000) {
                conn.execute_batch("COMMIT; BEGIN")?;
            }
            if report.triples_read.is_multiple_of(1000) {
                progress.count(
                    report.triples_read,
                    "triples",
                    format_args!("{} distinct facts staged", report.facts_staged),
                    report.triples_read.is_multiple_of(1_000_000),
                );
            }
        }
    }
    conn.execute_batch("COMMIT")?;
    progress.count(
        report.triples_read,
        "triples",
        format_args!(
            "{} distinct facts staged; input complete",
            report.facts_staged
        ),
        true,
    );
    progress.message("Verifying compressed input MD5");
    let actual_md5 = format!("{:x}", input.context.finalize());
    ensure!(
        actual_md5.eq_ignore_ascii_case(expected_md5),
        "compressed input MD5 mismatch: expected {expected_md5}, computed {actual_md5}"
    );
    progress.message(format_args!("Compressed input MD5 verified: {actual_md5}"));
    progress.phase("Building publication candidate list from staged facts");
    // One sequential scan; no global in-memory collection of publications.
    conn.execute_batch(&format!(
        "CREATE TABLE candidates(subject TEXT PRIMARY KEY) STRICT, WITHOUT ROWID;
         INSERT INTO candidates SELECT DISTINCT subject FROM facts
         WHERE predicate = {} OR (predicate = {} AND value = 'withdrawn');",
        Field::Kind as i64,
        Field::Type as i64,
    ))?;
    progress.message("Publication candidate list complete");
    Ok(())
}

#[derive(Default)]
pub(crate) struct Record(BTreeMap<i64, BTreeSet<String>>);

impl Record {
    pub(crate) fn values(&self, field: Field) -> impl Iterator<Item = &String> {
        self.0.get(&(field as i64)).into_iter().flatten()
    }
    pub(crate) fn first(&self, field: Field) -> Option<String> {
        self.values(field).next().cloned()
    }
    pub(crate) fn has_type(&self, class: &str) -> bool {
        self.0
            .get(&(Field::Type as i64))
            .is_some_and(|values| values.contains(class))
    }
}

pub(crate) fn record(conn: &Connection, subject: &str) -> Result<Record> {
    let mut statement =
        conn.prepare_cached("SELECT predicate, value FROM facts WHERE subject = ?1")?;
    let mut rows = statement.query([subject])?;
    let mut record = Record::default();
    while let Some(row) = rows.next()? {
        record.0.entry(row.get(0)?).or_default().insert(row.get(1)?);
    }
    Ok(record)
}
