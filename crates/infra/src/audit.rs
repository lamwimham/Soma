//! 本地审计存储：SQLite 追加、单链哈希串联与完整性校验。
//!
//! 该数据库与授权库、会话库使用独立文件。应用路径只能追加；完整性校验能发现改写、
//! 删除、插入、乱序与相对可信检查点的截断，但无法阻止拥有完整本地写权限的攻击者
//! 重写整条链——这一点在 `docs/audit-log.md` 中明确说明。

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use agent_core::audit::{
    AuditCheckpoint, AuditCheckpointStatus, AuditEvent, AuditEventDraft, AuditIntegrity,
    AuditLifecycle, AuditQuery, AuditRecord, AuditRetentionStatus, AuditSink, AuditStore,
    AuditStoreError, AuditVerification, AUDIT_RECORD_VERSION, GENESIS_PREVIOUS_HASH,
    MAX_AUDIT_PAGE,
};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use uuid::Uuid;

const SCHEMA_VERSION: u32 = 1;

pub struct SqliteAuditLog<C> {
    connection: Mutex<Connection>,
    clock: C,
    path: PathBuf,
}

/// 应用路径只能追加；整链显式删除后立即恢复触发器。
const APPEND_ONLY_TRIGGERS: &str = "
CREATE TRIGGER IF NOT EXISTS audit_record_append_only_update
BEFORE UPDATE ON audit_record
BEGIN
    SELECT RAISE(ABORT, 'audit records are append-only');
END;
CREATE TRIGGER IF NOT EXISTS audit_record_append_only_delete
BEFORE DELETE ON audit_record
BEGIN
    SELECT RAISE(ABORT, 'audit records are append-only');
END;
";

impl<C> SqliteAuditLog<C>
where
    C: Fn() -> Option<DateTime<Utc>> + Send + Sync,
{
    /// 打开独立审计库并执行一次重启链校验。任何破坏过的链都会在打开时失败。
    pub fn open(path: &Path, clock: C) -> Result<Self, AuditStoreError> {
        let mut connection =
            crate::sqlite::open_durable(path).map_err(|_| AuditStoreError::Unavailable)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| AuditStoreError::Unavailable)?;
        let version: u32 = transaction
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(|_| AuditStoreError::Unavailable)?;
        match version {
            0 => {
                transaction
                    .execute_batch(include_str!("audit.sql"))
                    .map_err(|_| AuditStoreError::Unavailable)?;
                transaction
                    .pragma_update(None, "user_version", SCHEMA_VERSION)
                    .map_err(|_| AuditStoreError::Unavailable)?;
            }
            SCHEMA_VERSION => {}
            _ => return Err(AuditStoreError::Unavailable),
        }
        transaction
            .commit()
            .map_err(|_| AuditStoreError::Unavailable)?;

        let store = Self {
            connection: Mutex::new(connection),
            clock,
            path: path.to_owned(),
        };
        store.verify(None)?;
        Ok(store)
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>, AuditStoreError> {
        self.connection
            .lock()
            .map_err(|_| AuditStoreError::Unavailable)
    }
}

