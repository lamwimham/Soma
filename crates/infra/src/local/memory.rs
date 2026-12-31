use std::collections::HashSet;

use agent_core::identity::AgentDid;
use agent_core::memory::{
    MemoryId, MemoryItem, MemoryItemError, MemoryMatch, MemoryQuery, MemoryQueryError,
    MemoryScopeKind, MemoryStatus, MemoryStore, MemoryStoreError, MAX_MEMORY_QUERY_LIMIT,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rusqlite::{params, OptionalExtension};
use uuid::Uuid;

use super::SqliteAgentStore;

#[async_trait]
impl MemoryStore for SqliteAgentStore {
    async fn upsert(&self, mut item: MemoryItem) -> Result<(), MemoryStoreError> {
        item.sanitize_secrets();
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
        self.read(unavailable, move |connection| {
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
        let as_of = query.as_of;
        let scope_kind = query.scope_kind.map(MemoryScopeKind::as_str);
        let scope_id = query.scope_id.clone();
        let status = query.status.unwrap_or(MemoryStatus::Active).as_str();
        let kind = query.kind.map(|kind| kind.as_str());
        let fts = fts_query(&text);
        self.read(unavailable, move |connection| {
            // 先按 Agent 隔离，再通过状态与作用域过滤。FTS5 命中与字面子串取并集，
            // 兼容中文子串、标点和百分号等非词项查询，最后按更新时间与 ID 稳定排序。
            let mut matches = Vec::new();
            let mut seen = HashSet::new();
            for id in search_candidate_ids(
                connection,
                &agent_did,
                &text,
                fts.as_deref(),
                scope_kind,
                scope_id.as_deref(),
                status,
                kind,
            )? {
                if seen.contains(&id) {
                    continue;
                }
                seen.insert(id.clone());
                let record: Option<String> = connection
                    .query_row(
                        "SELECT record FROM memory_items WHERE agent_did = ?1 AND memory_id = ?2",
                        params![agent_did.as_str(), id],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(|_| unavailable())?;
                let Some(record) = record else {
                    continue;
                };
                let item = decode(&agent_did, &id, &record)?;
                if item.status.as_str() != status
                    || kind.is_some_and(|kind| item.kind.as_str() != kind)
                {
                    continue;
                }
                if as_of.is_some_and(|now| !item.is_valid_at(now)) {
                    continue;
                }
                matches.push(MemoryMatch {
                    item,
                    relevance: 1.0,
                });
                if matches.len() >= limit {
                    break;
                }
            }
            Ok(matches)
        })
        .await
    }

    async fn load_memory_embedding(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
        model: &str,
    ) -> Result<Option<Vec<f32>>, MemoryStoreError> {
        let agent_did = agent_did.clone();
        let model = model.to_owned();
        self.read(unavailable, move |connection| {
            let blob: Option<Vec<u8>> = connection
                .query_row(
                    "SELECT vector FROM memory_embeddings
                     WHERE agent_did = ?1 AND memory_id = ?2 AND model = ?3",
                    params![agent_did.as_str(), Uuid::from(memory_id).to_string(), model],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|_| unavailable())?;
            let Some(blob) = blob else { return Ok(None) };
            if blob.len() % 4 != 0 {
                return Err(unavailable());
            }
            let (chunks, _) = blob.as_chunks::<4>();
            let vector = chunks
                .iter()
                .map(|chunk| f32::from_le_bytes(*chunk))
                .collect::<Vec<_>>();
            if vector.iter().any(|value| !value.is_finite()) {
                return Err(unavailable());
            }
            Ok(Some(vector))
        })
        .await
    }

    async fn save_memory_embedding(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
        model: &str,
        vector: &[f32],
        now: DateTime<Utc>,
    ) -> Result<(), MemoryStoreError> {
        if model.trim().is_empty()
            || vector.is_empty()
            || vector.iter().any(|value| !value.is_finite())
        {
            return Err(unavailable());
        }
        let agent_did = agent_did.clone();
        let model = model.to_owned();
        let bytes = vector
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect::<Vec<_>>();
        let memory_id = Uuid::from(memory_id).to_string();
        self.run(unavailable, move |connection| {
            let exists: bool = connection
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM memory_items WHERE agent_did = ?1 AND memory_id = ?2)",
                    params![agent_did.as_str(), memory_id],
                    |row| row.get(0),
                )
                .map_err(|_| unavailable())?;
            if !exists {
                return Err(MemoryStoreError::NotFound);
            }
            connection
                .execute(
                    "INSERT INTO memory_embeddings
                         (agent_did, memory_id, model, vector, updated_seconds, updated_nanos)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT (agent_did, memory_id, model) DO UPDATE SET
                         vector = excluded.vector,
                         updated_seconds = excluded.updated_seconds,
                         updated_nanos = excluded.updated_nanos",
                    params![
                        agent_did.as_str(),
                        memory_id,
                        model,
                        bytes,
                        now.timestamp(),
                        now.timestamp_subsec_nanos(),
                    ],
                )
                .map_err(|_| unavailable())?;
            Ok(())
        })
        .await
    }

    async fn list(
        &self,
        agent_did: &AgentDid,
        status: MemoryStatus,
        limit: usize,
    ) -> Result<Vec<MemoryItem>, MemoryStoreError> {
        if !(1..=MAX_MEMORY_QUERY_LIMIT).contains(&limit) {
            return Err(MemoryStoreError::InvalidQuery(
                MemoryQueryError::InvalidLimit,
            ));
        }
        let agent_did = agent_did.clone();
        let status = status_key(status);
        self.read(unavailable, move |connection| {
            let mut stmt = connection
                .prepare_cached(
                    "SELECT memory_id, record FROM memory_items
                     WHERE agent_did = ?1
                       AND COALESCE(json_extract(record, '$.status'), 'active') = ?2
                     ORDER BY updated_seconds DESC, updated_nanos DESC, memory_id
                     LIMIT ?3",
                )
                .map_err(|_| unavailable())?;
            let mut rows = stmt
                .query(params![agent_did.as_str(), status, limit])
                .map_err(|_| unavailable())?;
            let mut items = Vec::new();
            while let Some(row) = rows.next().map_err(|_| unavailable())? {
                let id: String = row.get(0).map_err(|_| unavailable())?;
                let record: String = row.get(1).map_err(|_| unavailable())?;
                items.push(decode(&agent_did, &id, &record)?);
            }
            Ok(items)
        })
        .await
    }

    async fn list_in_scope(
        &self,
        agent_did: &AgentDid,
        scope_kind: MemoryScopeKind,
        scope_id: Option<&str>,
        status: MemoryStatus,
        limit: usize,
    ) -> Result<Vec<MemoryItem>, MemoryStoreError> {
        validate_scope(scope_kind, scope_id, limit)?;
        let agent_did = agent_did.clone();
        let scope_kind = scope_kind.as_str();
        let scope_id = scope_id.map(str::to_owned);
        let status = status_key(status);
        self.read(unavailable, move |connection| {
            let mut stmt = connection
                .prepare_cached(
                    "SELECT memory_id, record FROM memory_items
                     WHERE agent_did = ?1
                       AND COALESCE(json_extract(record, '$.scope_kind'), 'global') = ?2
                       AND ((?3 IS NULL AND json_extract(record, '$.scope_id') IS NULL)
                            OR json_extract(record, '$.scope_id') = ?3)
                       AND COALESCE(json_extract(record, '$.status'), 'active') = ?4
                     ORDER BY updated_seconds DESC, updated_nanos DESC, memory_id
                     LIMIT ?5",
                )
                .map_err(|_| unavailable())?;
            let mut rows = stmt
                .query(params![
                    agent_did.as_str(),
                    scope_kind,
                    scope_id,
                    status,
                    limit
                ])
                .map_err(|_| unavailable())?;
            let mut items = Vec::new();
            while let Some(row) = rows.next().map_err(|_| unavailable())? {
                let id: String = row.get(0).map_err(|_| unavailable())?;
                let record: String = row.get(1).map_err(|_| unavailable())?;
                items.push(decode(&agent_did, &id, &record)?);
            }
            Ok(items)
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

    async fn delete_scope(
        &self,
        agent_did: &AgentDid,
        scope_kind: Option<MemoryScopeKind>,
        scope_id: Option<&str>,
    ) -> Result<usize, MemoryStoreError> {
        let agent_did = agent_did.clone();
        let scope_id = scope_id.map(str::to_owned);
        self.run(unavailable, move |connection| {
            let count = match (scope_kind, scope_id.as_deref()) {
                (None, None) => connection.execute(
                    "DELETE FROM memory_items WHERE agent_did = ?1",
                    params![agent_did.as_str()],
                ),
                (Some(MemoryScopeKind::Global), None) => connection.execute(
                    "DELETE FROM memory_items
                     WHERE agent_did = ?1
                       AND COALESCE(json_extract(record, '$.scope_kind'), 'global') = 'global'",
                    params![agent_did.as_str()],
                ),
                (Some(kind), Some(id)) if !id.trim().is_empty() => connection.execute(
                    "DELETE FROM memory_items
                     WHERE agent_did = ?1
                       AND COALESCE(json_extract(record, '$.scope_kind'), 'global') = ?2
                       AND json_extract(record, '$.scope_id') = ?3",
                    params![agent_did.as_str(), kind.as_str(), id.trim()],
                ),
                _ => return Err(MemoryStoreError::InvalidItem(MemoryItemError::InvalidScope)),
            }
            .map_err(|_| unavailable())?;
            Ok(count)
        })
        .await
    }
}

#[allow(clippy::too_many_arguments)]
fn search_candidate_ids(
    connection: &rusqlite::Connection,
    agent_did: &AgentDid,
    text: &str,
    fts: Option<&str>,
    scope_kind: Option<&str>,
    scope_id: Option<&str>,
    status: &str,
    kind: Option<&str>,
) -> Result<Vec<String>, MemoryStoreError> {
    let filter = "AND COALESCE(json_extract(m.record, '$.status'), 'active') = ?6
           AND (?7 IS NULL OR COALESCE(json_extract(m.record, '$.kind'), 'fact') = ?7)
           AND (?4 IS NULL OR COALESCE(json_extract(m.record, '$.scope_kind'), 'global') = ?4)
           AND (?4 IS NULL OR (?5 IS NULL AND json_extract(m.record, '$.scope_id') IS NULL) OR json_extract(m.record, '$.scope_id') = ?5)";
    let sql = if fts.is_some() {
        format!(
            "SELECT m.memory_id
             FROM memory_items m
             WHERE m.agent_did = ?1
               {filter}
               AND (
                   m.rowid IN (SELECT rowid FROM memory_fts WHERE memory_fts MATCH ?2)
                   OR instr(
                       lower(COALESCE(json_extract(m.record, '$.content'), '')),
                       lower(?3)
                   ) > 0
               )
             ORDER BY m.updated_seconds DESC, m.updated_nanos DESC, m.memory_id"
        )
    } else {
        format!(
            "SELECT m.memory_id
             FROM memory_items m
             WHERE m.agent_did = ?1
               {filter}
               AND instr(
                   lower(COALESCE(json_extract(m.record, '$.content'), '')),
                   lower(?3)
               ) > 0
             ORDER BY m.updated_seconds DESC, m.updated_nanos DESC, m.memory_id"
        )
    };
    let mut stmt = connection.prepare_cached(&sql).map_err(|_| unavailable())?;
    let mut ids = Vec::new();
    if let Some(fts) = fts {
        let mut rows = stmt
            .query(params![
                agent_did.as_str(),
                fts,
                text,
                scope_kind,
                scope_id,
                status,
                kind
            ])
            .map_err(|_| unavailable())?;
        while let Some(row) = rows.next().map_err(|_| unavailable())? {
            ids.push(row.get(0).map_err(|_| unavailable())?);
        }
    } else {
        let mut rows = stmt
            .query(params![
                agent_did.as_str(),
                "",
                text,
                scope_kind,
                scope_id,
                status,
                kind
            ])
            .map_err(|_| unavailable())?;
        while let Some(row) = rows.next().map_err(|_| unavailable())? {
            ids.push(row.get(0).map_err(|_| unavailable())?);
        }
    }
    Ok(ids)
}

/// 将查询文本转换为安全的 FTS5 词项查询；引号避免 OR/AND/NEAR 被当作操作符，
/// 无法提取词项时退回字面子串匹配。
pub(super) fn fts_query(text: &str) -> Option<String> {
    let terms = text
        .split_whitespace()
        .map(|token| {
            token
                .chars()
                .filter(|character| character.is_alphanumeric())
                .collect::<String>()
        })
        .filter(|token| !token.is_empty())
        .map(|token| format!("\"{token}\""))
        .collect::<Vec<_>>();
    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" AND "))
    }
}

fn validate_scope(
    scope_kind: MemoryScopeKind,
    scope_id: Option<&str>,
    limit: usize,
) -> Result<(), MemoryStoreError> {
    if !(1..=MAX_MEMORY_QUERY_LIMIT).contains(&limit) {
        return Err(MemoryStoreError::InvalidQuery(
            MemoryQueryError::InvalidLimit,
        ));
    }
    match (scope_kind, scope_id) {
        (MemoryScopeKind::Global, None) => Ok(()),
        (MemoryScopeKind::Global, Some(_)) => {
            Err(MemoryStoreError::InvalidItem(MemoryItemError::InvalidScope))
        }
        (_, Some(id)) if !id.trim().is_empty() => Ok(()),
        _ => Err(MemoryStoreError::InvalidItem(MemoryItemError::InvalidScope)),
    }
}

fn status_key(status: MemoryStatus) -> &'static str {
    match status {
        MemoryStatus::Candidate => "candidate",
        MemoryStatus::Active => "active",
        MemoryStatus::Superseded => "superseded",
        MemoryStatus::Archived => "archived",
    }
}

fn decode(agent_did: &AgentDid, id: &str, record: &str) -> Result<MemoryItem, MemoryStoreError> {
    let mut item: MemoryItem = serde_json::from_str(record).map_err(|_| unavailable())?;
    if &item.agent_did != agent_did || Uuid::parse_str(id).ok() != Some(item.memory_id.into()) {
        return Err(unavailable());
    }
    item.sanitize_secrets();
    item.validate().map_err(|_| unavailable())?;
    Ok(item)
}

fn unavailable() -> MemoryStoreError {
    MemoryStoreError::Storage("local SQLite store".into())
}
