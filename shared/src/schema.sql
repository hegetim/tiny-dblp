-- SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later

CREATE TABLE database_metadata (
    id               INTEGER PRIMARY KEY CHECK (id = 1),
    source_snapshot  TEXT NOT NULL,
    source_filename  TEXT NOT NULL,
    source_md5       TEXT NOT NULL CHECK (
        length(source_md5) = 32 AND source_md5 NOT GLOB '*[^0-9a-fA-F]*'
    ),                              -- verified by setup against compressed input
    built_at         TEXT NOT NULL,  -- UTC RFC 3339
    importer_version TEXT NOT NULL,
    publication_count INTEGER CHECK (publication_count >= 0),
    author_count     INTEGER CHECK (author_count >= 0),
    complete         INTEGER NOT NULL DEFAULT 0 CHECK (complete IN (0, 1)),
    CHECK (complete = 0 OR (publication_count IS NOT NULL AND author_count IS NOT NULL))
) STRICT;

CREATE TABLE people (
    id             INTEGER PRIMARY KEY,
    pid            TEXT NOT NULL UNIQUE CHECK (length(trim(pid)) > 0),
    preferred_name TEXT NOT NULL CHECK (length(trim(preferred_name)) > 0),
    kind           TEXT NOT NULL CHECK (
        kind IN ('person', 'group', 'ambiguous', 'unknown')
    )
) STRICT;

CREATE TABLE person_names (
    id        INTEGER PRIMARY KEY,
    person_id INTEGER NOT NULL REFERENCES people(id),
    name      TEXT NOT NULL CHECK (length(trim(name)) > 0),
    UNIQUE (person_id, name)
) STRICT;

CREATE TABLE person_affiliations (
    person_id INTEGER NOT NULL REFERENCES people(id),
    name      TEXT NOT NULL CHECK (length(trim(name)) > 0),
    status    TEXT NOT NULL CHECK (status IN ('primary', 'former')),
    PRIMARY KEY (person_id, name)
) STRICT, WITHOUT ROWID;

CREATE TABLE publications (
    id                 INTEGER PRIMARY KEY,
    dblp_key           TEXT NOT NULL UNIQUE CHECK (length(trim(dblp_key)) > 0),
    kind               TEXT NOT NULL CHECK (
        kind IN ('article', 'inproceedings', 'incollection', 'phdthesis')
    ),
    title              TEXT NOT NULL CHECK (length(trim(title)) > 0),
    year               INTEGER NOT NULL CHECK (year > 0),
    informal           INTEGER NOT NULL CHECK (informal IN (0, 1)),
    journal            TEXT,
    booktitle          TEXT,
    school             TEXT,
    volume             TEXT,
    issue              TEXT,
    pagination         TEXT,
    publication_number TEXT,
    link_url           TEXT CHECK (link_url IS NULL OR length(trim(link_url)) > 0)
) STRICT;

CREATE TABLE publication_authors (
    publication_id INTEGER NOT NULL REFERENCES publications(id),
    position       INTEGER NOT NULL CHECK (position >= 1),
    person_id      INTEGER REFERENCES people(id),
    unresolved_name TEXT,
    PRIMARY KEY (publication_id, position),
    CHECK (
        (person_id IS NOT NULL AND unresolved_name IS NULL)
        OR
        (person_id IS NULL AND unresolved_name IS NOT NULL
            AND length(trim(unresolved_name)) > 0)
    )
) STRICT, WITHOUT ROWID;

CREATE INDEX publication_authors_by_person
    ON publication_authors (person_id, publication_id)
    WHERE person_id IS NOT NULL;

CREATE VIRTUAL TABLE person_name_fts USING fts5 (
    name,
    content = 'person_names',
    content_rowid = 'id',
    tokenize = 'unicode61 remove_diacritics 2'
);
