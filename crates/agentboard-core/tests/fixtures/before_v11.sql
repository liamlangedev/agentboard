DROP TABLE IF EXISTS decision_knowledge;
-- v14+ provenance references knowledge nodes, tasks and host sessions.
DROP TABLE IF EXISTS knowledge_extractions;
DROP TABLE archived_projects;
DROP TABLE context_snapshots;
DROP TABLE context_profiles;
DROP TABLE knowledge_terms;
DROP TABLE knowledge_edges;
DROP VIEW knowledge_history;
DROP TABLE knowledge_revisions;
DROP TABLE knowledge_fts;
DROP TABLE knowledge_nodes;
ALTER TABLE runs DROP COLUMN resumed_from;
