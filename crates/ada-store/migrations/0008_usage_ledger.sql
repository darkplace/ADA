-- The spend ledger reads the rolling windows by `updated_at` and the month by `created_at`.
-- 0001 indexes (project_id, created_at), which serves neither scan; the legacy database had a
-- plain `tasks_created` index. `IF NOT EXISTS` keeps a manual re-run harmless.

CREATE INDEX IF NOT EXISTS tasks_updated ON tasks(updated_at);
CREATE INDEX IF NOT EXISTS tasks_created ON tasks(created_at);
