use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use agent_app::audit_maintenance::{erase_audit, export_audit, retention_report};
use agent_core::audit::{
    AuditApprovalOutcome, AuditCode, AuditCorrelation, AuditEvent, AuditEventBody, AuditEventDraft,
    AuditExecutionOutcome, AuditIntegrity, AuditLifecycle, AuditQuery, AuditRetentionPolicy,
    AuditSink, AuditStore, AuditStoreError, AuditSubject, GENESIS_PREVIOUS_HASH,
};
use agent_core::identity::{AgentDid, DeviceId, TaskId, UserId};
use agent_infra::audit::SqliteAuditLog;
use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::Connection;
use uuid::Uuid;

const START_SECONDS: i64 = 1_800_000_000;

struct Database(PathBuf);

impl Database {
    fn new() -> Self {
        let directory =
            std::env::temp_dir().join(format!("soma-audit-lifecycle-{}", Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        Self(directory)
    }

    fn path(&self) -> PathBuf {
        self.0.join("audit.sqlite")
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Clock(AtomicI64);

impl Clock {
    fn new() -> Arc<Self> {
        Arc::new(Self(AtomicI64::new(START_SECONDS)))
    }

    fn now(&self) -> Option<DateTime<Utc>> {
        DateTime::from_timestamp(self.0.load(Ordering::SeqCst), 0)
    }

    fn advance(&self, delta: TimeDelta) {
        self.0.fetch_add(delta.num_seconds(), Ordering::SeqCst);
    }
}

type Store = SqliteAuditLog<Box<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync>>;

fn open(database: &Database, clock: &Arc<Clock>) -> Store {
    let clock = Arc::clone(clock);
    let clock: Box<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync> = Box::new(move || clock.now());
    SqliteAuditLog::open(&database.path(), clock).expect("open audit store")
}

fn did(value: &str) -> AgentDid {
    AgentDid::try_from(value.to_owned()).unwrap()
}

fn draft(agent_did: &AgentDid, request_id: u128) -> AuditEventDraft {
    AuditEventDraft {
        subject: AuditSubject {
            owner: UserId::from(Uuid::from_u128(1)),
            agent_did: agent_did.clone(),
            device: Some(DeviceId::from(Uuid::from_u128(2))),
            task: Some(TaskId::from(Uuid::from_u128(3))),
        },
        correlation: AuditCorrelation {
            request_id: Some(Uuid::from_u128(request_id)),
            ..AuditCorrelation::default()
        },
        body: AuditEventBody::ExecutionOutcome {
            outcome: AuditExecutionOutcome::Succeeded,
            code: AuditCode::new("completed").unwrap(),
        },
    }
}

fn approval_draft(agent_did: &AgentDid, request_id: u128) -> AuditEventDraft {
    AuditEventDraft {
        subject: AuditSubject {
            owner: UserId::from(Uuid::from_u128(1)),
            agent_did: agent_did.clone(),
            device: Some(DeviceId::from(Uuid::from_u128(2))),
            task: Some(TaskId::from(Uuid::from_u128(3))),
        },
        correlation: AuditCorrelation {
            request_id: Some(Uuid::from_u128(request_id)),
            ..AuditCorrelation::default()
        },
        body: AuditEventBody::ApprovalOutcome {
            outcome: AuditApprovalOutcome::Approved,
            evidence_id: Some(Uuid::from_u128(9)),
            expires_at: None,
            max_uses: Some(1),
        },
    }
}

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp(START_SECONDS, 0).unwrap()
}

#[test]
fn retention_status_tracks_count_age_and_size_without_deleting() {
    let database = Database::new();
    let clock = Clock::new();
    let store = open(&database, &clock);
    let agent = did("did:web:agent.example");
    for request in 1..=3 {
        store.append(draft(&agent, request)).unwrap();
    }
    let status = store.retention_status().unwrap();
    assert_eq!(status.record_count, 3);
    assert_eq!(status.oldest_recorded_at, Some(now()));
    assert_eq!(status.head_hash, store.checkpoint().unwrap().head_hash);
    assert!(status.estimated_bytes > 0);

    let relaxed = AuditRetentionPolicy::default();
    assert!(!retention_report(&store, &relaxed, now()).unwrap().exceeded);

    let by_count = AuditRetentionPolicy::new(2, TimeDelta::days(90)).unwrap();
    assert!(retention_report(&store, &by_count, now()).unwrap().exceeded);

    let by_age = AuditRetentionPolicy::new(100, TimeDelta::days(90)).unwrap();
    assert!(
        retention_report(&store, &by_age, now() + TimeDelta::days(91))
            .unwrap()
            .exceeded
    );
    assert_eq!(store.retention_status().unwrap().record_count, 3);
}

#[test]
fn export_is_agent_scoped_and_carries_the_chain_attestation() {
    let database = Database::new();
    let clock = Clock::new();
    let store = open(&database, &clock);
    let agent = did("did:web:agent.example");
    let other = did("did:web:other.example");
    store.append(draft(&agent, 1)).unwrap();
    store.append(draft(&agent, 2)).unwrap();
    store.append(approval_draft(&agent, 3)).unwrap();
    store.append(draft(&other, 4)).unwrap();

    let document = export_audit(&store, &agent, now()).unwrap();
    assert_eq!(document.schema_version, 1);
    assert_eq!(document.agent_did, agent);
    assert_eq!(document.records.len(), 3);
    assert!(document
        .records
        .iter()
        .all(|record| record.event.subject.agent_did == agent));
    assert_eq!(document.chain.checkpoint.record_count, 4);
    assert_eq!(document.chain.verification.record_count, 4);
    assert_eq!(
        document.chain.verification.head_hash,
        document.chain.checkpoint.head_hash
    );

    let encoded = serde_json::to_string(&document).unwrap();
    assert!(!encoded.contains(other.as_str()));
    assert!(!encoded.contains("sk-secret"));
    assert!(!encoded.contains("authorization"));
    for key in [
        "schema_version",
        "agent_did",
        "generated_at",
        "records",
        "chain",
    ] {
        assert!(encoded.contains(key), "{key}");
    }
    for key in ["version", "seq", "event", "previous_hash", "hash"] {
        assert!(encoded.contains(key), "{key}");
    }
}

#[test]
fn export_refuses_a_tampered_chain_without_producing_a_document() {
    let database = Database::new();
    let clock = Clock::new();
    let store = open(&database, &clock);
    let agent = did("did:web:agent.example");
    for request in 1..=4 {
        store.append(draft(&agent, request)).unwrap();
    }

    let connection = Connection::open(database.path()).unwrap();
    connection
        .execute_batch(
            "DROP TRIGGER audit_record_append_only_update;
             DROP TRIGGER audit_record_append_only_delete;",
        )
        .unwrap();
    let replacement = serde_json::to_vec(
        &AuditEvent::new(
            Uuid::from_u128(500),
            now(),
            AuditSubject {
                owner: UserId::from(Uuid::from_u128(1)),
                agent_did: agent.clone(),
                device: None,
                task: None,
            },
            AuditCorrelation::default(),
            AuditEventBody::ExecutionOutcome {
                outcome: AuditExecutionOutcome::Succeeded,
                code: AuditCode::new("completed").unwrap(),
            },
        )
        .unwrap(),
    )
    .unwrap();
    connection
        .execute(
            "UPDATE audit_record SET event_json = ?1 WHERE seq = 2",
            [replacement],
        )
        .unwrap();
    drop(connection);

    let result = export_audit(&store, &agent, now());
    assert!(matches!(
        result,
        Err(agent_app::audit_maintenance::AuditMaintenanceError::Store(
            AuditStoreError::Integrity(AuditIntegrity::HashMismatch { seq: 2 })
        ))
    ));
    assert!(store.query(&AuditQuery::new(agent, 10).unwrap()).is_err());
}

#[test]
fn erase_clears_the_whole_chain_and_restarts_at_genesis() {
    let database = Database::new();
    let clock = Clock::new();
    let store = open(&database, &clock);
    let agent = did("did:web:agent.example");
    let other = did("did:web:other.example");
    store.append(draft(&agent, 1)).unwrap();
    store.append(draft(&other, 2)).unwrap();

    erase_audit(&store).unwrap();
    let status = store.retention_status().unwrap();
    assert_eq!(status.record_count, 0);
    assert_eq!(status.head_hash, GENESIS_PREVIOUS_HASH);
    assert_eq!(status.oldest_recorded_at, None);
    let verified = store.verify(None).unwrap();
    assert_eq!(verified.record_count, 0);
    assert_eq!(verified.head_hash, GENESIS_PREVIOUS_HASH);

    // 新链从序号 1 重新开始，旧的证据已不可恢复。
    let record = store.append(draft(&agent, 3)).unwrap();
    assert_eq!(record.seq, 1);
    assert_eq!(record.previous_hash, GENESIS_PREVIOUS_HASH);

    // 清除后追加保护仍在生效（有记录时才触发 UPDATE 触发器）。
    let connection = Connection::open(database.path()).unwrap();
    assert!(connection
        .execute("UPDATE audit_record SET kind = 'x' WHERE seq = 1", [])
        .is_err());
    drop(connection);
    let empty = export_audit(&store, &other, now()).unwrap();
    assert!(empty.records.is_empty());
    assert_eq!(empty.chain.checkpoint.record_count, 1);
}

#[test]
fn export_rejects_an_invalid_agent_scope_after_erase() {
    let database = Database::new();
    let clock = Clock::new();
    let store = open(&database, &clock);
    erase_audit(&store).unwrap();
    let agent = did("did:web:agent.example");
    let document = export_audit(&store, &agent, now()).unwrap();
    assert!(document.records.is_empty());
    assert_eq!(document.chain.checkpoint.record_count, 0);
    assert_eq!(document.chain.checkpoint.head_hash, GENESIS_PREVIOUS_HASH);
    assert_eq!(
        document.chain.verification.checkpoint,
        agent_core::audit::AuditCheckpointStatus::NotProvided
    );
}

#[test]
fn default_retention_policy_matches_the_documented_choice() {
    let policy = AuditRetentionPolicy::default();
    assert_eq!(policy.max_records, 100_000);
    assert_eq!(policy.max_age, TimeDelta::days(90));
    assert!(AuditRetentionPolicy::new(0, TimeDelta::days(1)).is_err());
    assert!(AuditRetentionPolicy::new(1, TimeDelta::zero()).is_err());
}
