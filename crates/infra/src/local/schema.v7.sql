ALTER TABLE conversation_messages
    ADD COLUMN source TEXT CHECK (source IS NULL OR (role = 'user' AND source = 'user-question-reply'));
