-- Project ledger: the questions an analysis left open. Times are unix milliseconds.
-- `probes` is a JSON array of text. Additive: nothing existing changes.

CREATE TABLE unknowns (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    question TEXT NOT NULL,
    severity TEXT NOT NULL CHECK (severity IN ('low', 'medium', 'high')),
    probes TEXT NOT NULL,
    settle TEXT NOT NULL,
    raised_by TEXT NOT NULL,
    closed_by TEXT,
    resolution TEXT NOT NULL,
    created_at INTEGER NOT NULL CHECK (created_at >= 0),
    updated_at INTEGER NOT NULL CHECK (updated_at >= created_at)
);

CREATE INDEX unknowns_project ON unknowns(project_id, created_at);
