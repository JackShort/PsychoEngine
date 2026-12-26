-- One DB per project. All authored records are immutable blobs keyed by BLAKE3.
-- pieces.rs adds a table for large trees and sets format 4 when it first needs it.
PRAGMA journal_mode=WAL;
PRAGMA synchronous=FULL;
PRAGMA foreign_keys=ON;
CREATE TABLE IF NOT EXISTS trees(
    digest TEXT PRIMARY KEY, bytes BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS revisions(
    sequence INTEGER PRIMARY KEY, id TEXT UNIQUE NOT NULL, tree TEXT NOT NULL REFERENCES trees(digest),
    parent TEXT REFERENCES revisions(id), merged TEXT REFERENCES revisions(id),
    actor TEXT NOT NULL, message TEXT NOT NULL, created INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS branches(
    name TEXT PRIMARY KEY, head TEXT NOT NULL REFERENCES revisions(id), owner TEXT
);
CREATE TABLE IF NOT EXISTS sessions(
    id TEXT PRIMARY KEY, actor TEXT NOT NULL, branch TEXT NOT NULL REFERENCES branches(name),
    grants TEXT NOT NULL, opened INTEGER NOT NULL, closed INTEGER
);
CREATE TABLE IF NOT EXISTS receipts(
    actor TEXT NOT NULL, operation TEXT NOT NULL, request_key TEXT NOT NULL, input TEXT NOT NULL,
    result TEXT NOT NULL, created INTEGER NOT NULL, PRIMARY KEY(actor,operation,request_key)
);
CREATE TABLE IF NOT EXISTS events(
    sequence INTEGER PRIMARY KEY, kind TEXT NOT NULL, who TEXT NOT NULL,
    data TEXT NOT NULL, created INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS checkout(
    id INTEGER PRIMARY KEY CHECK (id=1), revision TEXT NOT NULL REFERENCES revisions(id), files TEXT NOT NULL,
    pending_revision TEXT REFERENCES revisions(id), pending_files TEXT
);
CREATE TABLE IF NOT EXISTS runs(
    id TEXT PRIMARY KEY, session TEXT NOT NULL REFERENCES sessions(id), revision TEXT NOT NULL REFERENCES revisions(id),
    data BLOB NOT NULL, stopped INTEGER
);
CREATE TABLE IF NOT EXISTS artifacts(
    id TEXT PRIMARY KEY, digest TEXT NOT NULL, kind TEXT NOT NULL, size INTEGER NOT NULL, created INTEGER NOT NULL,
    revision TEXT REFERENCES revisions(id), pinned INTEGER NOT NULL DEFAULT 0, metadata TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS builds(
    id TEXT NOT NULL, revision TEXT NOT NULL REFERENCES revisions(id), path TEXT NOT NULL, created INTEGER NOT NULL,
    PRIMARY KEY(id,revision)
);
CREATE TABLE IF NOT EXISTS jobs(
    id TEXT PRIMARY KEY, session TEXT NOT NULL REFERENCES sessions(id), revision TEXT NOT NULL REFERENCES revisions(id),
    operation TEXT NOT NULL, args TEXT NOT NULL, state TEXT NOT NULL,
    created INTEGER NOT NULL, updated INTEGER NOT NULL, lease TEXT, result TEXT
);
CREATE TABLE IF NOT EXISTS programs(
    actor TEXT NOT NULL, task TEXT NOT NULL, input TEXT NOT NULL, context TEXT NOT NULL, result TEXT,
    PRIMARY KEY(actor,task)
);
CREATE TABLE IF NOT EXISTS stages(
    id TEXT PRIMARY KEY, session TEXT NOT NULL REFERENCES sessions(id), tree TEXT NOT NULL REFERENCES trees(digest),
    base TEXT NOT NULL REFERENCES revisions(id), merged TEXT REFERENCES revisions(id), created INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS program_calls(
    actor TEXT NOT NULL, task TEXT NOT NULL, ordinal INTEGER NOT NULL, input TEXT NOT NULL,
    result TEXT NOT NULL, PRIMARY KEY(actor,task,ordinal)
);
CREATE TABLE IF NOT EXISTS build_seals(
    id TEXT PRIMARY KEY, manifest_sha256 TEXT NOT NULL, inputs TEXT NOT NULL, result TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS development_drafts(
    id TEXT PRIMARY KEY, revision TEXT NOT NULL, base TEXT NOT NULL, seal TEXT NOT NULL, created INTEGER NOT NULL
);
PRAGMA user_version=3;
