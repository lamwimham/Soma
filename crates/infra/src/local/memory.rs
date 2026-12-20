use agent_core::identity::AgentDid;
use agent_core::memory::{
    MemoryId, MemoryItem, MemoryMatch, MemoryQuery, MemoryStore, MemoryStoreError,
};
use async_trait::async_trait;
use rusqlite::{params, OptionalExtension};
use uuid::Uuid;

use super::SqliteAgentStore;

#[async_trait]
impl MemoryStore for SqliteAgentStore {
    async fn upsert(&self, item: MemoryItem) -> Result<(), MemoryStoreError> {
        item.validate()?;
        self.run(unavailable, move |connection| {
            let record = serde_json::to_string(&item).map_err(|_| unavailable())?;
            connection
                .execute(
                    "INSERT INTO memory_items
                         (agent_did, memory_id, record, updated_seconds, updated_nanos)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (agent_did, memory_id) DO UPDATE
                         SET record = excluded.record, updated_seconds = excluded.updated_seconds,
                             updated_nanos = excluded.updated_nanos",
                    params![
                        item.agent_did.as_str(),
                        Uuid::from(item.memory_id).to_string(),
                        record,
                        item.updated_at.timestamp(),
                        item.updated_at.timestamp_subsec_nanos(),
                    ],
                )
                .map_err(|_| unavailable())?;
            Ok(())
        })
        .await
    }

    async fn get(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
    ) -> Result<MemoryItem, MemoryStoreError> {
        let agent_did = agent_did.clone();
        self.run(unavailable, move |connection| {
            let id = Uuid::from(memory_id).to_string();
            let record: String = connection
                .query_row(
                    "SELECT record FROM memory_items WHERE agent_did = ?1 AND memory_id = ?2",
                    params![agent_did.as_str(), id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|_| unavailable())?
                .ok_or(MemoryStoreError::NotFound)?;
            decode(&agent_did, &id, &record)
        })
        .await
    }

    async fn search(
        &self,
        agent_did: &AgentDid,
        query: &MemoryQuery,
    ) -> Result<Vec<MemoryMatch>, MemoryStoreError> {
        query.validate()?;
        let agent_did = agent_did.clone();
        let text = query.text.trim().to_owned();
        let limit = query.limit;
        self.run(unavailable, move |connection| {
            // 先按 Agent 隔离。文本为字面子串，匹配项用时间和 ID 稳定排序。
            let mut stmt = connection
                .prepare_cached(
                    "SELECT memory_id, record FROM memory_items
                     WHERE agent_did = ?1
                       AND instr(lower(json_extract(record, '$.content')), lower(?2)) > 0
                     ORDER BY updated_seconds DESC, updated_nanos DESC, memory_id
                     LIMIT ?3",
                )
                .map_err(|_| unavailable())?;
            let mut rows = stmt
                .query(params![agent_did.as_str(), text, limit])
                .map_err(|_| unavailable())?;
            let mut matches = Vec::new();
            while let Some(row) = rows.next().map_err(|_| unavailable())? {
                let id: String = row.get(0).map_err(|_| unavailable())?;
                let record: String = row.get(1).map_err(|_| unavailable())?;
                matches.push(MemoryMatch {
                    item: decode(&agent_did, &id, &record)?,
                    relevance: 1.0,
                });
            }
            Ok(matches)
        })
        .await
    }

    async fn delete(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
    ) -> Result<(), MemoryStoreError> {
        let agent_did = agent_did.clone();
        self.run(unavailable, move |connection| {
            let count = connection
                .execute(
                    "DELETE FROM memory_items WHERE agent_did = ?1 AND memory_id = ?2",
                    params![agent_did.as_str(), Uuid::from(memory_id).to_string()],
                )
                .map_err(|_| unavailable())?;
            if count == 0 {
                return Err(MemoryStoreError::NotFound);
            }
            Ok(())
        })
        .await
    }
}

fn decode(agent_did: &AgentDid, id: &str, record: &str) -> Result<MemoryItem, MemoryStoreError> {
    let item: MemoryItem = serde_json::from_str(record).map_err(|_| unavailable())?;
    if &item.agent_did != agent_did || Uuid::parse_str(id).ok() != Some(item.memory_id.into()) {
        return Err(unavailable());
    }
    item.validate().map_err(|_| unavailable())?;
    Ok(item)
}

fn unavailable() -> MemoryStoreError {
    MemoryStoreError::Storage("local SQLite store".into())
}
