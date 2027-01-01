-- v9: 为长期记忆建立 FTS5 全文索引并回填既有记录。
-- 使用普通 FTS5 表并复用 memory_items.rowid，避免外部内容表要求同名列。
CREATE VIRTUAL TABLE IF NOT EXISTS memory_fts USING fts5(
    content,
    tokenize = 'unicode61 remove_diacritics 2'
);
CREATE TRIGGER IF NOT EXISTS memory_items_fts_insert AFTER INSERT ON memory_items BEGIN
    INSERT INTO memory_fts (rowid, content)
    VALUES (new.rowid, COALESCE(json_extract(new.record, '$.content'), ''));
END;
CREATE TRIGGER IF NOT EXISTS memory_items_fts_delete AFTER DELETE ON memory_items BEGIN
    DELETE FROM memory_fts WHERE rowid = old.rowid;
END;
CREATE TRIGGER IF NOT EXISTS memory_items_fts_update AFTER UPDATE ON memory_items BEGIN
    DELETE FROM memory_fts WHERE rowid = old.rowid;
    INSERT INTO memory_fts (rowid, content)
    VALUES (new.rowid, COALESCE(json_extract(new.record, '$.content'), ''));
END;
DELETE FROM memory_fts;
INSERT INTO memory_fts (rowid, content)
    SELECT rowid, COALESCE(json_extract(record, '$.content'), '') FROM memory_items;
