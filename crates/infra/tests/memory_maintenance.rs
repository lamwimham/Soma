use std::path::PathBuf;

use agent_core::identity::AgentDid;
use agent_core::memory::{MemoryMaintenanceRequest, MemoryMaintenanceStore, MemoryStoreError};
use agent_infra::local::SqliteAgentStore;
use chrono::{Duration, TimeZone, Utc};
use uuid::Uuid;

struct TempDb(PathBuf);

impl TempDb {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "soma-memory-maintenance-{label}-{}",
            Uuid::now_v7()
        ));
        Self(path)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn now() -> chrono::DateTime<Utc> {
    Utc.timestamp_opt(1_800_000_000, 0).single().unwrap()
}

fn request(
    agent_did: AgentDid,
    checkpoint_id: Uuid,
    created_at: chrono::DateTime<Utc>,
) -> MemoryMaintenanceRequest {
    MemoryMaintenanceRequest {
        agent_did,
        checkpoint_id,
        summary: "The user prefers window seats.".to_owned(),
        created_at,
    }
}

#[tokio::test]
async fn maintenance_jobs_are_durable_idempotent_and_retryable() -> Result<(), MemoryStoreError> {
    let db = TempDb::new("queue");
    let store = SqliteAgentStore::open(db.path()).unwrap();
    let agent = AgentDid::try_from("did:web:memory-maintenance.example".to_owned()).unwrap();
    let checkpoint = Uuid::now_v7();
    let created_at = now();
    store
        .enqueue_memory_maintenance(request(agent.clone(), checkpoint, created_at))
        .await?;
    store
        .enqueue_memory_maintenance(request(agent.clone(), checkpoint, created_at))
        .await?;

    let claimed = store
        .claim_memory_maintenance(&agent, created_at)
        .await?
        .expect("queued job");
    assert_eq!(claimed.request.checkpoint_id, checkpoint);
    assert_eq!(claimed.state, "running");
    assert_eq!(claimed.attempts, 1);
    assert!(store
        .claim_memory_maintenance(&agent, created_at)
        .await?
        .is_none());

    store
        .finish_memory_maintenance(claimed.job_id, created_at, Some("temporary"))
        .await?;
    assert!(store
        .claim_memory_maintenance(&agent, created_at)
        .await?
        .is_none());
    let retry = store
        .claim_memory_maintenance(&agent, created_at + Duration::minutes(2))
        .await?
        .expect("retryable job");
    assert_eq!(retry.attempts, 2);
    store
        .finish_memory_maintenance(retry.job_id, created_at + Duration::minutes(2), None)
        .await?;
    assert!(store
        .claim_memory_maintenance(&agent, created_at + Duration::minutes(3))
        .await?
        .is_none());
    Ok(())
}
