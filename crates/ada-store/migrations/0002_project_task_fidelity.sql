-- Project and task columns the legacy ADA database already stores.
-- 0001 is unchanged. Chains, analysis, goal and grants are JSON text.
-- Empty analysis_json / goal_json means there is no value.
-- Empty task provider_id and orchestrator_effort mean unset.

ALTER TABLE projects ADD COLUMN orchestrator_effort TEXT NOT NULL DEFAULT 'default';
ALTER TABLE projects ADD COLUMN orchestrator_chain TEXT NOT NULL DEFAULT '[]';
ALTER TABLE projects ADD COLUMN orchestrator_rotate INTEGER NOT NULL DEFAULT 0;
ALTER TABLE projects ADD COLUMN specialist_effort TEXT NOT NULL DEFAULT 'default';
ALTER TABLE projects ADD COLUMN specialist_model TEXT NOT NULL DEFAULT '';
ALTER TABLE projects ADD COLUMN specialist_runtime TEXT NOT NULL DEFAULT 'claude';
ALTER TABLE projects ADD COLUMN specialist_chain TEXT NOT NULL DEFAULT '[]';
ALTER TABLE projects ADD COLUMN specialist_rotate INTEGER NOT NULL DEFAULT 1;
ALTER TABLE projects ADD COLUMN local_model TEXT NOT NULL DEFAULT '';
ALTER TABLE projects ADD COLUMN starter_request TEXT NOT NULL DEFAULT '';
ALTER TABLE projects ADD COLUMN analysis_json TEXT NOT NULL DEFAULT '';

ALTER TABLE tasks ADD COLUMN tokens_in INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tasks ADD COLUMN tokens_out INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tasks ADD COLUMN cost_usd REAL NOT NULL DEFAULT 0;
ALTER TABLE tasks ADD COLUMN specialist_cost_usd REAL NOT NULL DEFAULT 0;
ALTER TABLE tasks ADD COLUMN owner TEXT;
ALTER TABLE tasks ADD COLUMN orchestrator_effort TEXT NOT NULL DEFAULT '';
ALTER TABLE tasks ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tasks ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tasks ADD COLUMN permission_mode TEXT NOT NULL DEFAULT 'auto';
ALTER TABLE tasks ADD COLUMN goal_json TEXT NOT NULL DEFAULT '';
ALTER TABLE tasks ADD COLUMN in_work INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tasks ADD COLUMN permission_grants TEXT NOT NULL DEFAULT '[]';
ALTER TABLE tasks ADD COLUMN target_kind TEXT NOT NULL DEFAULT '';
ALTER TABLE tasks ADD COLUMN target_path TEXT NOT NULL DEFAULT '';
