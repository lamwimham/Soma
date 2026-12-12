use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Barrier;

use agent_core::identity::AgentDid;
use agent_core::security::approval::{ApprovalChallenge, ApprovalVerifier, VerificationFailure};
use agent_core::security::grants::{GrantAccess, GrantError, GrantId, GrantIssuance, GrantStore};
use agent_core::security::policy::{LocalPolicy, PolicyEvaluation, SubjectTrust, VerifiedPlugin};
use agent_core::security::{
    ActionContext, ActionDestination, ActionFacts, ActionId, ActionPlugin, ActionResource,
    ActionTarget, DataScope, HttpsEndpoint, PreparedAction,
};
use agent_infra::grants::SqliteGrantStore;
use agent_plugin_sdk::manifest::PluginManifest;
use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::Connection;
use serde_json::json;
use uuid::Uuid;

const NOW: i64 = 1_800_000_000;
const VALID_SECONDS: i64 = 60;
const DEVICE: Uuid = Uuid::from_u128(2);
const REVISION: u64 = 7;

struct Database(PathBuf);

impl Database {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("soma-grants-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> PathBuf {
        self.0.join("grants.sqlite")
    }

    fn open<'a>(
        &self,
        clock: &'a AtomicI64,
    ) -> SqliteGrantStore<impl Fn() -> Option<DateTime<Utc>> + Send + Sync + 'a> {
        SqliteGrantStore::open(&self.path(), || time(clock.load(Ordering::Relaxed))).unwrap()
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct FakeVerifier;

#[async_trait]
impl ApprovalVerifier for FakeVerifier {
    async fn verify(
        &self,
        challenge: &ApprovalChallenge<'_>,
        evidence: &[u8],
    ) -> Result<Uuid, VerificationFailure> {
        if challenge.signing_bytes().unwrap() != evidence {
            return Err(VerificationFailure::InvalidEvidence);
        }
        Ok(Uuid::new_v4())
    }
}

fn time(seconds: i64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp(seconds, 0)
}

fn action(attempt: u128, revision: u64, artifact: Option<ActionPlugin>) -> PreparedAction {
    let did = AgentDid::try_from("did:web:agent.example".to_owned()).unwrap();
    let id = if artifact.is_some() {
        "wasm.network_outbound"
    } else {
        "model.invoke"
    };
    PreparedAction::new(
        ActionFacts {
            action_id: ActionId::try_from(id.to_owned()).unwrap(),
            context: ActionContext {
                owner: Uuid::from_u128(1).into(),
                agent_did: did.clone(),
                device: DEVICE.into(),
                task: Uuid::from_u128(3).into(),
                request_id: Uuid::from_u128(4),
                attempt_id: Uuid::from_u128(attempt),
            },
            target: ActionTarget {
                resource: ActionResource::new(did, "conversation/one".to_owned()).unwrap(),
                data_scope: DataScope::Public,
                destination: ActionDestination::Https(
                    HttpsEndpoint::try_from("https://api.example.test/run").unwrap(),
                ),
                plugin: artifact,
            },
            policy_revision: revision.try_into().unwrap(),
        },
        json!({"message":"private test parameter"}),
    )
    .unwrap()
}

fn policy(action: &PreparedAction) -> PolicyEvaluation {
    let plugin = action.facts().target.plugin.as_ref();
    let manifest: PluginManifest = serde_json::from_value(json!({
        "id":"example/wasm", "version":"1.0.0", "name":"Example",
        "runtime":{"type":"wasm","module_path":"fixture.wasm"}, "capabilities":["network_outbound"]
    }))
    .unwrap();
    let policy = json!({
        "schema_version": 1, "revision": action.facts().policy_revision,
        "rules": [{
            "action_id": action.facts().action_id, "max_data_scope": "public",
            "destination": "https://api.example.test/run", "plugin": plugin
        }],
    })
    .to_string();
    LocalPolicy::load(Some(&policy)).evaluate(
        action,
        SubjectTrust::Verified,
        plugin.map(|artifact| VerifiedPlugin {
            artifact,
            manifest: &manifest,
        }),
    )
}

async fn issuance(action: &PreparedAction) -> GrantIssuance<'_> {
    let policy = policy(action);
    let challenge = ApprovalChallenge::new(
        action,
        &policy,
        time(NOW).unwrap(),
        TimeDelta::seconds(VALID_SECONDS),
    )
    .unwrap();
    let proof = challenge.signing_bytes().unwrap();
    let verified = challenge
        .verify(action, &policy, &proof, &FakeVerifier, || time(NOW))
        .await
        .unwrap();
    GrantIssuance::new(GrantAccess::new(action, &policy).unwrap(), verified).unwrap()
}

