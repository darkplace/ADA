CREATE TABLE quality_metrics (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    metric_key TEXT NOT NULL UNIQUE,
    project_id TEXT,
    run_id TEXT NOT NULL,
    task_id TEXT,
    source TEXT NOT NULL,
    recorded_at INTEGER NOT NULL,
    body TEXT NOT NULL
);
CREATE INDEX quality_metrics_project ON quality_metrics(project_id, recorded_at);
CREATE INDEX quality_metrics_run ON quality_metrics(run_id);
