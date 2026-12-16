CREATE TABLE archived_projects (
    project_id TEXT PRIMARY KEY REFERENCES projects(id)
);
CREATE TABLE context_profiles (
    task_id TEXT PRIMARY KEY REFERENCES tasks(id),
    role TEXT NOT NULL,
    budget INTEGER CHECK(budget BETWEEN 1024 AND 256000)
);
CREATE TABLE context_snapshots (
    id INTEGER PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    session TEXT NOT NULL,
    role TEXT NOT NULL,
    created_at TEXT NOT NULL,
    text TEXT NOT NULL
);
CREATE INDEX context_by_session ON context_snapshots(project_id, session, id);
CREATE VIRTUAL TABLE knowledge_terms USING fts5vocab(knowledge_fts, 'instance');
