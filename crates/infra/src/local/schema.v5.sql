CREATE TABLE projects (
    agent_did TEXT NOT NULL,
    project_id TEXT NOT NULL,
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    aliases TEXT NOT NULL DEFAULT '[]' CHECK (json_type(aliases) = 'array'),
    summary TEXT NOT NULL DEFAULT '',
    workspace_root TEXT,
    status TEXT NOT NULL CHECK (status IN ('draft', 'active', 'archived')),
    is_default INTEGER NOT NULL DEFAULT 0 CHECK (is_default IN (0, 1)),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (agent_did, project_id)
) STRICT;

CREATE UNIQUE INDEX projects_default
    ON projects (agent_did) WHERE is_default = 1;
CREATE INDEX projects_recent
    ON projects (agent_did, updated_at DESC, project_id);

ALTER TABLE conversations ADD COLUMN project_id TEXT;
ALTER TABLE conversations ADD COLUMN role TEXT NOT NULL DEFAULT 'lead' CHECK (role IN ('lead', 'worker'));
CREATE INDEX conversations_by_project
    ON conversations (agent_did, project_id, started_at);

-- 旧库中已有的会话迁入每个 Agent 的默认项目；原有会话、消息和执行身份保持不变。
INSERT INTO projects
    (agent_did, project_id, name, aliases, summary, workspace_root, status, is_default,
     created_at, updated_at)
SELECT agent_did,
       lower(
           hex(randomblob(4)) || '-' || hex(randomblob(2)) || '-' || hex(randomblob(2)) || '-' ||
           hex(randomblob(2)) || '-' || hex(randomblob(6))
       ),
       'Default Project', '[]', '', NULL, 'active', 1,
       COALESCE(MIN(started_at), strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
       COALESCE(MAX(started_at), strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
FROM conversations
GROUP BY agent_did;

UPDATE conversations
SET project_id = (
    SELECT projects.project_id
    FROM projects
    WHERE projects.agent_did = conversations.agent_did AND projects.is_default = 1
)
WHERE project_id IS NULL;
