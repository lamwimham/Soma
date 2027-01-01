use agent_core::identity::AgentDid;
use agent_core::memory::{
    memory_sync_eligible, MemorySyncCipher, MemorySyncDocument, MemorySyncEnvelope,
    MemorySyncError, MemorySyncOutboxEntry, MemorySyncReport, MemorySyncStore, MemorySyncTransport,
};
use chrono::{DateTime, Utc};
use uuid::Uuid;

const SYNC_BATCH_LIMIT: usize = 100;

/// 记忆同步用例：本地变更入队 -> 推送密文 -> 拉取并确定性合并。
/// 设备配对、密钥交换和中继鉴权由 M4 (#50) 的端口实现提供。
pub struct MemorySyncService<'a> {
    store: &'a dyn MemorySyncStore,
    cipher: &'a dyn MemorySyncCipher,
    transport: &'a dyn MemorySyncTransport,
    device_id: String,
}

impl<'a> MemorySyncService<'a> {
    pub fn new(
        store: &'a dyn MemorySyncStore,
        cipher: &'a dyn MemorySyncCipher,
        transport: &'a dyn MemorySyncTransport,
        device_id: impl Into<String>,
    ) -> Self {
        Self {
            store,
            cipher,
            transport,
            device_id: device_id.into(),
        }
    }

    pub async fn sync_once(
        &self,
        agent_did: &AgentDid,
        now: DateTime<Utc>,
    ) -> Result<MemorySyncReport, MemorySyncError> {
        let enqueued = self.enqueue_local_changes(agent_did, now).await?;
        let pushed = self.push_outbox(agent_did, now).await?;
        let report = self.pull_and_apply(agent_did, now).await?;
        Ok(MemorySyncReport {
            enqueued,
            pushed,
            ..report
        })
    }

    pub async fn enqueue_local_changes(
        &self,
        agent_did: &AgentDid,
        now: DateTime<Utc>,
    ) -> Result<usize, MemorySyncError> {
        self.validate_device()?;
        storage(self.store.enable_sync(agent_did, now).await)?;
        let state = storage(self.store.sync_state(agent_did, &self.device_id).await)?;
        let changes = storage(
            self.store
                .pending_sync_changes(agent_did, state.last_change_seq, SYNC_BATCH_LIMIT)
                .await,
        )?;
        let Some(last_seq) = changes.last().map(|change| change.seq) else {
            return Ok(0);
        };
        let mut entries = Vec::with_capacity(changes.len());
        for change in changes {
            let document = if change.deleted {
                MemorySyncDocument::tombstone(
                    agent_did.clone(),
                    change.memory_id,
                    change.revision,
                    &self.device_id,
                    change.changed_at,
                )
            } else {
                let mut item = change.item.ok_or(MemorySyncError::InvalidPayload)?;
                if &item.agent_did != agent_did
                    || item.memory_id != change.memory_id
                    || !memory_sync_eligible(&item)
                {
                    return Err(MemorySyncError::InvalidPayload);
                }
                item.sanitize_secrets();
                MemorySyncDocument::from_item(item, &self.device_id)
            };
            document
                .validate()
                .map_err(|_| MemorySyncError::InvalidPayload)?;
            let plaintext =
                serde_json::to_vec(&document).map_err(|_| MemorySyncError::InvalidPayload)?;
            let ciphertext = self
                .cipher
                .encrypt(agent_did, &self.device_id, &plaintext)?;
            entries.push(MemorySyncOutboxEntry {
                envelope_id: Uuid::now_v7(),
                document_id: Uuid::from(document.memory_id).to_string(),
                ciphertext,
            });
        }
        let count = entries.len();
        storage(
            self.store
                .enqueue_sync_outbox(agent_did, &self.device_id, entries, last_seq, now)
                .await,
        )?;
        Ok(count)
    }

