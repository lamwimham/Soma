use agent_core::identity::AgentDid;
use agent_core::memory::{
    memory_sync_eligible, MemoryId, MemoryItem, MemoryQueryError, MemoryStoreError,
    MemorySyncChange, MemorySyncDocument, MemorySyncOutboxEntry, MemorySyncState, MemorySyncStore,
    MAX_MEMORY_QUERY_LIMIT,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use uuid::Uuid;

use super::SqliteAgentStore;

#[async_trait]
impl MemorySyncStore for SqliteAgentStore {
    async fn enable_sync(
        &self,
        agent_did: &AgentDid,
        now: DateTime<Utc>,
    ) -> Result<(), MemoryStoreError> {
        let agent_did = agent_did.clone();
        self.run(unavailable, move |connection| {
            let tx = connection.transaction().map_err(|_| unavailable())?;
            let inserted = tx
                .execute(
                    "INSERT INTO memory_sync_enabled (agent_did, enabled_at)
                     VALUES (?1, ?2)
                     ON CONFLICT (agent_did) DO NOTHING",
                    params![agent_did.as_str(), now.to_rfc3339()],
                )
                .map_err(|_| unavailable())?;
            if inserted > 0 {
                // 只在首次开启时回填既有条目；后续写入已由触发器记录，避免重复回填远端落盘条目。
                tx.execute(
                    "INSERT INTO memory_sync_changes
                         (agent_did, memory_id, revision, origin_device_id, changed_at, deleted, record)
                     SELECT
                         m.agent_did,
                         m.memory_id,
                         COALESCE(json_extract(m.record, '$.revision'), 0),
                         json_extract(m.record, '$.origin_device_id'),
                         COALESCE(json_extract(m.record, '$.updated_at'), strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
                         0,
                         m.record
                     FROM memory_items m
                     WHERE m.agent_did = ?1
                       AND m.sync_eligible = 1",
                    params![agent_did.as_str()],
                )
                .map_err(|_| unavailable())?;
            }
            tx.commit().map_err(|_| unavailable())
        })
        .await
    }

    async fn sync_state(
        &self,
        agent_did: &AgentDid,
        device_id: &str,
    ) -> Result<MemorySyncState, MemoryStoreError> {
        let agent_did = agent_did.clone();
        let device_id = device_id.to_owned();
        self.read(unavailable, move |connection| {
            let state: Option<(i64, i64)> = connection
                .query_row(
                    "SELECT last_change_seq, last_pull_cursor FROM memory_sync_state
                     WHERE agent_did = ?1 AND device_id = ?2",
                    params![agent_did.as_str(), device_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(|_| unavailable())?;
            Ok(match state {
                Some((last_change_seq, last_pull_cursor)) => MemorySyncState {
                    last_change_seq,
                    last_pull_cursor: u64::try_from(last_pull_cursor).map_err(|_| unavailable())?,
                },
                None => MemorySyncState::default(),
            })
        })
        .await
    }

    async fn pending_sync_changes(
        &self,
        agent_did: &AgentDid,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<MemorySyncChange>, MemoryStoreError> {
        validate_limit(limit)?;
        let agent_did = agent_did.clone();
        self.read(unavailable, move |connection| {
            let mut stmt = connection
                .prepare_cached(
                    "SELECT seq, memory_id, revision, origin_device_id, changed_at, deleted, record
                     FROM memory_sync_changes
                     WHERE agent_did = ?1 AND seq > ?2
                     ORDER BY seq
                     LIMIT ?3",
                )
                .map_err(|_| unavailable())?;
            let mut rows = stmt
                .query(params![agent_did.as_str(), after_seq, limit])
                .map_err(|_| unavailable())?;
            let mut changes = Vec::new();
            while let Some(row) = rows.next().map_err(|_| unavailable())? {
                let seq: i64 = row.get(0).map_err(|_| unavailable())?;
                let id_text: String = row.get(1).map_err(|_| unavailable())?;
                let revision: i64 = row.get(2).map_err(|_| unavailable())?;
                let origin_device_id: Option<String> = row.get(3).map_err(|_| unavailable())?;
                let changed_at_text: String = row.get(4).map_err(|_| unavailable())?;
                let deleted: i64 = row.get(5).map_err(|_| unavailable())?;
                let record: String = row.get(6).map_err(|_| unavailable())?;
                let memory_id = parse_memory_id(&id_text)?;
                let changed_at = parse_time(&changed_at_text)?;
                let revision = u64::try_from(revision).map_err(|_| unavailable())?;
                let item = if deleted == 0 {
                    Some(decode_item(&agent_did, &id_text, &record)?)
                } else {
                    None
                };
                changes.push(MemorySyncChange {
                    seq,
                    memory_id,
                    revision,
                    origin_device_id,
                    changed_at,
                    deleted: deleted != 0,
                    item,
                });
            }
            Ok(changes)
        })
        .await
    }

    async fn enqueue_sync_outbox(
        &self,
        agent_did: &AgentDid,
        device_id: &str,
        entries: Vec<MemorySyncOutboxEntry>,
        next_change_seq: i64,
        now: DateTime<Utc>,
    ) -> Result<(), MemoryStoreError> {
        let agent_did = agent_did.clone();
        let device_id = device_id.to_owned();
        self.run(unavailable, move |connection| {
            let tx = connection.transaction().map_err(|_| unavailable())?;
            let now = now.to_rfc3339();
            for entry in &entries {
                tx.execute(
                    "INSERT INTO memory_sync_outbox
                         (agent_did, device_id, envelope_id, document_id, ciphertext, state, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6)",
                    params![
                        agent_did.as_str(),
                        device_id,
                        entry.envelope_id.to_string(),
                        entry.document_id,
                        entry.ciphertext,
                        now,
                    ],
                )
                .map_err(|_| unavailable())?;
            }
            upsert_change_state(&tx, &agent_did, &device_id, next_change_seq, &now)?;
            tx.commit().map_err(|_| unavailable())
        })
        .await
    }

    async fn pending_sync_outbox(
        &self,
        agent_did: &AgentDid,
        device_id: &str,
        limit: usize,
    ) -> Result<Vec<MemorySyncOutboxEntry>, MemoryStoreError> {
        validate_limit(limit)?;
        let agent_did = agent_did.clone();
        let device_id = device_id.to_owned();
        self.read(unavailable, move |connection| {
            let mut stmt = connection
                .prepare_cached(
                    "SELECT envelope_id, document_id, ciphertext
                     FROM memory_sync_outbox
                     WHERE agent_did = ?1 AND device_id = ?2 AND state = 'pending'
                     ORDER BY seq
                     LIMIT ?3",
                )
                .map_err(|_| unavailable())?;
            let mut rows = stmt
                .query(params![agent_did.as_str(), device_id, limit])
                .map_err(|_| unavailable())?;
            let mut entries = Vec::new();
            while let Some(row) = rows.next().map_err(|_| unavailable())? {
                let envelope_id: String = row.get(0).map_err(|_| unavailable())?;
                entries.push(MemorySyncOutboxEntry {
                    envelope_id: Uuid::parse_str(&envelope_id).map_err(|_| unavailable())?,
                    document_id: row.get(1).map_err(|_| unavailable())?,
                    ciphertext: row.get(2).map_err(|_| unavailable())?,
                });
            }
            Ok(entries)
        })
        .await
    }

    async fn ack_sync_outbox(
        &self,
        agent_did: &AgentDid,
        device_id: &str,
        envelope_ids: &[Uuid],
        now: DateTime<Utc>,
    ) -> Result<(), MemoryStoreError> {
        let agent_did = agent_did.clone();
        let device_id = device_id.to_owned();
        let envelope_ids: Vec<String> = envelope_ids.iter().map(Uuid::to_string).collect();
        self.run(unavailable, move |connection| {
            let tx = connection.transaction().map_err(|_| unavailable())?;
            let now = now.to_rfc3339();
            for envelope_id in &envelope_ids {
                tx.execute(
                    "UPDATE memory_sync_outbox
                     SET state = 'acked', acked_at = ?4
                     WHERE agent_did = ?1 AND device_id = ?2 AND envelope_id = ?3
                       AND state = 'pending'",
                    params![agent_did.as_str(), device_id, envelope_id, now],
                )
                .map_err(|_| unavailable())?;
            }
            tx.execute(
                "UPDATE memory_sync_state SET updated_at = ?3
                 WHERE agent_did = ?1 AND device_id = ?2",
                params![agent_did.as_str(), device_id, now],
            )
            .map_err(|_| unavailable())?;
            tx.commit().map_err(|_| unavailable())
        })
        .await
    }

    async fn current_sync_document(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
    ) -> Result<Option<MemorySyncDocument>, MemoryStoreError> {
        let agent_did = agent_did.clone();
        let id = Uuid::from(memory_id).to_string();
        self.read(unavailable, move |connection| {
            let record: Option<String> = connection
                .query_row(
                    "SELECT record FROM memory_items WHERE agent_did = ?1 AND memory_id = ?2",
                    params![agent_did.as_str(), id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|_| unavailable())?;
            if let Some(record) = record {
                let item = decode_item(&agent_did, &id, &record)?;
                // 已离开同步范围但仍保留在本地的条目（如敏感引用）不再暴露为可覆盖文档；
                // 若撤回时留下墓碑，则按墓碑参与冲突比较。
                if memory_sync_eligible(&item) {
                    let origin_device_id = item.origin_device_id.clone().unwrap_or_default();
                    return Ok(Some(MemorySyncDocument {
                        memory_id,
                        agent_did,
                        revision: item.revision,
                        origin_device_id,
                        updated_at: item.updated_at,
                        deleted_at: None,
                        item: Some(item),
                    }));
                }
            }
            let tombstone: Option<(i64, Option<String>, String, String)> = connection
                .query_row(
                    "SELECT revision, origin_device_id, deleted_at, updated_at
                     FROM memory_sync_tombstones WHERE agent_did = ?1 AND memory_id = ?2",
                    params![agent_did.as_str(), id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()
                .map_err(|_| unavailable())?;
            let Some((revision, origin_device_id, deleted_at, updated_at)) = tombstone else {
                return Ok(None);
            };
            Ok(Some(MemorySyncDocument {
                memory_id,
                agent_did,
                revision: u64::try_from(revision).map_err(|_| unavailable())?,
                origin_device_id: origin_device_id.unwrap_or_default(),
                updated_at: parse_time(&updated_at)?,
                deleted_at: Some(parse_time(&deleted_at)?),
                item: None,
            }))
        })
        .await
    }

    async fn apply_remote_sync_document(
        &self,
        agent_did: &AgentDid,
        mut document: MemorySyncDocument,
        now: DateTime<Utc>,
    ) -> Result<(), MemoryStoreError> {
        if let Some(item) = document.item.as_mut() {
            item.sanitize_secrets();
            item.validate().map_err(MemoryStoreError::InvalidItem)?;
        }
        let agent_did = agent_did.clone();
        self.run(unavailable, move |connection| {
            let tx = connection.transaction().map_err(|_| unavailable())?;
            let before_seq: i64 = tx
                .query_row(
                    "SELECT COALESCE(MAX(seq), 0) FROM memory_sync_changes WHERE agent_did = ?1",
                    params![agent_did.as_str()],
                    |row| row.get(0),
                )
                .map_err(|_| unavailable())?;
            if document.deleted_at.is_some() {
                tx.execute(
                    "DELETE FROM memory_items WHERE agent_did = ?1 AND memory_id = ?2",
                    params![
                        agent_did.as_str(),
                        Uuid::from(document.memory_id).to_string()
                    ],
                )
                .map_err(|_| unavailable())?;
                let deleted_at = document.deleted_at.unwrap_or(now);
                tx.execute(
                    "INSERT INTO memory_sync_tombstones
                         (agent_did, memory_id, revision, origin_device_id, deleted_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT (agent_did, memory_id) DO UPDATE SET
                         revision = excluded.revision,
                         origin_device_id = excluded.origin_device_id,
                         deleted_at = excluded.deleted_at,
                         updated_at = excluded.updated_at",
                    params![
                        agent_did.as_str(),
                        Uuid::from(document.memory_id).to_string(),
                        i64::try_from(document.revision).map_err(|_| unavailable())?,
                        document.origin_device_id,
                        deleted_at.to_rfc3339(),
                        document.updated_at.to_rfc3339(),
                    ],
                )
                .map_err(|_| unavailable())?;
            } else {
                let item = document.item.take().ok_or_else(unavailable)?;
                let record = serde_json::to_string(&item).map_err(|_| unavailable())?;
                tx.execute(
                    "INSERT INTO memory_items
                         (agent_did, memory_id, record, updated_seconds, updated_nanos)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (agent_did, memory_id) DO UPDATE
                         SET record = excluded.record,
                             updated_seconds = excluded.updated_seconds,
                             updated_nanos = excluded.updated_nanos",
                    params![
                        agent_did.as_str(),
                        Uuid::from(document.memory_id).to_string(),
                        record,
                        item.updated_at.timestamp(),
                        item.updated_at.timestamp_subsec_nanos(),
                    ],
                )
                .map_err(|_| unavailable())?;
                tx.execute(
                    "DELETE FROM memory_sync_tombstones WHERE agent_did = ?1 AND memory_id = ?2",
                    params![
                        agent_did.as_str(),
                        Uuid::from(document.memory_id).to_string()
                    ],
                )
                .map_err(|_| unavailable())?;
            }
            // 远端落盘触发的本地变更行属于回声，在同一事务内删除，避免触碰本地消费水位。
            tx.execute(
                "DELETE FROM memory_sync_changes WHERE agent_did = ?1 AND seq > ?2",
                params![agent_did.as_str(), before_seq],
            )
            .map_err(|_| unavailable())?;
            tx.commit().map_err(|_| unavailable())
        })
        .await
    }

    async fn advance_sync_cursor(
        &self,
        agent_did: &AgentDid,
        device_id: &str,
        cursor: u64,
        now: DateTime<Utc>,
    ) -> Result<(), MemoryStoreError> {
        let cursor = i64::try_from(cursor).map_err(|_| unavailable())?;
        let agent_did = agent_did.clone();
        let device_id = device_id.to_owned();
        self.run(unavailable, move |connection| {
            connection
                .execute(
                    "INSERT INTO memory_sync_state
                         (agent_did, device_id, last_change_seq, last_pull_cursor, updated_at)
                     VALUES (?1, ?2, 0, ?3, ?4)
                     ON CONFLICT (agent_did, device_id) DO UPDATE SET
                         last_pull_cursor = MAX(memory_sync_state.last_pull_cursor, excluded.last_pull_cursor),
                         updated_at = excluded.updated_at",
                    params![
                        agent_did.as_str(),
                        device_id,
                        cursor,
                        now.to_rfc3339(),
                    ],
                )
                .map_err(|_| unavailable())?;
            Ok(())
        })
        .await
    }
}

fn upsert_change_state(
    connection: &Connection,
    agent_did: &AgentDid,
    device_id: &str,
    next_change_seq: i64,
    now: &str,
) -> Result<(), MemoryStoreError> {
    connection
        .execute(
            "INSERT INTO memory_sync_state
                 (agent_did, device_id, last_change_seq, last_pull_cursor, updated_at)
             VALUES (?1, ?2, ?3, 0, ?4)
             ON CONFLICT (agent_did, device_id) DO UPDATE SET
                 last_change_seq = MAX(memory_sync_state.last_change_seq, excluded.last_change_seq),
                 updated_at = excluded.updated_at",
            params![agent_did.as_str(), device_id, next_change_seq, now],
        )
        .map_err(|_| unavailable())?;
    Ok(())
}

fn validate_limit(limit: usize) -> Result<(), MemoryStoreError> {
    if (1..=MAX_MEMORY_QUERY_LIMIT).contains(&limit) {
        Ok(())
    } else {
        Err(MemoryStoreError::InvalidQuery(
            MemoryQueryError::InvalidLimit,
        ))
    }
}

fn parse_memory_id(value: &str) -> Result<MemoryId, MemoryStoreError> {
    Uuid::parse_str(value)
        .map(MemoryId::from)
        .map_err(|_| unavailable())
}

fn parse_time(value: &str) -> Result<DateTime<Utc>, MemoryStoreError> {
    DateTime::parse_from_rfc3339(value)
        .map(|time| time.with_timezone(&Utc))
        .map_err(|_| unavailable())
}

fn decode_item(
    agent_did: &AgentDid,
    id: &str,
    record: &str,
) -> Result<MemoryItem, MemoryStoreError> {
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
