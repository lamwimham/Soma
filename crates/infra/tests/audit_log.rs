use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use agent_core::audit::{
    AuditApprovalOutcome, AuditCheckpoint, AuditCheckpointStatus, AuditCode, AuditCorrelation,
    AuditCredentialOutcome, AuditEvent, AuditEventBody, AuditEventDraft, AuditExecutionOutcome,
    AuditHookHandlerKind, AuditIntegrity, AuditQuery, AuditRecord, AuditSink, AuditStore,
    AuditStoreError, AuditSubject, GENESIS_PREVIOUS_HASH,
};
use agent_core::hook::{HookOutcome as HookRunOutcome, HookPoint};
use agent_core::identity::{AgentDid, ConversationId, DeviceId, ExecutionId, TaskId, UserId};
use agent_core::security::grants::GrantId;
use agent_core::security::{ActionId, PolicyDecision, PolicyReason};
use agent_infra::audit::SqliteAuditLog;
use chrono::{DateTime, Utc};
use rusqlite::Connection;
use uuid::Uuid;

const NOW_MICROS: i64 = 1_800_000_000_000_000;

struct Database(PathBuf);

impl Database {
    fn new() -> Self {
        let directory = std::env::temp_dir().join(format!("soma-audit-{}", Uuid::new_v4()));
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
        Arc::new(Self(AtomicI64::new(NOW_MICROS)))
    }

    fn now(&self) -> Option<DateTime<Utc>> {
        let micros = self.0.load(Ordering::SeqCst);
        if micros < 0 {
            None
        } else {
            DateTime::from_timestamp_micros(micros)
        }
    }

    fn disable(&self) {
        self.0.store(-1, Ordering::SeqCst);
    }
}

type Store = SqliteAuditLog<Box<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync>>;

fn try_open(database: &Database, clock: &Arc<Clock>) -> Result<Store, AuditStoreError> {
    let clock = Arc::clone(clock);
    let clock: Box<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync> = Box::new(move || clock.now());
    SqliteAuditLog::open(&database.path(), clock)
}

fn open(database: &Database, clock: &Arc<Clock>) -> Store {
    try_open(database, clock).expect("open audit store")
}

fn did(value: &str) -> AgentDid {
    AgentDid::try_from(value.to_owned()).unwrap()
}

fn agent() -> AgentDid {
    did("did:web:agent.example")
}

fn subject_for(agent_did: &AgentDid) -> AuditSubject {
    AuditSubject {
        owner: UserId::from(Uuid::from_u128(1)),
        agent_did: agent_did.clone(),
        device: Some(DeviceId::from(Uuid::from_u128(2))),
        task: Some(TaskId::from(Uuid::from_u128(3))),
    }
}

fn correlation(request_id: Uuid) -> AuditCorrelation {
    AuditCorrelation {
        request_id: Some(request_id),
        attempt_id: Some(Uuid::from_u128(11)),
        execution_id: Some(ExecutionId::from(Uuid::from_u128(12))),
        conversation_id: Some(ConversationId::from(Uuid::from_u128(13))),
        action_id: Some(ActionId::try_from("model.invoke".to_owned()).unwrap()),
        action_binding_sha256: Some("a".repeat(64)),
    }
}

fn draft(agent_did: &AgentDid, request_id: Uuid, body: AuditEventBody) -> AuditEventDraft {
    AuditEventDraft {
        subject: subject_for(agent_did),
        correlation: correlation(request_id),
        body,
    }
}

fn policy_decision() -> AuditEventBody {
    AuditEventBody::PolicyDecision {
        decision: PolicyDecision::RequireApproval,
        reason: PolicyReason::ApprovalRequiredByPolicy,
        policy_revision: NonZeroU64::new(7).unwrap(),
    }
}

fn approval_outcome() -> AuditEventBody {
    AuditEventBody::ApprovalOutcome {
        outcome: AuditApprovalOutcome::Approved,
        evidence_id: Some(Uuid::from_u128(21)),
        expires_at: Some(DateTime::from_timestamp(NOW_MICROS / 1_000, 0).unwrap()),
        max_uses: Some(1),
    }
}

fn grant_issued() -> AuditEventBody {
    AuditEventBody::GrantIssued {
        grant_id: GrantId::from(Uuid::from_u128(31)),
        evidence_id: Uuid::from_u128(21),
        expires_at: DateTime::from_timestamp(NOW_MICROS / 1_000, 0).unwrap(),
        max_uses: 1,
    }
}

