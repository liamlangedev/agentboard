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
-- blocks: interchangeable parts of a direction. `part` is the place a block fits in, several blocks compete for it.
CREATE TABLE IF NOT EXISTS blocks (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    direction TEXT NOT NULL,
    part TEXT NOT NULL,
    title TEXT NOT NULL,
    what TEXT NOT NULL DEFAULT '',
    gives TEXT NOT NULL DEFAULT '',
    needs TEXT NOT NULL DEFAULT '',
    effort TEXT NOT NULL DEFAULT '',
    evidence TEXT NOT NULL DEFAULT '',
    location TEXT NOT NULL DEFAULT '',
    stage TEXT NOT NULL CHECK (stage IN ('idea','researched','tried','works')),
    choice TEXT NOT NULL DEFAULT '' CHECK (choice IN ('','picked','out')),
    choice_reason TEXT NOT NULL DEFAULT '',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS blocks_project ON blocks(project_id, direction, part);
