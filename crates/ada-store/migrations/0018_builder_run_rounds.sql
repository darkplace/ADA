-- Builder runs: per-round check summaries (JSON array) persisted with the run so run_json,
-- snapshot and history show rounds while running and after a restart. Existing rows get [].

ALTER TABLE craft_runs ADD COLUMN rounds TEXT NOT NULL DEFAULT '[]';
