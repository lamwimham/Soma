ALTER TABLE conversation_messages ADD COLUMN blocks TEXT CHECK (blocks IS NULL OR json_type(blocks) = 'array');
ALTER TABLE tool_calls ADD COLUMN duration_ms INTEGER CHECK (duration_ms IS NULL OR duration_ms >= 0);