impl<C> AuditSink for SqliteAuditLog<C>
where
    C: Fn() -> Option<DateTime<Utc>> + Send + Sync,
{
    fn append(&self, draft: AuditEventDraft) -> Result<AuditRecord, AuditStoreError> {
        let recorded_at = (self.clock)().ok_or(AuditStoreError::ClockUnavailable)?;
        let event = AuditEvent::new(
            Uuid::now_v7(),
            recorded_at,
            draft.subject,
            draft.correlation,
            draft.body,
        )
        .map_err(|_| AuditStoreError::InvalidEvent)?;

        let mut connection = self.lock()?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| AuditStoreError::Unavailable)?;
        // 链头与序号在同一写事务内读取，保证并发写入只有一个提交者。
        let previous: Option<(i64, String)> = transaction
            .query_row(
                "SELECT seq, hash FROM audit_record ORDER BY seq DESC LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|_| AuditStoreError::Unavailable)?;
        let (seq, previous_hash) = match previous {
            Some((seq, hash)) => {
                let seq = u64::try_from(seq).map_err(|_| AuditStoreError::Unavailable)?;
                (
                    seq.checked_add(1).ok_or(AuditStoreError::Unavailable)?,
                    hash,
                )
            }
            None => (1, GENESIS_PREVIOUS_HASH.to_owned()),
        };
        let record = AuditRecord::seal(AUDIT_RECORD_VERSION, seq, event, &previous_hash)
            .map_err(|_| AuditStoreError::InvalidEvent)?;
        let event_json =
            serde_json::to_vec(&record.event).map_err(|_| AuditStoreError::Unavailable)?;
        let correlation = &record.event.correlation;
        transaction
            .execute(
                "INSERT INTO audit_record
                 (seq, version, event_id, agent_did, kind, recorded_at_micros,
                  request_id, execution_id, action_id, event_json, previous_hash, hash)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    i64::try_from(seq).map_err(|_| AuditStoreError::Unavailable)?,
                    i64::from(record.version),
                    record.event.event_id.to_string(),
                    record.event.subject.agent_did.as_str(),
                    record.event.body.kind(),
                    record.event.recorded_at.timestamp_micros(),
                    correlation.request_id.map(|value| value.to_string()),
                    correlation
                        .execution_id
                        .map(|value| Uuid::from(value).to_string()),
                    correlation
                        .action_id
                        .as_ref()
                        .map(|value| value.as_str().to_owned()),
                    event_json,
                    record.previous_hash,
                    record.hash,
                ],
            )
            .map_err(|_| AuditStoreError::Unavailable)?;
        // 只有事务提交成功才向调用方报告已记录；失败路径由事务回滚保持链头不变。
        transaction
            .commit()
            .map_err(|_| AuditStoreError::Unavailable)?;
        Ok(record)
    }
}

