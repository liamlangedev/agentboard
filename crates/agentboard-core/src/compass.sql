CREATE TABLE IF NOT EXISTS compass_entries (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    section TEXT NOT NULL CHECK (section IN ('fixed','rejected','next','open','idea')),
    text TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    quote TEXT NOT NULL DEFAULT '',
    reference TEXT NOT NULL DEFAULT '',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    confirmed_at TEXT,
    retired_at TEXT
);
CREATE INDEX IF NOT EXISTS compass_project ON compass_entries(project_id, retired_at, section);
CREATE TABLE IF NOT EXISTS project_modes (
    project_id TEXT PRIMARY KEY REFERENCES projects(id),
    mode TEXT NOT NULL CHECK (mode IN ('explore','build')),
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dropped_tasks (
    task_id TEXT PRIMARY KEY REFERENCES tasks(id),
    reason TEXT NOT NULL,
    quote TEXT NOT NULL DEFAULT '',
    dropped_by TEXT NOT NULL,
    dropped_at TEXT NOT NULL
);
