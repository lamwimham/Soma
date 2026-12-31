-- v12: 新增本地可选 embedding 向量存储。

-- v12: 本地可选 embedding 向量存储（按引用删除时级联清理）。
CREATE TABLE IF NOT EXISTS memory_embeddings (
    agent_did TEXT NOT NULL,
    memory_id TEXT NOT NULL,
    model TEXT NOT NULL CHECK (length(model) > 0),
    vector BLOB NOT NULL,
    updated_seconds INTEGER NOT NULL,
    updated_nanos INTEGER NOT NULL CHECK (updated_nanos BETWEEN 0 AND 1999999999),
    PRIMARY KEY (agent_did, memory_id, model),
    FOREIGN KEY (agent_did, memory_id) REFERENCES memory_items (agent_did, memory_id) ON DELETE CASCADE
) STRICT;
