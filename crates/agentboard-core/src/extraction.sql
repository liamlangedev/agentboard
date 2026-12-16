-- Where an agent-extracted knowledge proposal came from. One row per node. The
-- item key (a content hash) is unique per run or advisory session, so ingesting
-- the same run output again, or repeating an orchestrator batch, never creates a
-- second proposal. Relations an agent intended are recorded here for the owner;
-- they are never knowledge_edges until the owner links the nodes.
CREATE TABLE knowledge_extractions (
    node_id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id),
    origin TEXT NOT NULL CHECK (origin IN ('report', 'advisory')),
    origin_id TEXT NOT NULL,
    item_key TEXT NOT NULL,
    item_index INTEGER NOT NULL CHECK (item_index BETWEEN 1 AND 24),
    run_id TEXT REFERENCES runs(id),
    -- Keep the original report id even if the report file is ingested again after row loss.
    report_id TEXT,
    task_id TEXT REFERENCES tasks(id),
    advisory_id TEXT REFERENCES advisory_runs(id),
    basis TEXT,
    relations TEXT NOT NULL DEFAULT '[]',
    created_at TEXT NOT NULL,
    FOREIGN KEY (project_id, node_id) REFERENCES knowledge_nodes(project_id, id),
    CHECK ((origin='report' AND origin_id IS run_id AND task_id IS NOT NULL AND report_id IS NOT NULL AND advisory_id IS NULL)
        OR (origin='advisory' AND origin_id IS advisory_id AND run_id IS NULL AND report_id IS NULL)),
    UNIQUE (project_id, origin, origin_id, item_key)
);
CREATE INDEX knowledge_extractions_run ON knowledge_extractions(project_id, run_id) WHERE run_id IS NOT NULL;
CREATE INDEX knowledge_extractions_advisory ON knowledge_extractions(project_id, advisory_id) WHERE advisory_id IS NOT NULL;
