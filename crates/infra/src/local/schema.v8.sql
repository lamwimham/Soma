CREATE TABLE question_batches (
    seq INTEGER PRIMARY KEY,
    agent_did TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    project_id TEXT,
    batch_id TEXT NOT NULL,
    origin_turn_id TEXT NOT NULL,
    blocking INTEGER NOT NULL CHECK (blocking IN (0, 1)),
    status TEXT NOT NULL CHECK (status IN ('open', 'submitted', 'expired', 'cancelled')),
    revision INTEGER NOT NULL CHECK (revision BETWEEN 0 AND 4294967295),
    questions TEXT NOT NULL CHECK (json_type(questions) = 'array'),
    answers TEXT NOT NULL CHECK (json_type(answers) = 'object'),
    created_at TEXT NOT NULL,
    expires_at TEXT,
    UNIQUE (agent_did, batch_id),
    FOREIGN KEY (agent_did, conversation_id, origin_turn_id)
        REFERENCES tasks (agent_did, conversation_id, task_id)
) STRICT;

CREATE INDEX question_batches_by_project
    ON question_batches (agent_did, project_id) WHERE status = 'open';
CREATE INDEX question_batches_by_session
    ON question_batches (agent_did, conversation_id, seq DESC);