#[tokio::test]
async fn concurrent_connections_finalize_at_most_one_issue_and_one_consume() {
    let db = Database::new();
    let clock = AtomicI64::new(NOW);
    let store = db.open(&clock);
    let other = db.open(&clock);
    store.activate_policy(REVISION.try_into().unwrap()).unwrap();
    let action = action(5, REVISION, None);
    let issuance = issuance(&action).await;
    let start = Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            start.wait();
            store.issue(&issuance)
        });
        start.wait();
        [other.issue(&issuance), first.join().unwrap()]
    });
    let grant = results
        .iter()
        .find_map(|result| result.as_ref().ok())
        .copied()
        .unwrap();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert!(results.contains(&Err(GrantError::AlreadyIssued)));

    let access = issuance.access();
    let results = std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            start.wait();
            store.consume(grant, access)
        });
        start.wait();
        [other.consume(grant, access), first.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert!(results.contains(&Err(GrantError::Exhausted)));
    drop(store);
    drop(other);
    let reopened = db.open(&clock);
    assert_eq!(reopened.consume(grant, access), Err(GrantError::Exhausted));
    let stored: (String, String, i64) = Connection::open(db.path())
        .unwrap()
        .query_row(
            "SELECT binding_sha256, consumed_attempt_id, consumed_at_micros FROM permission_grants",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        stored,
        (
            action.binding().sha256().to_owned(),
            Uuid::from_u128(5).to_string(),
            NOW * 1_000_000
        )
    );
}

