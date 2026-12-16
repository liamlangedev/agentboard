-- seq is the rowid of the current revision, not the public node ID. It orders
-- writes even when a batch or multiple edits share the same millisecond.
CREATE TABLE knowledge_nodes (
    seq INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    project_id TEXT NOT NULL REFERENCES projects(id),
    revision INTEGER NOT NULL CHECK (revision > 0),
    kind TEXT NOT NULL,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    status TEXT NOT NULL,
    source TEXT NOT NULL,
    task_id TEXT REFERENCES tasks(id),
    author TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    stale INTEGER NOT NULL DEFAULT 0,
    UNIQUE(project_id, id)
);
CREATE INDEX knowledge_recent ON knowledge_nodes(project_id, seq DESC);
CREATE INDEX knowledge_task ON knowledge_nodes(project_id, task_id) WHERE task_id IS NOT NULL;
CREATE INDEX knowledge_pending ON knowledge_nodes(project_id, seq DESC)
    WHERE stale = 1 OR status IN ('proposed', 'disputed');

-- Keep previous revisions out of the live search index.
CREATE TABLE knowledge_revisions (
    id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    kind TEXT NOT NULL,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    status TEXT NOT NULL,
    source TEXT NOT NULL,
    task_id TEXT,
    author TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    stale INTEGER NOT NULL,
    PRIMARY KEY (id, revision),
    FOREIGN KEY (project_id, id) REFERENCES knowledge_nodes(project_id, id)
) WITHOUT ROWID;

CREATE VIEW knowledge_history AS
    SELECT id, project_id, revision, kind, title, body, status, source, task_id, author, updated_at, stale
    FROM knowledge_nodes
    UNION ALL
    SELECT id, project_id, revision, kind, title, body, status, source, task_id, author, updated_at, stale
    FROM knowledge_revisions;

CREATE TABLE knowledge_edges (
    project_id TEXT NOT NULL,
    from_id TEXT NOT NULL,
    relation TEXT NOT NULL,
    to_id TEXT NOT NULL,
    PRIMARY KEY (project_id, from_id, relation, to_id),
    FOREIGN KEY (project_id, from_id) REFERENCES knowledge_nodes(project_id, id),
    FOREIGN KEY (project_id, to_id) REFERENCES knowledge_nodes(project_id, id),
    CHECK (from_id <> to_id)
) WITHOUT ROWID;
CREATE INDEX knowledge_incoming ON knowledge_edges(project_id, to_id, from_id, relation);
CREATE INDEX knowledge_contradictions ON knowledge_edges(project_id, from_id, to_id)
    WHERE relation = 'contradicts';

CREATE VIRTUAL TABLE knowledge_fts USING fts5(
    title, body, source, content='knowledge_nodes', content_rowid='seq',
    tokenize='unicode61 remove_diacritics 2'
);
CREATE TRIGGER knowledge_insert AFTER INSERT ON knowledge_nodes BEGIN
    INSERT INTO knowledge_fts(rowid, title, body, source) VALUES (NEW.seq, NEW.title, NEW.body, NEW.source);
END;
CREATE TRIGGER knowledge_revise AFTER UPDATE OF revision ON knowledge_nodes BEGIN
    INSERT INTO knowledge_revisions(id, project_id, revision, kind, title, body, status, source, task_id, author, updated_at, stale)
    VALUES (OLD.id, OLD.project_id, OLD.revision, OLD.kind, OLD.title, OLD.body, OLD.status, OLD.source, OLD.task_id, OLD.author, OLD.updated_at, OLD.stale);
    INSERT INTO knowledge_fts(knowledge_fts, rowid, title, body, source) VALUES ('delete', OLD.seq, OLD.title, OLD.body, OLD.source);
    INSERT INTO knowledge_fts(rowid, title, body, source) VALUES (NEW.seq, NEW.title, NEW.body, NEW.source);
END;
CREATE TRIGGER knowledge_delete AFTER DELETE ON knowledge_nodes BEGIN
    INSERT INTO knowledge_fts(knowledge_fts, rowid, title, body, source) VALUES ('delete', OLD.seq, OLD.title, OLD.body, OLD.source);
END;

-- A save with unchanged content is an owner revalidation. Only a substantive
-- change invalidates downstream knowledge. UNION visits each node once, even
-- for cycles, and the changed node itself is always excluded.
CREATE TRIGGER knowledge_invalidate AFTER UPDATE OF revision ON knowledge_nodes
WHEN OLD.kind <> NEW.kind OR OLD.title <> NEW.title OR OLD.body <> NEW.body
    OR OLD.status <> NEW.status OR OLD.source <> NEW.source OR OLD.task_id IS NOT NEW.task_id
BEGIN
    UPDATE knowledge_nodes SET stale = 1
    WHERE project_id = NEW.project_id AND stale = 0 AND id <> NEW.id AND id IN (
        WITH RECURSIVE downstream(id) AS (
            SELECT NEW.id
            UNION
            SELECT e.to_id FROM downstream d JOIN knowledge_edges e ON e.from_id = d.id
            WHERE e.project_id = NEW.project_id AND e.relation NOT IN ('depends_on', 'derived_from', 'relates_to')
            UNION
            SELECT e.from_id FROM downstream d JOIN knowledge_edges e ON e.to_id = d.id
            WHERE e.project_id = NEW.project_id AND e.relation IN ('depends_on', 'derived_from')
        )
        SELECT id FROM downstream
    );
END;
