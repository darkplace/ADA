-- Builder runs: one row per build the Builder engine was asked to make (historical table names kept), and one per tool call made
-- on its behalf. Times are unix milliseconds. Nothing existing changes.

CREATE TABLE craft_runs (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    mode TEXT NOT NULL CHECK (mode IN ('clean-room', 'deep')),
    status TEXT NOT NULL CHECK (status IN ('running', 'done', 'failed', 'cancelled', 'interrupted')),
    started_at INTEGER NOT NULL CHECK (started_at >= 0),
    ended_at INTEGER CHECK (ended_at IS NULL OR ended_at >= 0),
    error TEXT
);

CREATE INDEX craft_runs_project_started ON craft_runs(project_id, started_at);
CREATE INDEX craft_runs_started ON craft_runs(started_at);

CREATE TABLE craft_calls (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES craft_runs(id) ON DELETE CASCADE,
    tool TEXT NOT NULL,
    args TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('running', 'done', 'failed', 'stopped')),
    started_at INTEGER NOT NULL CHECK (started_at >= 0),
    ended_at INTEGER CHECK (ended_at IS NULL OR ended_at >= 0),
    result TEXT,
    error TEXT
);

CREATE INDEX craft_calls_run_started ON craft_calls(run_id, started_at);
