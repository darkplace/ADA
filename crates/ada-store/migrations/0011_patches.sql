-- Proposed patches and their state (legacy `src/main/db.ts:64-74`).
-- The new contents are not here: applying a patch replays the whole files kept under
-- `<data dir>/patches/<id>/files/`, and `diff` is only what the card shows.

CREATE TABLE patches (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    step_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN (
        'proposed', 'approved', 'rejected', 'applied', 'conflict'
    )),
    files TEXT NOT NULL,
    diff TEXT NOT NULL,
    conflicts TEXT NOT NULL DEFAULT '[]',
    created_at INTEGER NOT NULL CHECK (created_at >= 0)
);

CREATE INDEX patches_task ON patches(task_id, created_at);
