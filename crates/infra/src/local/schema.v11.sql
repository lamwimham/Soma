-- v11: 为已提交会话消息与压缩 checkpoint 建立 FTS5 索引并回填既有历史。
CREATE VIRTUAL TABLE IF NOT EXISTS session_fts USING fts5(
    content,
    tokenize = 'unicode61 remove_diacritics 2'
);
CREATE TRIGGER IF NOT EXISTS conversation_messages_session_fts_insert AFTER INSERT ON conversation_messages BEGIN
    INSERT INTO session_fts (rowid, content)
    SELECT new.message_id, new.text
    WHERE new.text IS NOT NULL AND length(trim(new.text)) > 0;
END;
CREATE TRIGGER IF NOT EXISTS conversation_messages_session_fts_delete AFTER DELETE ON conversation_messages BEGIN
    DELETE FROM session_fts WHERE rowid = old.message_id;
END;
CREATE TRIGGER IF NOT EXISTS compaction_checkpoints_session_fts_insert AFTER INSERT ON compaction_checkpoints BEGIN
    INSERT INTO session_fts (rowid, content)
    VALUES (-new.seq, new.summary);
END;
CREATE TRIGGER IF NOT EXISTS compaction_checkpoints_session_fts_delete AFTER DELETE ON compaction_checkpoints BEGIN
    DELETE FROM session_fts WHERE rowid = -old.seq;
END;
DELETE FROM session_fts;
INSERT INTO session_fts (rowid, content)
    SELECT message_id, text FROM conversation_messages
    WHERE text IS NOT NULL AND length(trim(text)) > 0;
INSERT INTO session_fts (rowid, content)
    SELECT -seq, summary FROM compaction_checkpoints;
