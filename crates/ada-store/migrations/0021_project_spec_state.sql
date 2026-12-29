-- Last Spec/ADR generation failure per project, so Detalles can explain a missing spec
-- after a restart. `generating` stays in memory only: a process that died mid-generation
-- is not resumed.
CREATE TABLE project_spec_state (
    project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    error TEXT NOT NULL,
    updated_at INTEGER NOT NULL CHECK (updated_at >= 0)
);
