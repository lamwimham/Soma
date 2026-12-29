CREATE TABLE user_questions (
    seq INTEGER PRIMARY KEY,
    agent_did TEXT NOT NULL,
    question_id TEXT NOT NULL,
    project_id TEXT,
    conversation_id TEXT NOT NULL,
    turn_id TEXT,
    source TEXT NOT NULL CHECK (source IN ('lead', 'worker', 'system')),
    kind TEXT NOT NULL CHECK (kind IN ('clarification', 'choice')),
    prompt TEXT NOT NULL CHECK (length(trim(prompt)) > 0),
    options TEXT NOT NULL CHECK (json_type(options) = 'array'),
    allow_free_text INTEGER NOT NULL CHECK (allow_free_text IN (0, 1)),
    blocking INTEGER NOT NULL CHECK (blocking IN (0, 1)),
    status TEXT NOT NULL CHECK (status IN ('pending', 'answered', 'declined', 'expired', 'cancelled')),
    answer TEXT CHECK (answer IS NULL OR json_type(answer) = 'object'),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    answered_at TEXT,
    expires_at TEXT,
    consumed_at TEXT,
    UNIQUE (agent_did, question_id),
    FOREIGN KEY (agent_did, conversation_id)
        REFERENCES conversations (agent_did, conversation_id)
) STRICT;

CREATE INDEX questions_by_session
    ON user_questions (agent_did, conversation_id, created_at);
CREATE INDEX questions_by_status
    ON user_questions (agent_did, status, created_at);
