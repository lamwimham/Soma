CREATE TABLE compaction_checkpoints (
    seq INTEGER PRIMARY KEY,
    agent_did TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    checkpoint_id TEXT NOT NULL,
    previous_checkpoint_id TEXT,
    execution_id TEXT,
    shadowed_from_message_id INTEGER NOT NULL,
    shadowed_to_message_id INTEGER NOT NULL,
    summary TEXT NOT NULL CHECK (length(summary) > 0),
    summary_bytes INTEGER NOT NULL CHECK (summary_bytes > 0),
    model TEXT NOT NULL CHECK (length(model) > 0),
    prompt_version INTEGER NOT NULL CHECK (prompt_version >= 1),
    input_tokens INTEGER,
    output_tokens INTEGER,
    created_at TEXT NOT NULL,
    CHECK (shadowed_from_message_id <= shadowed_to_message_id),
    UNIQUE (agent_did, conversation_id, checkpoint_id),
    FOREIGN KEY (agent_did, conversation_id) REFERENCES conversations
) STRICT;

CREATE INDEX compaction_latest
    ON compaction_checkpoints (agent_did, conversation_id, seq DESC);
