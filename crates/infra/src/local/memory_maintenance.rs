use agent_core::identity::AgentDid;
use agent_core::memory::{
    MemoryMaintenanceJob, MemoryMaintenanceRequest, MemoryMaintenanceStore, MemoryStoreError,
};
use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use uuid::Uuid;

use super::SqliteAgentStore;

fn unavailable() -> MemoryStoreError {
    MemoryStoreError::Storage("memory maintenance storage is unavailable".to_owned())
}

fn read_job(row: &rusqlite::Row<'_>) -> Result<MemoryMaintenanceJob, rusqlite::Error> {
    let job_id: String = row.get(0)?;
    let agent_did: String = row.get(1)?;
    let checkpoint_id: String = row.get(2)?;
    let summary: String = row.get(3)?;
    let state: String = row.get(4)?;
    let attempts: i64 = row.get(5)?;
    let created_at: String = row.get(6)?;
    let job_id = Uuid::parse_str(&job_id).map_err(|_| rusqlite::Error::InvalidQuery)?;
    let agent_did = AgentDid::try_from(agent_did).map_err(|_| rusqlite::Error::InvalidQuery)?;
    let checkpoint_id =
        Uuid::parse_str(&checkpoint_id).map_err(|_| rusqlite::Error::InvalidQuery)?;
    let created_at = DateTime::parse_from_rfc3339(&created_at)
        .map(|value| value.with_timezone(&Utc))
        .map_err(|_| rusqlite::Error::InvalidQuery)?;
    Ok(MemoryMaintenanceJob {
        job_id,
        request: MemoryMaintenanceRequest {
            agent_did,
            checkpoint_id,
            summary,
            created_at,
        },
        state,
        attempts: u32::try_from(attempts).unwrap_or(u32::MAX),
    })
}

#[async_trait]
impl MemoryMaintenanceStore for SqliteAgentStore {
    async fn enqueue_memory_maintenance(
        &self,
        request: MemoryMaintenanceRequest,
    ) -> Result<(), MemoryStoreError> {
        if request.summary.trim().is_empty() || request.summary.len() > 16 * 1024 {
            return Err(unavailable());
        }
        self.run(unavailable, move |connection| {
            let now = request.created_at.to_rfc3339();
            let existing: Option<String> = connection
                .query_row(
                    "SELECT state FROM memory_maintenance_jobs
                     WHERE agent_did = ?1 AND checkpoint_id = ?2",
                    params![
                        request.agent_did.as_str(),
                        request.checkpoint_id.to_string()
                    ],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|_| unavailable())?;
            if matches!(existing.as_deref(), Some("completed") | Some("running")) {
                return Ok(());
            }
            connection
                .execute(
                    "INSERT INTO memory_maintenance_jobs
                         (job_id, agent_did, checkpoint_id, summary, state, attempts,
                          available_at, last_error, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, 'queued', 0, ?5, NULL, ?5, ?5)
                     ON CONFLICT (agent_did, checkpoint_id) DO UPDATE SET
                         summary = excluded.summary,
                         state = 'queued',
                         available_at = excluded.available_at,
                         last_error = NULL,
                         updated_at = excluded.updated_at",
                    params![
                        Uuid::now_v7().to_string(),
                        request.agent_did.as_str(),
                        request.checkpoint_id.to_string(),
                        request.summary,
                        now,
                    ],
                )
                .map_err(|_| unavailable())?;
            Ok(())
        })
        .await
    }
}

impl SqliteAgentStore {
    pub async fn claim_memory_maintenance(
        &self,
        agent_did: &AgentDid,
        now: DateTime<Utc>,
    ) -> Result<Option<MemoryMaintenanceJob>, MemoryStoreError> {
        let agent_did = agent_did.clone();
        self.run(unavailable, move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| unavailable())?;
            let stale = (now - Duration::minutes(10)).to_rfc3339();
            let now_text = now.to_rfc3339();
            let id: Option<String> = tx
                .query_row(
                    "SELECT job_id FROM memory_maintenance_jobs
                     WHERE agent_did = ?1
                       AND ((state IN ('queued', 'failed') AND available_at <= ?2)
                            OR (state = 'running' AND updated_at <= ?3))
                     ORDER BY created_at, job_id LIMIT 1",
                    params![agent_did.as_str(), now_text, stale],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|_| unavailable())?;
            let Some(id) = id else {
                tx.commit().map_err(|_| unavailable())?;
                return Ok(None);
            };
            tx.execute(
                "UPDATE memory_maintenance_jobs
                 SET state = 'running', attempts = attempts + 1, updated_at = ?2
                 WHERE job_id = ?1",
                params![id, now_text],
            )
            .map_err(|_| unavailable())?;
            let job = tx
                .query_row(
                    "SELECT job_id, agent_did, checkpoint_id, summary, state, attempts, created_at
                     FROM memory_maintenance_jobs WHERE job_id = ?1",
                    params![id],
                    read_job,
                )
                .map_err(|_| unavailable())?;
            tx.commit().map_err(|_| unavailable())?;
            Ok(Some(job))
        })
        .await
    }

    pub async fn finish_memory_maintenance(
        &self,
        job_id: Uuid,
        now: DateTime<Utc>,
        error: Option<&str>,
    ) -> Result<(), MemoryStoreError> {
        let error = error.map(|value| value.chars().take(512).collect::<String>());
        self.run(unavailable, move |connection| {
            let state = if error.is_some() {
                "failed"
            } else {
                "completed"
            };
            let available = if error.is_some() {
                (now + Duration::minutes(1)).to_rfc3339()
            } else {
                now.to_rfc3339()
            };
            connection
                .execute(
                    "UPDATE memory_maintenance_jobs
                     SET state = ?2, available_at = ?3, last_error = ?4, updated_at = ?3
                     WHERE job_id = ?1",
                    params![job_id.to_string(), state, available, error],
                )
                .map_err(|_| unavailable())?;
            Ok(())
        })
        .await
    }
}