fn execution_outcome() -> AuditEventBody {
    AuditEventBody::ExecutionOutcome {
        outcome: AuditExecutionOutcome::Succeeded,
        code: AuditCode::new("completed").unwrap(),
    }
}

#[test]
fn appends_events_and_links_the_chain() {
    let database = Database::new();
    let clock = Clock::new();
    let store = open(&database, &clock);
    let requests = [
        Uuid::from_u128(101),
        Uuid::from_u128(102),
        Uuid::from_u128(103),
        Uuid::from_u128(104),
        Uuid::from_u128(105),
    ];
    let bodies = [
        policy_decision(),
        approval_outcome(),
        grant_issued(),
        AuditEventBody::GrantUsed {
            grant_id: GrantId::from(Uuid::from_u128(31)),
            use_number: 1,
        },
        execution_outcome(),
    ];

    let mut records = Vec::new();
    for (request, body) in requests.into_iter().zip(bodies) {
        records.push(store.append(draft(&agent(), request, body)).unwrap());
    }

    assert_eq!(
        records.iter().map(|record| record.seq).collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5]
    );
    assert_eq!(records[0].previous_hash, GENESIS_PREVIOUS_HASH);
    for pair in records.windows(2) {
        assert_eq!(pair[1].previous_hash, pair[0].hash);
    }
    assert!(records.iter().all(AuditRecord::hash_matches));

    let verification = store.verify(None).unwrap();
    assert_eq!(verification.record_count, 5);
    assert_eq!(verification.head_hash, records[4].hash);
    assert_eq!(verification.checkpoint, AuditCheckpointStatus::NotProvided);

    let checkpoint = store.checkpoint().unwrap();
    assert_eq!(checkpoint.record_count, 5);
    assert_eq!(checkpoint.head_hash, records[4].hash);
    assert_eq!(
        store.verify(Some(&checkpoint)).unwrap().checkpoint,
        AuditCheckpointStatus::Matched
    );
}

