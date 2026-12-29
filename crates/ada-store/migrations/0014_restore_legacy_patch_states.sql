CREATE TABLE patches_new (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    step_id TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'proposed' CHECK (state IN (
        'proposed', 'approved', 'rejected', 'applied', 'conflict'
    )),
    files TEXT NOT NULL,
    diff TEXT NOT NULL,
    conflicts TEXT NOT NULL DEFAULT '[]',
    created_at INTEGER NOT NULL CHECK (created_at >= 0)
);

INSERT INTO patches_new (id, task_id, step_id, state, files, diff, conflicts, created_at)
SELECT id, task_id, step_id, CASE state WHEN 'copiedIn' THEN 'proposed' ELSE state END,
       files, diff, conflicts, created_at
FROM patches ORDER BY rowid;

DROP TABLE patches;
ALTER TABLE patches_new RENAME TO patches;
CREATE INDEX patches_task ON patches(task_id, created_at);