#[tokio::test]
async fn bounded_grants_allow_at_most_the_issued_number_of_consumptions() {
    let db = Database::new();
    let clock = AtomicI64::new(NOW);
    let store = db.open(&clock);
    store.activate_policy(REVISION.try_into().unwrap()).unwrap();
    let action = action(5, REVISION, None);
    let policy = policy(&action);
    let challenge = ApprovalChallenge::new_with_uses(
        &action,
        &policy,
        time(NOW).unwrap(),
        TimeDelta::seconds(VALID_SECONDS),
        3,
    )
    .unwrap();
    let proof = challenge.signing_bytes().unwrap();
    let verified = challenge
        .verify(&action, &policy, &proof, &FakeVerifier, || time(NOW))
        .await
        .unwrap();
    let issuance =
        GrantIssuance::new(GrantAccess::new(&action, &policy).unwrap(), verified).unwrap();
    let grant = store.issue(&issuance).unwrap();
    let consumers = (0..8).map(|_| db.open(&clock)).collect::<Vec<_>>();
    let start = Barrier::new(consumers.len());
    let results = std::thread::scope(|scope| {
        let workers = consumers
            .iter()
            .map(|consumer| {
                scope.spawn(|| {
                    start.wait();
                    consumer.consume(grant, issuance.access())
                })
            })
            .collect::<Vec<_>>();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 3);
    assert_eq!(
        results
            .iter()
            .filter(|result| **result == Err(GrantError::Exhausted))
            .count(),
        5
    );
    let consumed: (i64, i64) = Connection::open(db.path())
        .unwrap()
        .query_row(
            "SELECT remaining_uses, max_uses FROM permission_grants",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(consumed, (0, 3));
    let rows: i64 = Connection::open(db.path())
        .unwrap()
        .query_row(
            "SELECT count(*) FROM grant_consumptions WHERE attempt_id = ?",
            [Uuid::from_u128(5).to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 3);
}

#[tokio::test]
async fn restart_preserves_grant_device_and_artifact_revocation() {
    let db = Database::new();
    let clock = AtomicI64::new(NOW);
    let store = db.open(&clock);
    store.activate_policy(REVISION.try_into().unwrap()).unwrap();
    let first = action(5, REVISION, None);
    let first = issuance(&first).await;
    let revoked = store.issue(&first).unwrap();
    store.revoke_grant(revoked).unwrap();
    let artifact = ActionPlugin::new("example/wasm".to_owned(), &"a".repeat(64)).unwrap();
    let second = action(6, REVISION, Some(artifact.clone()));
    let second = issuance(&second).await;
    let plugin_grant = store.issue(&second).unwrap();
    store.revoke_artifact(&artifact).unwrap();
    drop(store);

    let store = db.open(&clock);
    assert_eq!(
        store.consume(revoked, first.access()),
        Err(GrantError::Revoked)
    );
    assert_eq!(
        store.consume(plugin_grant, second.access()),
        Err(GrantError::Revoked)
    );
    assert_eq!(store.issue(&second), Err(GrantError::Revoked));
    let third = action(7, REVISION, None);
    let third = issuance(&third).await;
    let device_grant = store.issue(&third).unwrap();
    store.revoke_device(DEVICE.into()).unwrap();
    drop(store);

    let store = db.open(&clock);
    assert_eq!(
        store.consume(device_grant, third.access()),
        Err(GrantError::Revoked)
    );
    assert_eq!(store.issue(&third), Err(GrantError::Revoked));
}

#[tokio::test]
async fn scope_expiry_clock_and_revision_deny_without_restoring_permission() {
    let db = Database::new();
    let clock = AtomicI64::new(NOW);
    let store = db.open(&clock);
    let first = action(5, REVISION, None);
    let input = issuance(&first).await;
    assert_eq!(store.issue(&input), Err(GrantError::StalePolicy));
    store.activate_policy(REVISION.try_into().unwrap()).unwrap();
    let grant = store.issue(&input).unwrap();
    let same_attempt = issuance(&first).await;
    assert_ne!(same_attempt.nonce(), input.nonce());
    assert_eq!(store.issue(&same_attempt), Err(GrantError::AlreadyIssued));
    let changed = action(6, REVISION, None);
    let changed = issuance(&changed).await;
    assert_eq!(
        store.consume(grant, changed.access()),
        Err(GrantError::ScopeMismatch)
    );
    assert_eq!(
        store.consume(GrantId::from(Uuid::nil()), input.access()),
        Err(GrantError::GrantNotFound)
    );
    clock.store(NOW + VALID_SECONDS, Ordering::Relaxed);
    assert_eq!(
        store.consume(grant, input.access()),
        Err(GrantError::Expired)
    );
    drop(store);

    clock.store(NOW, Ordering::Relaxed);
    let store = db.open(&clock);
    assert_eq!(
        store.consume(grant, input.access()),
        Err(GrantError::ClockUnavailable)
    );
    clock.store(i64::MAX, Ordering::Relaxed);
    assert_eq!(
        store.consume(grant, input.access()),
        Err(GrantError::ClockUnavailable)
    );
    clock.store(NOW + VALID_SECONDS, Ordering::Relaxed);
    store
        .activate_policy((REVISION + 1).try_into().unwrap())
        .unwrap();
    assert_eq!(
        store.activate_policy(REVISION.try_into().unwrap()),
        Err(GrantError::StalePolicy)
    );
    assert_eq!(
        store.consume(grant, input.access()),
        Err(GrantError::StalePolicy)
    );
}

#[tokio::test]
async fn storage_failure_rolls_back_and_a_successful_consume_cannot_be_retried() {
    let db = Database::new();
    let clock = AtomicI64::new(NOW);
    let store = db.open(&clock);
    store.activate_policy(REVISION.try_into().unwrap()).unwrap();
    let connection = Connection::open(db.path()).unwrap();
    let action = action(5, REVISION, None);
    let input = issuance(&action).await;
    connection
        .execute_batch(
            "CREATE TRIGGER fail_issue AFTER INSERT ON permission_grants
         BEGIN SELECT RAISE(FAIL, 'injected issue failure'); END;",
        )
        .unwrap();
    assert_eq!(store.issue(&input), Err(GrantError::StorageUnavailable));
    let count: i64 = connection
        .query_row("SELECT count(*) FROM permission_grants", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 0);
    connection
        .execute_batch("DROP TRIGGER fail_issue;")
        .unwrap();
    let grant = store.issue(&input).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER fail_consume AFTER UPDATE OF remaining_uses ON permission_grants
         BEGIN SELECT RAISE(FAIL, 'injected consume failure'); END;",
        )
        .unwrap();
    assert_eq!(
        store.consume(grant, input.access()),
        Err(GrantError::StorageUnavailable)
    );
    let remaining: i64 = connection
        .query_row("SELECT remaining_uses FROM permission_grants", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(remaining, 1);
    connection
        .execute_batch("DROP TRIGGER fail_consume;")
        .unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER fail_consumption AFTER INSERT ON grant_consumptions
         BEGIN SELECT RAISE(FAIL, 'injected consumption record failure'); END;",
        )
        .unwrap();
    assert_eq!(
        store.consume(grant, input.access()),
        Err(GrantError::StorageUnavailable)
    );
    let (remaining, consumptions): (i64, i64) = connection
        .query_row(
            "SELECT remaining_uses,
                    (SELECT count(*) FROM grant_consumptions WHERE grant_id = permission_grants.grant_id)
             FROM permission_grants",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((remaining, consumptions), (1, 0));
    connection
        .execute_batch("DROP TRIGGER fail_consumption;")
        .unwrap();
    store.consume(grant, input.access()).unwrap();
    assert_eq!(
        store.consume(grant, input.access()),
        Err(GrantError::Exhausted)
    );
    assert!(matches!(
        SqliteGrantStore::open(&db.0, || time(NOW)),
        Err(GrantError::StorageUnavailable)
    ));
}
