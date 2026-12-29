-- S0 schema for ada.db.
-- This is not the legacy rea-harness.db schema. It does not read or write PRAGMA user_version.

CREATE TABLE projects (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    goal TEXT NOT NULL CHECK (goal IN (
        'understand', 'compare', 'extract', 'reimplement', 'create', 'recomp',
        'port', 'integrate', 'debug', 'unlock', 'malware', 'security'
    )),
    target_path TEXT NOT NULL,
    target_kind TEXT NOT NULL CHECK (target_kind IN (
        'none', 'android', 'elf', 'pe', 'macho', 'dotnet', 'electron', 'javascript',
        'archive', 'firmware', 'console', 'folder', 'file', 'url'
    )),
    source_root TEXT NOT NULL,
    folder TEXT NOT NULL,
    owns_folder INTEGER NOT NULL CHECK (owns_folder IN (0, 1)),
    provider_id TEXT NOT NULL,
    model TEXT NOT NULL,
    private_use_ack INTEGER NOT NULL CHECK (private_use_ack IN (0, 1)),
    created_at INTEGER NOT NULL CHECK (created_at >= 0),
    updated_at INTEGER NOT NULL CHECK (updated_at >= created_at)
);

CREATE INDEX projects_created ON projects(created_at);

CREATE TABLE tasks (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    request TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN (
        'pending', 'running', 'waiting', 'awaiting-user', 'stopped',
        'done', 'failed', 'cancelled', 'interrupted', 'refused'
    )),
    source_root TEXT NOT NULL,
    model TEXT NOT NULL,
    provider_id TEXT NOT NULL,
    result TEXT NOT NULL,
    error TEXT NOT NULL,
    created_at INTEGER NOT NULL CHECK (created_at >= 0),
    updated_at INTEGER NOT NULL CHECK (updated_at >= created_at)
);

CREATE INDEX tasks_project ON tasks(project_id, created_at);

CREATE TABLE messages (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK (role IN ('user', 'assistant', 'system', 'tool')),
    body TEXT NOT NULL,
    evidence_json TEXT NOT NULL,
    created_at INTEGER NOT NULL CHECK (created_at >= 0),
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0)
);

CREATE UNIQUE INDEX messages_task_ordinal ON messages(task_id, ordinal);
CREATE INDEX messages_task ON messages(task_id, ordinal);

CREATE TABLE events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    at INTEGER NOT NULL CHECK (at >= 0),
    kind TEXT NOT NULL,
    summary TEXT NOT NULL,
    payload TEXT NOT NULL
);

CREATE INDEX events_task ON events(task_id, id);