    pub async fn push_outbox(
        &self,
        agent_did: &AgentDid,
        now: DateTime<Utc>,
    ) -> Result<usize, MemorySyncError> {
        self.validate_device()?;
        let entries = storage(
            self.store
                .pending_sync_outbox(agent_did, &self.device_id, SYNC_BATCH_LIMIT)
                .await,
        )?;
        if entries.is_empty() {
            return Ok(0);
        }
        let envelopes: Vec<MemorySyncEnvelope> = entries
            .iter()
            .map(|entry| MemorySyncEnvelope {
                envelope_id: entry.envelope_id,
                agent_did: agent_did.clone(),
                origin_device_id: self.device_id.clone(),
                ciphertext: entry.ciphertext.clone(),
            })
            .collect();
        self.transport
            .push(agent_did, &self.device_id, &envelopes)
            .await?;
        let count = entries.len();
        let ids: Vec<Uuid> = entries.iter().map(|entry| entry.envelope_id).collect();
        storage(
            self.store
                .ack_sync_outbox(agent_did, &self.device_id, &ids, now)
                .await,
        )?;
        Ok(count)
    }

    pub async fn pull_and_apply(
        &self,
        agent_did: &AgentDid,
        now: DateTime<Utc>,
    ) -> Result<MemorySyncReport, MemorySyncError> {
        self.validate_device()?;
        storage(self.store.enable_sync(agent_did, now).await)?;
        let state = storage(self.store.sync_state(agent_did, &self.device_id).await)?;
        let batch = self
            .transport
            .pull(agent_did, &self.device_id, state.last_pull_cursor)
            .await?;
        let mut report = MemorySyncReport {
            pulled: batch.envelopes.len(),
            ..MemorySyncReport::default()
        };
        for envelope in batch.envelopes {
            if envelope.agent_did != *agent_did
                || envelope.origin_device_id.trim().is_empty()
                || envelope.origin_device_id == self.device_id
            {
                report.skipped += 1;
                continue;
            }
            let plaintext =
                self.cipher
                    .decrypt(agent_did, &self.device_id, &envelope.ciphertext)?;
            let mut document: MemorySyncDocument =
                serde_json::from_slice(&plaintext).map_err(|_| MemorySyncError::InvalidPayload)?;
            if document.agent_did != *agent_did
                || document.origin_device_id != envelope.origin_device_id
            {
                return Err(MemorySyncError::InvalidPayload);
            }
            if let Some(item) = document.item.as_mut() {
                if &item.agent_did != agent_did
                    || item.memory_id != document.memory_id
                    || !memory_sync_eligible(item)
                {
                    report.skipped += 1;
                    continue;
                }
                item.sanitize_secrets();
                item.validate()
                    .map_err(|_| MemorySyncError::InvalidPayload)?;
            }
            document
                .validate()
                .map_err(|_| MemorySyncError::InvalidPayload)?;
            if let Some(local) = storage(
                self.store
                    .current_sync_document(agent_did, document.memory_id)
                    .await,
            )? {
                if !document.wins_over(&local) {
                    report.skipped += 1;
                    continue;
                }
            }
            storage(
                self.store
                    .apply_remote_sync_document(agent_did, document, now)
                    .await,
            )?;
            report.applied += 1;
        }
        // 仅当整批信封成功处理（包含跳过重复文档）后才推进远端游标；
        // 中途失败时保持旧游标，重试会幂等重放已应用文档并继续剩余信封。
        if batch.cursor > state.last_pull_cursor {
            storage(
                self.store
                    .advance_sync_cursor(agent_did, &self.device_id, batch.cursor, now)
                    .await,
            )?;
        }
        Ok(report)
    }

    fn validate_device(&self) -> Result<(), MemorySyncError> {
        if self.device_id.trim().is_empty() {
            Err(MemorySyncError::InvalidPayload)
        } else {
            Ok(())
        }
    }
}

fn storage<T>(
    result: Result<T, agent_core::memory::MemoryStoreError>,
) -> Result<T, MemorySyncError> {
    result.map_err(|_| MemorySyncError::StorageUnavailable)
}
