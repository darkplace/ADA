-- Builder evidence: what a Builder tool call returned (historical table names kept) and the engine can stand behind. One row per
-- call that produced structured content. Times are unix milliseconds. Nothing existing changes.
--
-- subject, confidence, authority and coverage are NULL when the engine did not say them (never a
-- default). `limitations` is a JSON array of texts. `payload` is the serialized result, or empty
-- when it was too large and went to `artifact_path` instead.

CREATE TABLE craft_evidence (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES craft_runs(id) ON DELETE CASCADE,
    call_id TEXT NOT NULL REFERENCES craft_calls(id) ON DELETE CASCADE,
    tool TEXT NOT NULL,
    subject TEXT,
    confidence TEXT,
    authority TEXT,
    coverage TEXT,
    limitations TEXT NOT NULL DEFAULT '[]',
    payload TEXT NOT NULL DEFAULT '',
    artifact_path TEXT,
    created_at INTEGER NOT NULL CHECK (created_at >= 0)
);

CREATE INDEX craft_evidence_run_created ON craft_evidence(run_id, created_at);
CREATE INDEX craft_evidence_created ON craft_evidence(created_at);