impl<C> AuditStore for SqliteAuditLog<C>
where
    C: Fn() -> Option<DateTime<Utc>> + Send + Sync,
{
    fn query(&self, query: &AuditQuery) -> Result<Vec<AuditRecord>, AuditStoreError> {
        if query.limit == 0 || query.limit > MAX_AUDIT_PAGE {
            return Err(AuditStoreError::InvalidQuery);
        }
        let after_seq = match query.after_seq {
            Some(seq) => i64::try_from(seq).map_err(|_| AuditStoreError::InvalidQuery)?,
            None => 0,
        };
        let request_id = query.request_id.map(|value| value.to_string());
        let execution_id = query
            .execution_id
            .map(|value| Uuid::from(value).to_string());
        let action_id = query
            .action_id
            .as_ref()
            .map(|value| value.as_str().to_owned());
        let connection = self.lock()?;
        let mut statement = connection
            .prepare(
                "SELECT version, seq, event_json, previous_hash, hash FROM audit_record
                 WHERE agent_did = ?1 AND seq > ?2
                   AND (?3 IS NULL OR request_id = ?3)
                   AND (?4 IS NULL OR execution_id = ?4)
                   AND (?5 IS NULL OR action_id = ?5)
                 ORDER BY seq ASC LIMIT ?6",
            )
            .map_err(|_| AuditStoreError::Unavailable)?;
        let rows = statement
            .query_map(
                params![
                    query.agent_did.as_str(),
                    after_seq,
                    request_id,
                    execution_id,
                    action_id,
                    i64::from(query.limit),
                ],
                |row| {
                    Ok(RowRecord {
                        version: row.get(0)?,
                        seq: row.get(1)?,
                        event_json: row.get(2)?,
                        previous_hash: row.get(3)?,
                        hash: row.get(4)?,
                    })
                },
            )
            .map_err(|_| AuditStoreError::Unavailable)?;
        let mut records = Vec::new();
        for row in rows {
            let row = row.map_err(|_| AuditStoreError::Unavailable)?;
            records.push(decode_record(row)?);
        }
        Ok(records)
    }

    fn checkpoint(&self) -> Result<AuditCheckpoint, AuditStoreError> {
        let connection = self.lock()?;
        let last: Option<(i64, String)> = connection
            .query_row(
                "SELECT seq, hash FROM audit_record ORDER BY seq DESC LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|_| AuditStoreError::Unavailable)?;
        match last {
            Some((seq, hash)) => {
                let count = u64::try_from(seq).map_err(|_| AuditStoreError::Unavailable)?;
                AuditCheckpoint::new(count, hash).map_err(|_| AuditStoreError::Unavailable)
            }
            None => AuditCheckpoint::new(0, GENESIS_PREVIOUS_HASH)
                .map_err(|_| AuditStoreError::Unavailable),
        }
    }

    fn verify(
        &self,
        checkpoint: Option<&AuditCheckpoint>,
    ) -> Result<AuditVerification, AuditStoreError> {
        let connection = self.lock()?;
        let mut statement = connection
            .prepare(
                "SELECT version, seq, event_json, previous_hash, hash
                 FROM audit_record ORDER BY seq ASC",
            )
            .map_err(|_| AuditStoreError::Unavailable)?;
        let mut rows = statement
            .query([])
            .map_err(|_| AuditStoreError::Unavailable)?;

        let mut expected_seq = 1u64;
        let mut previous_hash = GENESIS_PREVIOUS_HASH.to_owned();
        let mut record_count = 0u64;
        let mut head_hash = GENESIS_PREVIOUS_HASH.to_owned();
        let mut checkpoint_head: Option<String> =
            checkpoint.map(|_| GENESIS_PREVIOUS_HASH.to_owned());

        while let Some(row) = rows.next().map_err(|_| AuditStoreError::Unavailable)? {
            let raw = RowRecord {
                version: row.get(0).map_err(|_| AuditStoreError::Unavailable)?,
                seq: row.get(1).map_err(|_| AuditStoreError::Unavailable)?,
                event_json: row.get(2).map_err(|_| AuditStoreError::Unavailable)?,
                previous_hash: row.get(3).map_err(|_| AuditStoreError::Unavailable)?,
                hash: row.get(4).map_err(|_| AuditStoreError::Unavailable)?,
            };
            let seq = u64::try_from(raw.seq)
                .map_err(|_| AuditStoreError::Integrity(AuditIntegrity::Malformed { seq: 0 }))?;
            if seq != expected_seq {
                return Err(AuditStoreError::Integrity(AuditIntegrity::SequenceGap {
                    expected: expected_seq,
                    found: seq,
                }));
            }
            if raw.previous_hash != previous_hash {
                return Err(AuditStoreError::Integrity(AuditIntegrity::BrokenLink {
                    seq,
                }));
            }
            let record = decode_record(raw)?;
            if checkpoint.is_some_and(|point| point.record_count == seq) {
                checkpoint_head = Some(record.hash.clone());
            }
            previous_hash = record.hash.clone();
            head_hash = record.hash;
            record_count = record_count
                .checked_add(1)
                .ok_or(AuditStoreError::Unavailable)?;
            expected_seq = expected_seq
                .checked_add(1)
                .ok_or(AuditStoreError::Unavailable)?;
        }
        drop(rows);
        drop(statement);

        if let Some(point) = checkpoint {
            if record_count < point.record_count {
                return Err(AuditStoreError::Integrity(AuditIntegrity::Truncated {
                    expected: point.record_count,
                    found: record_count,
                }));
            }
            if checkpoint_head.as_deref() != Some(point.head_hash.as_str()) {
                return Err(AuditStoreError::Integrity(
                    AuditIntegrity::CheckpointHeadMismatch,
                ));
            }
        }

        Ok(AuditVerification {
            record_count,
            head_hash,
            checkpoint: if checkpoint.is_some() {
                AuditCheckpointStatus::Matched
            } else {
                AuditCheckpointStatus::NotProvided
            },
        })
    }
}

impl<C> AuditLifecycle for SqliteAuditLog<C>
where
    C: Fn() -> Option<DateTime<Utc>> + Send + Sync,
{
    fn retention_status(&self) -> Result<AuditRetentionStatus, AuditStoreError> {
        let connection = self.lock()?;
        let (count, oldest, head_hash): (i64, Option<i64>, Option<String>) = connection
            .query_row(
                "SELECT COUNT(*), MIN(recorded_at_micros),
                        (SELECT hash FROM audit_record ORDER BY seq DESC LIMIT 1)
                 FROM audit_record",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .map_err(|_| AuditStoreError::Unavailable)?;
        let record_count = u64::try_from(count).map_err(|_| AuditStoreError::Unavailable)?;
        let oldest_recorded_at = match oldest {
            Some(micros) => {
                Some(DateTime::from_timestamp_micros(micros).ok_or(AuditStoreError::Unavailable)?)
            }
            None => None,
        };
        let page_count: i64 = connection
            .pragma_query_value(None, "page_count", |row| row.get(0))
            .map_err(|_| AuditStoreError::Unavailable)?;
        let page_size: i64 = connection
            .pragma_query_value(None, "page_size", |row| row.get(0))
            .map_err(|_| AuditStoreError::Unavailable)?;
        let mut estimated_bytes = u64::try_from(page_count.saturating_mul(page_size))
            .map_err(|_| AuditStoreError::Unavailable)?;
        let wal = self.path.with_extension("sqlite-wal");
        if let Ok(metadata) = std::fs::metadata(&wal) {
            estimated_bytes = estimated_bytes.saturating_add(metadata.len());
        }
        Ok(AuditRetentionStatus {
            record_count,
            head_hash: head_hash.unwrap_or_else(|| GENESIS_PREVIOUS_HASH.to_owned()),
            oldest_recorded_at,
            estimated_bytes,
        })
    }

    fn erase_all(&self) -> Result<(), AuditStoreError> {
        let mut connection = self.lock()?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| AuditStoreError::Unavailable)?;
        // 部分删除会破坏哈希链，因此整链一次性清除并在同一事务内恢复追加保护。
        transaction
            .execute_batch(
                "DROP TRIGGER IF EXISTS audit_record_append_only_update;
                 DROP TRIGGER IF EXISTS audit_record_append_only_delete;
                 DELETE FROM audit_record;",
            )
            .map_err(|_| AuditStoreError::Unavailable)?;
        transaction
            .execute_batch(APPEND_ONLY_TRIGGERS)
            .map_err(|_| AuditStoreError::Unavailable)?;
        transaction
            .commit()
            .map_err(|_| AuditStoreError::Unavailable)?;
        Ok(())
    }
}

struct RowRecord {
    version: i64,
    seq: i64,
    event_json: Vec<u8>,
    previous_hash: String,
    hash: String,
}

fn decode_record(raw: RowRecord) -> Result<AuditRecord, AuditStoreError> {
    let seq = u64::try_from(raw.seq)
        .map_err(|_| AuditStoreError::Integrity(AuditIntegrity::Malformed { seq: 0 }))?;
    if seq == 0 {
        return Err(AuditStoreError::Integrity(AuditIntegrity::Malformed {
            seq,
        }));
    }
    let version = u8::try_from(raw.version)
        .map_err(|_| AuditStoreError::Integrity(AuditIntegrity::Malformed { seq }))?;
    let event: AuditEvent = serde_json::from_slice(&raw.event_json)
        .map_err(|_| AuditStoreError::Integrity(AuditIntegrity::Malformed { seq }))?;
    event
        .validate()
        .map_err(|_| AuditStoreError::Integrity(AuditIntegrity::Malformed { seq }))?;
    let record = AuditRecord {
        version,
        seq,
        event,
        previous_hash: raw.previous_hash,
        hash: raw.hash,
    };
    if !record.hash_matches() {
        return Err(AuditStoreError::Integrity(AuditIntegrity::HashMismatch {
            seq,
        }));
    }
    Ok(record)
}
