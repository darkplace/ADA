ALTER TABLE projects ADD COLUMN kind TEXT NOT NULL DEFAULT '';
ALTER TABLE projects ADD COLUMN brief TEXT NOT NULL DEFAULT '';
UPDATE projects SET kind = 'reverse' WHERE kind = '' AND trim(target_path) <> '';

CREATE TABLE pipeline_runs (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    active INTEGER NOT NULL CHECK(active IN (0, 1)),
    revision INTEGER NOT NULL DEFAULT 0,
    body TEXT NOT NULL
);
CREATE INDEX pipeline_runs_project ON pipeline_runs(project_id);
CREATE UNIQUE INDEX pipeline_one_active ON pipeline_runs(project_id) WHERE active = 1;