#[test]
fn concurrent_writers_keep_one_contiguous_chain() {
    let database = Database::new();
    let clock = Clock::new();
    let store = Arc::new(open(&database, &clock));

    let writers = 8usize;
    let per_writer = 25usize;
    let mut handles = Vec::new();
    for writer in 0..writers {
        let store = Arc::clone(&store);
        handles.push(std::thread::spawn(move || {
            for index in 0..per_writer {
                let request = Uuid::from_u128((writer * per_writer + index) as u128 + 1);
                store
                    .append(draft(&agent(), request, execution_outcome()))
                    .expect("concurrent append");
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }

    let verification = store.verify(None).unwrap();
    assert_eq!(verification.record_count, (writers * per_writer) as u64);

    let first_page = AuditQuery::new(agent(), 100).unwrap();
    let page = store.query(&first_page).unwrap();
    assert_eq!(page.len(), 100);
    assert_eq!(page[0].seq, 1);
    assert_eq!(
        page.iter().map(|record| record.seq).collect::<Vec<_>>(),
        (1..=100).collect::<Vec<_>>()
    );
    let second_page = AuditQuery::new(agent(), 100).unwrap().after_seq(100);
    let page = store.query(&second_page).unwrap();
    assert_eq!(page.len(), 100);
    assert_eq!(page[0].seq, 101);
    assert_eq!(page[99].seq, 200);
}

#[test]
fn reopens_after_restart_and_verifies_the_trusted_checkpoint() {
    let database = Database::new();
    let clock = Clock::new();
    let checkpoint;
    {
        let store = open(&database, &clock);
        store
            .append(draft(&agent(), Uuid::from_u128(1), policy_decision()))
            .unwrap();
        store
            .append(draft(&agent(), Uuid::from_u128(2), execution_outcome()))
            .unwrap();
        checkpoint = store.checkpoint().unwrap();
    }

    let reopened = open(&database, &clock);
    let verification = reopened.verify(Some(&checkpoint)).unwrap();
    assert_eq!(verification.record_count, 2);
    assert_eq!(verification.head_hash, checkpoint.head_hash);
    assert_eq!(verification.checkpoint, AuditCheckpointStatus::Matched);
    let records = reopened
        .query(&AuditQuery::new(agent(), 10).unwrap())
        .unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[1].event.body.kind(), "execution_outcome");
}

#[test]
fn queries_are_agent_scoped_and_support_correlation_filters() {
    let database = Database::new();
    let clock = Clock::new();
    let store = open(&database, &clock);
    let other = did("did:web:other.example");
    let request = Uuid::from_u128(41);
    store
        .append(draft(&agent(), request, policy_decision()))
        .unwrap();
    store
        .append(draft(&agent(), Uuid::from_u128(42), execution_outcome()))
        .unwrap();
    store
        .append(draft(&other, Uuid::from_u128(43), policy_decision()))
        .unwrap();

    let own = store.query(&AuditQuery::new(agent(), 10).unwrap()).unwrap();
    assert_eq!(own.len(), 2);
    assert!(own
        .iter()
        .all(|record| record.event.subject.agent_did == agent()));

    let by_request = store
        .query(&AuditQuery::new(agent(), 10).unwrap().for_request(request))
        .unwrap();
    assert_eq!(by_request.len(), 1);
    assert_eq!(by_request[0].event.correlation.request_id, Some(request));

    let by_execution = store
        .query(
            &AuditQuery::new(agent(), 10)
                .unwrap()
                .for_execution(ExecutionId::from(Uuid::from_u128(12))),
        )
        .unwrap();
    assert_eq!(by_execution.len(), 2);

    let by_action = store
        .query(
            &AuditQuery::new(agent(), 10)
                .unwrap()
                .for_action(ActionId::try_from("model.invoke".to_owned()).unwrap()),
        )
        .unwrap();
    assert_eq!(by_action.len(), 2);

    let other_records = store.query(&AuditQuery::new(other, 10).unwrap()).unwrap();
    assert_eq!(other_records.len(), 1);
    assert_eq!(other_records[0].seq, 3);

    let invalid = AuditQuery {
        agent_did: agent(),
        after_seq: None,
        limit: 0,
        request_id: None,
        execution_id: None,
        action_id: None,
    };
    assert_eq!(store.query(&invalid), Err(AuditStoreError::InvalidQuery));
}

fn six_records(store: &Store) {
    for index in 1..=6u128 {
        store
            .append(draft(&agent(), Uuid::from_u128(index), execution_outcome()))
            .unwrap();
    }
}

fn raw_connection(database: &Database) -> Connection {
    Connection::open(database.path()).unwrap()
}

fn drop_triggers(connection: &Connection) {
    connection
        .execute_batch(
            "DROP TRIGGER audit_record_append_only_update;
             DROP TRIGGER audit_record_append_only_delete;",
        )
        .unwrap();
}

#[test]
fn detects_modified_removed_inserted_and_reordered_records() {
    // 修改记录内容。
    let database = Database::new();
    let clock = Clock::new();
    let store = open(&database, &clock);
    six_records(&store);
    let connection = raw_connection(&database);
    drop_triggers(&connection);
    let replacement = serde_json::to_vec(
        &AuditEvent::new(
            Uuid::from_u128(900),
            DateTime::from_timestamp(NOW_MICROS / 1_000, 0).unwrap(),
            subject_for(&agent()),
            AuditCorrelation::default(),
            execution_outcome(),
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
    assert_eq!(
        store.verify(None),
        Err(AuditStoreError::Integrity(AuditIntegrity::HashMismatch {
            seq: 2
        }))
    );
    assert!(
        try_open(&database, &clock).is_err(),
        "restart check must fail"
    );

    // 删除中间记录。
    let database = Database::new();
    let store = open(&database, &clock);
    six_records(&store);
    let connection = raw_connection(&database);
    drop_triggers(&connection);
    connection
        .execute("DELETE FROM audit_record WHERE seq = 3", [])
        .unwrap();
    drop(connection);
    assert_eq!(
        store.verify(None),
        Err(AuditStoreError::Integrity(AuditIntegrity::SequenceGap {
            expected: 3,
            found: 4
        }))
    );

    // 插入伪造记录。
    let database = Database::new();
    let store = open(&database, &clock);
    six_records(&store);
    let head = store.checkpoint().unwrap();
    let connection = raw_connection(&database);
    drop_triggers(&connection);
    connection
        .execute(
            "INSERT INTO audit_record
             (seq, version, event_id, agent_did, kind, recorded_at_micros, event_json, previous_hash, hash)
             VALUES (7, 1, ?1, ?2, 'execution_outcome', ?3, ?4, ?5, ?6)",
            rusqlite::params![
                Uuid::from_u128(901).to_string(),
                agent().as_str(),
                NOW_MICROS,
                b"{}".to_vec(),
                head.head_hash,
                "f".repeat(64),
            ],
        )
        .unwrap();
    drop(connection);
    // 伪造的记录不是合法事件，读取时按畸形记录拒绝，同样阻止链继续。
    assert_eq!(
        store.verify(None),
        Err(AuditStoreError::Integrity(AuditIntegrity::Malformed {
            seq: 7
        }))
    );

    // 交换最后两条记录的序号。
    let database = Database::new();
    let store = open(&database, &clock);
    six_records(&store);
    let connection = raw_connection(&database);
    drop_triggers(&connection);
    // UNIQUE(seq) 阻止原地交换，用临时序号分三步完成乱序。
    connection
        .execute_batch(
            "UPDATE audit_record SET seq = 100 WHERE seq = 5;
             UPDATE audit_record SET seq = 5 WHERE seq = 6;
             UPDATE audit_record SET seq = 6 WHERE seq = 100;",
        )
        .unwrap();
    drop(connection);
    assert_eq!(
        store.verify(None),
        Err(AuditStoreError::Integrity(AuditIntegrity::BrokenLink {
            seq: 5
        }))
    );
}

#[test]
fn detects_truncation_against_a_trusted_checkpoint() {
    let database = Database::new();
    let clock = Clock::new();
    let store = open(&database, &clock);
    six_records(&store);
    let checkpoint = store.checkpoint().unwrap();
    assert_eq!(checkpoint.record_count, 6);

    let connection = raw_connection(&database);
    drop_triggers(&connection);
    connection
        .execute("DELETE FROM audit_record WHERE seq = 6", [])
        .unwrap();
    drop(connection);

    assert_eq!(
        store.verify(Some(&checkpoint)),
        Err(AuditStoreError::Integrity(AuditIntegrity::Truncated {
            expected: 6,
            found: 5
        }))
    );

    // 没有检查点时，删除尾部记录只能表现为链变短，无法证明发生过删除。
    assert_eq!(store.verify(None).unwrap().record_count, 5);

    let wrong_head = AuditCheckpoint::new(6, "b".repeat(64)).unwrap();
    let database = Database::new();
    let store = open(&database, &clock);
    six_records(&store);
    assert_eq!(
        store.verify(Some(&wrong_head)),
        Err(AuditStoreError::Integrity(
            AuditIntegrity::CheckpointHeadMismatch
        ))
    );
}

#[test]
fn failed_appends_leave_the_head_unchanged() {
    let database = Database::new();
    let clock = Clock::new();
    let store = open(&database, &clock);
    store
        .append(draft(&agent(), Uuid::from_u128(1), policy_decision()))
        .unwrap();
    let checkpoint = store.checkpoint().unwrap();

    clock.disable();
    assert_eq!(
        store.append(draft(&agent(), Uuid::from_u128(2), execution_outcome())),
        Err(AuditStoreError::ClockUnavailable)
    );
    assert_eq!(store.checkpoint().unwrap(), checkpoint);
    assert_eq!(store.verify(None).unwrap().record_count, 1);
}

#[test]
fn append_only_triggers_reject_updates_and_deletes() {
    let database = Database::new();
    let clock = Clock::new();
    let store = open(&database, &clock);
    six_records(&store);
    let checkpoint = store.checkpoint().unwrap();

    let connection = raw_connection(&database);
    assert!(connection
        .execute(
            "UPDATE audit_record SET kind = 'tampered' WHERE seq = 1",
            []
        )
        .is_err());
    assert!(connection
        .execute("DELETE FROM audit_record WHERE seq = 1", [])
        .is_err());
    drop(connection);

    assert_eq!(store.checkpoint().unwrap(), checkpoint);
    store.verify(None).unwrap();
}

#[test]
fn records_and_errors_exclude_sensitive_payloads() {
    let database = Database::new();
    let clock = Clock::new();
    let store = open(&database, &clock);
    store
        .append(AuditEventDraft {
            subject: subject_for(&agent()),
            correlation: AuditCorrelation {
                request_id: Some(Uuid::from_u128(1)),
                ..AuditCorrelation::default()
            },
            body: AuditEventBody::CredentialOutcome {
                outcome: AuditCredentialOutcome::Resolved,
                credential_id: Some(Uuid::from_u128(2)),
            },
        })
        .unwrap();
    store
        .append(draft(&agent(), Uuid::from_u128(3), execution_outcome()))
        .unwrap();

    let encoded =
        serde_json::to_string(&store.query(&AuditQuery::new(agent(), 10).unwrap()).unwrap())
            .unwrap();
    for forbidden in ["sk-secret", "authorization", "prompt", "password"] {
        assert!(!encoded.contains(forbidden), "{forbidden}");
    }
    for key in ["event_id", "recorded_at", "subject", "correlation", "body"] {
        assert!(encoded.contains(key), "{key}");
    }

    let error = AuditStoreError::Integrity(AuditIntegrity::BrokenLink { seq: 2 });
    for rendered in [format!("{error}"), format!("{error:?}")] {
        assert!(!rendered.contains("sk-secret"));
        assert!(!rendered.contains("authorization"));
    }
}

#[test]
fn rejects_unknown_schema_versions() {
    let database = Database::new();
    let connection = Connection::open(database.path()).unwrap();
    connection.pragma_update(None, "user_version", 9).unwrap();
    drop(connection);

    let clock = Clock::new();
    let clock_for_store: Arc<Clock> = Arc::clone(&clock);
    assert!(matches!(
        SqliteAuditLog::open(&database.path(), move || clock_for_store.now()),
        Err(AuditStoreError::Unavailable)
    ));
}

#[test]
fn empty_log_verifies_against_the_genesis_checkpoint() {
    let database = Database::new();
    let clock = Clock::new();
    let store = open(&database, &clock);
    assert_eq!(
        store.checkpoint().unwrap(),
        AuditCheckpoint {
            record_count: 0,
            head_hash: GENESIS_PREVIOUS_HASH.to_owned(),
        }
    );
    let checkpoint = AuditCheckpoint::new(0, GENESIS_PREVIOUS_HASH).unwrap();
    let verification = store.verify(Some(&checkpoint)).unwrap();
    assert_eq!(verification.record_count, 0);
    assert_eq!(verification.head_hash, GENESIS_PREVIOUS_HASH);
    assert_eq!(verification.checkpoint, AuditCheckpointStatus::Matched);
    assert!(Path::new(&database.path()).exists());
}

#[test]
fn reads_records_with_hook_outcome_events_beside_older_kinds() {
    // 审计表以 TEXT 保存 kind；新增 hook_outcome 不需要迁移，旧记录与新记录重开后都能读取。
    let database = Database::new();
    let clock = Clock::new();
    let agent_did = agent();
    let request = Uuid::from_u128(201);
    {
        let store = open(&database, &clock);
        store
            .append(draft(&agent_did, request, policy_decision()))
            .unwrap();
        store
            .append(draft(
                &agent_did,
                request,
                AuditEventBody::HookOutcome {
                    event: HookPoint::PreToolUse,
                    handler: AuditHookHandlerKind::Command,
                    outcome: HookRunOutcome::Denied,
                    code: AuditCode::new("hook_denied").unwrap(),
                    duration_ms: 12,
                    destination: None,
                },
            ))
            .unwrap();
    }

    let connection = raw_connection(&database);
    let stored_kinds: Vec<String> = connection
        .prepare("SELECT kind FROM audit_record ORDER BY seq")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(stored_kinds, vec!["policy_decision", "hook_outcome"]);
    drop(connection);

    let store = open(&database, &clock);
    let records = store
        .query(&AuditQuery::new(agent_did, 10).unwrap())
        .unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].event.body.kind(), "policy_decision");
    assert_eq!(records[1].event.body.kind(), "hook_outcome");
    assert!(matches!(
        &records[1].event.body,
        AuditEventBody::HookOutcome {
            event: HookPoint::PreToolUse,
            handler: AuditHookHandlerKind::Command,
            outcome: HookRunOutcome::Denied,
            code,
            duration_ms: 12,
            destination: None,
        } if code.as_str() == "hook_denied"
    ));
    assert!(records.iter().all(AuditRecord::hash_matches));
    assert_eq!(store.verify(None).unwrap().record_count, 2);
}
