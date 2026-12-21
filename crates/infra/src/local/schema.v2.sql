CREATE TABLE tool_attempts (
    agent_did TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    execution_id TEXT NOT NULL,
    call_id TEXT NOT NULL CHECK (length(call_id) > 0),
    tool_name TEXT NOT NULL CHECK (length(tool_name) > 0),
    started_at TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'confirmed')),
    outcome TEXT CHECK (outcome IS NULL OR json_type(outcome) = 'object'),
    PRIMARY KEY (agent_did, conversation_id, execution_id, call_id),
    CHECK ((state = 'pending') = (outcome IS NULL)),
    FOREIGN KEY (agent_did, conversation_id, execution_id)
        REFERENCES executions (agent_did, conversation_id, execution_id)
) STRICT;
