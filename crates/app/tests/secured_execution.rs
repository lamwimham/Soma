use std::num::NonZeroU64;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use agent_app::execution::{
    AuthorizationGateway, EffectExecutor, EffectFailure, EffectReceipt, ExecutionError,
};
use agent_app::security::prepare_action;
use agent_core::audit::{
    AuditEvent, AuditEventDraft, AuditRecord, AuditSink, AuditStoreError, GENESIS_PREVIOUS_HASH,
};
use agent_core::identity::AgentDid;
use agent_core::security::approval::{ApprovalChallenge, ApprovalVerifier, VerificationFailure};
use agent_core::security::grants::{GrantAccess, GrantError, GrantId, GrantIssuance, GrantStore};
use agent_core::security::policy::LocalPolicy;
use agent_core::security::{
    ActionContext, ActionDestination, ActionFacts, ActionId, ActionProposal, ActionResource,
    ActionTarget, DataScope, PreparedAction,
};
use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

const POLICY: &str = r#"{
  "schema_version": 1,
  "revision": 7,
  "deny_actions": ["memory.write"],
  "rules": [
    {"action_id": "memory.read", "max_data_scope": "agent_private"},
    {"action_id": "memory.read", "resource": "memory/shared", "max_data_scope": "public", "risk_floor": "l2"},
    {"action_id": "memory.read", "resource": "memory/manual", "max_data_scope": "agent_private", "risk_floor": "l3"},
    {"action_id": "memory.write", "max_data_scope": "agent_private"}
  ]
}"#;
const START_SECONDS: i64 = 1_800_000_000;
const EVIDENCE_ID: Uuid = Uuid::from_u128(42);
const GRANT_ID: Uuid = Uuid::from_u128(99);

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

struct FakeVerifier {
    calls: AtomicUsize,
    outcome: Result<Uuid, VerificationFailure>,
}

impl FakeVerifier {
    fn accepting() -> Self {
        Self {
            calls: AtomicUsize::new(0),
            outcome: Ok(EVIDENCE_ID),
        }
    }

    fn failing(failure: VerificationFailure) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            outcome: Err(failure),
        }
    }
}

#[async_trait]
impl ApprovalVerifier for FakeVerifier {
    async fn verify(
        &self,
        challenge: &ApprovalChallenge<'_>,
        evidence: &[u8],
    ) -> Result<Uuid, VerificationFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.outcome.is_ok() && challenge.signing_bytes().unwrap() != evidence {
            return Err(VerificationFailure::InvalidEvidence);
        }
        self.outcome
    }
}

#[derive(Default)]
struct GrantState {
    issued: usize,
    consumed: usize,
    issue_error: Option<GrantError>,
    consume_error: Option<GrantError>,
}

#[derive(Default)]
struct FakeGrants(Mutex<GrantState>);

impl FakeGrants {
    fn set_issue_error(&self, error: GrantError) {
        self.0.lock().unwrap().issue_error = Some(error);
    }

    fn set_consume_error(&self, error: GrantError) {
        self.0.lock().unwrap().consume_error = Some(error);
    }

    fn issued(&self) -> usize {
        self.0.lock().unwrap().issued
    }

    fn consumed(&self) -> usize {
        self.0.lock().unwrap().consumed
    }
}

impl GrantStore for FakeGrants {
    fn activate_policy(&self, _revision: NonZeroU64) -> Result<(), GrantError> {
        Ok(())
    }

    fn issue(&self, _issuance: &GrantIssuance<'_>) -> Result<GrantId, GrantError> {
        let mut state = self.0.lock().unwrap();
        if let Some(error) = state.issue_error {
            return Err(error);
        }
        state.issued += 1;
        Ok(GrantId::from(GRANT_ID))
    }

    fn consume(&self, _grant: GrantId, _access: &GrantAccess<'_>) -> Result<(), GrantError> {
        let mut state = self.0.lock().unwrap();
        if let Some(error) = state.consume_error {
            return Err(error);
        }
        state.consumed += 1;
        Ok(())
    }

    fn revoke_grant(&self, _grant: GrantId) -> Result<(), GrantError> {
        Ok(())
    }

    fn revoke_device(&self, _device: agent_core::identity::DeviceId) -> Result<(), GrantError> {
        Ok(())
    }

    fn revoke_artifact(
        &self,
        _artifact: &agent_core::security::ActionPlugin,
    ) -> Result<(), GrantError> {
        Ok(())
    }
}

struct AuditState {
    records: Vec<AuditRecord>,
    fail: bool,
    fail_at: Option<usize>,
    now: DateTime<Utc>,
}

struct FakeAudit(Mutex<AuditState>);

impl FakeAudit {
    fn new(now: DateTime<Utc>) -> Arc<Self> {
        Arc::new(Self(Mutex::new(AuditState {
            records: Vec::new(),
            fail: false,
            fail_at: None,
            now,
        })))
    }

    fn fail_all(&self) {
        self.0.lock().unwrap().fail = true;
    }

    fn fail_at(&self, index: usize) {
        self.0.lock().unwrap().fail_at = Some(index);
    }

    fn kinds(&self) -> Vec<&'static str> {
        self.0
            .lock()
            .unwrap()
            .records
            .iter()
            .map(|record| record.event.body.kind())
            .collect()
    }

    fn len(&self) -> usize {
        self.0.lock().unwrap().records.len()
    }
}

impl AuditSink for FakeAudit {
    fn append(&self, draft: AuditEventDraft) -> Result<AuditRecord, AuditStoreError> {
        let mut state = self.0.lock().unwrap();
        if state.fail || state.fail_at == Some(state.records.len()) {
            return Err(AuditStoreError::Unavailable);
        }
        let seq = state.records.len() as u64 + 1;
        let previous_hash = state
            .records
            .last()
            .map(|record| record.hash.clone())
            .unwrap_or_else(|| GENESIS_PREVIOUS_HASH.to_owned());
        let event = AuditEvent::new(
            Uuid::now_v7(),
            state.now,
            draft.subject,
            draft.correlation,
            draft.body,
        )
        .unwrap();
        let record = AuditRecord::seal(1, seq, event, &previous_hash).unwrap();
        state.records.push(record.clone());
        Ok(record)
    }
}

struct FakeExecutor {
    calls: AtomicUsize,
    outcome: Result<EffectReceipt, EffectFailure>,
}

impl FakeExecutor {
    fn succeeding() -> Self {
        Self {
            calls: AtomicUsize::new(0),
            outcome: Ok(EffectReceipt::new(200, b"ok".to_vec())),
        }
    }

    fn failing(failure: EffectFailure) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            outcome: Err(failure),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl EffectExecutor for FakeExecutor {
    async fn execute(&self, _action: &PreparedAction) -> Result<EffectReceipt, EffectFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.outcome.clone()
    }
}

struct Harness {
    clock: Arc<Clock>,
    verifier: FakeVerifier,
    grants: Arc<FakeGrants>,
    audit: Arc<FakeAudit>,
}

impl Harness {
    fn new(verifier: FakeVerifier) -> Self {
        let clock = Clock::new();
        let now = clock.now().unwrap();
        Self {
            clock,
            verifier,
            grants: Arc::new(FakeGrants::default()),
            audit: FakeAudit::new(now),
        }
    }
}

fn action_facts(
    action_id: &str,
    resource: &str,
    destination: ActionDestination,
    data_scope: DataScope,
    revision: u64,
) -> ActionFacts {
    let agent_did = AgentDid::try_from("did:web:owner.example".to_owned()).unwrap();
    ActionFacts {
        action_id: ActionId::try_from(action_id.to_owned()).unwrap(),
        context: ActionContext {
            owner: Uuid::from_u128(1).into(),
            agent_did: agent_did.clone(),
            device: Uuid::from_u128(2).into(),
            task: Uuid::from_u128(3).into(),
            request_id: Uuid::from_u128(4),
            attempt_id: Uuid::from_u128(5),
        },
        target: ActionTarget {
            resource: ActionResource::new(agent_did, resource.to_owned()).unwrap(),
            data_scope,
            destination,
            plugin: None,
        },
        policy_revision: NonZeroU64::new(revision).unwrap(),
    }
}

fn prepared(facts: ActionFacts, parameters: Value) -> PreparedAction {
    let proposal: ActionProposal =
        serde_json::from_value(json!({"action_id": facts.action_id.as_str()})).unwrap();
    prepare_action(proposal, facts, parameters).unwrap()
}

fn local_action(action_id: &str, resource: &str, revision: u64) -> PreparedAction {
    prepared(
        action_facts(
            action_id,
            resource,
            ActionDestination::Local,
            DataScope::AgentPrivate,
            revision,
        ),
        json!({"limit": 1}),
    )
}

fn l1_action() -> PreparedAction {
    local_action("memory.read", "memory/one", 7)
}

fn l2_action() -> PreparedAction {
    prepared(
        action_facts(
            "memory.read",
            "memory/shared",
            ActionDestination::Local,
            DataScope::Public,
            7,
        ),
        json!({"limit": 1}),
    )
}

fn l3_action() -> PreparedAction {
    local_action("memory.read", "memory/manual", 7)
}

fn denied_action() -> PreparedAction {
    local_action("memory.write", "memory/one", 7)
}

fn unknown_action() -> PreparedAction {
    local_action("unknown.action", "memory/one", 7)
}

fn make_gateway<'a>(
    harness: &'a Harness,
) -> AuthorizationGateway<'a, FakeVerifier, impl Fn() -> Option<DateTime<Utc>> + Send + Sync> {
    let clock = Arc::clone(&harness.clock);
    AuthorizationGateway::new(
        LocalPolicy::load(Some(POLICY)),
        &harness.verifier,
        move || clock.now(),
        harness.grants.as_ref(),
        harness.audit.as_ref(),
    )
}

#[tokio::test]
async fn allows_and_dispatches_an_l1_local_action_without_a_grant() {
    let harness = Harness::new(FakeVerifier::accepting());
    let gateway = make_gateway(&harness);
    let action = l1_action();
    let executor = FakeExecutor::succeeding();

    let authorization = gateway
        .authorize(
            &action,
            agent_core::security::policy::SubjectTrust::Verified,
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        authorization.decision(),
        agent_core::security::PolicyDecision::Allow
    );
    assert!(authorization.challenge().is_none());

    let receipt = gateway
        .execute(&action, authorization, None, &executor)
        .await
        .unwrap();
    assert_eq!(receipt.status(), 200);
    assert_eq!(executor.calls(), 1);
    assert_eq!(harness.grants.issued(), 0);
    assert_eq!(harness.grants.consumed(), 0);
    assert_eq!(harness.verifier.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        harness.audit.kinds(),
        vec!["policy_decision", "execution_outcome"]
    );
}

#[tokio::test]
async fn executes_an_approved_l2_action_exactly_once_with_a_consumed_grant() {
    let harness = Harness::new(FakeVerifier::accepting());
    let gateway = make_gateway(&harness);
    let action = l2_action();
    let executor = FakeExecutor::succeeding();

    let authorization = gateway
        .authorize(
            &action,
            agent_core::security::policy::SubjectTrust::Verified,
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        authorization.decision(),
        agent_core::security::PolicyDecision::RequireApproval
    );
    let evidence = authorization.challenge().unwrap().signing_bytes().unwrap();

    let receipt = gateway
        .execute(&action, authorization, Some(&evidence), &executor)
        .await
        .unwrap();
    assert_eq!(receipt.status(), 200);
    assert_eq!(executor.calls(), 1);
    assert_eq!(harness.verifier.calls.load(Ordering::SeqCst), 1);
    assert_eq!(harness.grants.issued(), 1);
    assert_eq!(harness.grants.consumed(), 1);
    assert_eq!(
        harness.audit.kinds(),
        vec![
            "policy_decision",
            "approval_outcome",
            "grant_issued",
            "grant_used",
            "execution_outcome"
        ]
    );
}

#[tokio::test]
async fn denies_policy_denied_and_l3_actions_without_dispatch() {
    for action in [denied_action(), l3_action(), unknown_action()] {
        let harness = Harness::new(FakeVerifier::accepting());
        let gateway = make_gateway(&harness);
        let executor = FakeExecutor::succeeding();
        let error = gateway
            .authorize(
                &action,
                agent_core::security::policy::SubjectTrust::Verified,
                None,
            )
            .await
            .unwrap_err();
        assert!(matches!(error, ExecutionError::Denied(_)), "{error:?}");
        assert_eq!(executor.calls(), 0);
        assert_eq!(harness.grants.issued(), 0);
        assert_eq!(harness.verifier.calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            harness.audit.kinds(),
            vec!["policy_decision", "execution_outcome"]
        );
    }
}

#[tokio::test]
async fn requires_approval_evidence_before_any_grant_or_dispatch() {
    let harness = Harness::new(FakeVerifier::accepting());
    let gateway = make_gateway(&harness);
    let action = l2_action();
    let executor = FakeExecutor::succeeding();

    let authorization = gateway
        .authorize(
            &action,
            agent_core::security::policy::SubjectTrust::Verified,
            None,
        )
        .await
        .unwrap();
    let error = gateway
        .execute(&action, authorization, None, &executor)
        .await
        .unwrap_err();
    assert_eq!(error, ExecutionError::ApprovalRequired);
    assert_eq!(executor.calls(), 0);
    assert_eq!(harness.grants.issued(), 0);
    assert_eq!(harness.verifier.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn rejects_invalid_evidence_before_any_grant_or_dispatch() {
    let harness = Harness::new(FakeVerifier::accepting());
    let gateway = make_gateway(&harness);
    let action = l2_action();
    let executor = FakeExecutor::succeeding();
    let authorization = gateway
        .authorize(
            &action,
            agent_core::security::policy::SubjectTrust::Verified,
            None,
        )
        .await
        .unwrap();

    let error = gateway
        .execute(&action, authorization, Some(b"forged evidence"), &executor)
        .await
        .unwrap_err();
    assert_eq!(error, ExecutionError::InvalidEvidence);
    assert_eq!(executor.calls(), 0);
    assert_eq!(harness.grants.issued(), 0);
    assert_eq!(harness.grants.consumed(), 0);
    assert_eq!(harness.audit.kinds().last(), Some(&"approval_outcome"));
}

#[tokio::test]
async fn maps_rejected_cancelled_and_unavailable_approvals() {
    for (failure, expected) in [
        (
            VerificationFailure::Rejected,
            ExecutionError::ApprovalRejected,
        ),
        (
            VerificationFailure::Cancelled,
            ExecutionError::ApprovalCancelled,
        ),
        (
            VerificationFailure::Unavailable,
            ExecutionError::VerifierUnavailable,
        ),
    ] {
        let harness = Harness::new(FakeVerifier::failing(failure));
        let gateway = make_gateway(&harness);
        let action = l2_action();
        let executor = FakeExecutor::succeeding();
        let authorization = gateway
            .authorize(
                &action,
                agent_core::security::policy::SubjectTrust::Verified,
                None,
            )
            .await
            .unwrap();
        let evidence = authorization.challenge().unwrap().signing_bytes().unwrap();
        let error = gateway
            .execute(&action, authorization, Some(&evidence), &executor)
            .await
            .unwrap_err();
        assert_eq!(error, expected);
        assert_eq!(executor.calls(), 0);
        assert_eq!(harness.grants.issued(), 0);
    }
}

#[tokio::test]
async fn rejects_expired_approval_evidence() {
    let harness = Harness::new(FakeVerifier::accepting());
    let gateway = make_gateway(&harness);
    let action = l2_action();
    let executor = FakeExecutor::succeeding();
    let authorization = gateway
        .authorize(
            &action,
            agent_core::security::policy::SubjectTrust::Verified,
            None,
        )
        .await
        .unwrap();
    let evidence = authorization.challenge().unwrap().signing_bytes().unwrap();
    harness.clock.advance(TimeDelta::seconds(120));

    let error = gateway
        .execute(&action, authorization, Some(&evidence), &executor)
        .await
        .unwrap_err();
    assert_eq!(error, ExecutionError::ApprovalExpired);
    assert_eq!(executor.calls(), 0);
    assert_eq!(harness.grants.issued(), 0);
}

#[tokio::test]
async fn rejects_changed_action_after_authorization() {
    let harness = Harness::new(FakeVerifier::accepting());
    let gateway = make_gateway(&harness);
    let original = l2_action();
    let executor = FakeExecutor::succeeding();
    let authorization = gateway
        .authorize(
            &original,
            agent_core::security::policy::SubjectTrust::Verified,
            None,
        )
        .await
        .unwrap();
    let evidence = authorization.challenge().unwrap().signing_bytes().unwrap();

    let changed = prepared(
        action_facts(
            "memory.read",
            "memory/shared",
            ActionDestination::Local,
            DataScope::Public,
            7,
        ),
        json!({"limit": 5}),
    );
    let error = gateway
        .execute(&changed, authorization, Some(&evidence), &executor)
        .await
        .unwrap_err();
    assert_eq!(error, ExecutionError::ChangedScope);
    assert_eq!(executor.calls(), 0);
    assert_eq!(harness.grants.issued(), 0);
}

#[tokio::test]
async fn rejects_stale_policy_revisions_before_authorization() {
    let harness = Harness::new(FakeVerifier::accepting());
    let gateway = make_gateway(&harness);
    let stale = local_action("memory.read", "memory/one", 6);
    let error = gateway
        .authorize(
            &stale,
            agent_core::security::policy::SubjectTrust::Verified,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(error, ExecutionError::StalePolicy);
    assert_eq!(
        harness.audit.kinds(),
        vec!["policy_decision", "execution_outcome"]
    );
}

#[tokio::test]
async fn maps_stale_revoked_expired_and_exhausted_grant_failures() {
    for (issue_error, consume_error, expected) in [
        (
            Some(GrantError::StalePolicy),
            None,
            ExecutionError::StalePolicy,
        ),
        (
            None,
            Some(GrantError::Revoked),
            ExecutionError::GrantRevoked,
        ),
        (
            None,
            Some(GrantError::Expired),
            ExecutionError::GrantExpired,
        ),
        (
            None,
            Some(GrantError::Exhausted),
            ExecutionError::GrantExhausted,
        ),
        (
            Some(GrantError::StorageUnavailable),
            None,
            ExecutionError::GrantUnavailable,
        ),
    ] {
        let harness = Harness::new(FakeVerifier::accepting());
        if let Some(error) = issue_error {
            harness.grants.set_issue_error(error);
        }
        if let Some(error) = consume_error {
            harness.grants.set_consume_error(error);
        }
        let gateway = make_gateway(&harness);
        let action = l2_action();
        let executor = FakeExecutor::succeeding();
        let authorization = gateway
            .authorize(
                &action,
                agent_core::security::policy::SubjectTrust::Verified,
                None,
            )
            .await
            .unwrap();
        let evidence = authorization.challenge().unwrap().signing_bytes().unwrap();
        let error = gateway
            .execute(&action, authorization, Some(&evidence), &executor)
            .await
            .unwrap_err();
        assert_eq!(
            error, expected,
            "issue={issue_error:?} consume={consume_error:?}"
        );
        assert_eq!(executor.calls(), 0);
    }
}

#[tokio::test]
async fn blocks_dispatch_when_mandatory_audit_fails() {
    // 决策审计失败：连审批都不会开始。
    let harness = Harness::new(FakeVerifier::accepting());
    harness.audit.fail_all();
    let gateway = make_gateway(&harness);
    let action = l2_action();
    let executor = FakeExecutor::succeeding();
    let error = gateway
        .authorize(
            &action,
            agent_core::security::policy::SubjectTrust::Verified,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(error, ExecutionError::AuditUnavailable);
    assert_eq!(executor.calls(), 0);

    // 派发前审计（grant_used）失败：不执行副作用。授权已被消费，需要重新审批。
    let harness = Harness::new(FakeVerifier::accepting());
    harness.audit.fail_at(3);
    let gateway = make_gateway(&harness);
    let authorization = gateway
        .authorize(
            &action,
            agent_core::security::policy::SubjectTrust::Verified,
            None,
        )
        .await
        .unwrap();
    let evidence = authorization.challenge().unwrap().signing_bytes().unwrap();
    let error = gateway
        .execute(&action, authorization, Some(&evidence), &executor)
        .await
        .unwrap_err();
    assert_eq!(error, ExecutionError::AuditUnavailable);
    assert_eq!(executor.calls(), 0);
    assert_eq!(harness.grants.consumed(), 1);
}

#[tokio::test]
async fn records_dispatch_failure_and_unknown_outcome_without_retry() {
    for (failure, expected) in [
        (EffectFailure::Failed, ExecutionError::DispatchFailed),
        (
            EffectFailure::UnknownOutcome,
            ExecutionError::UnknownOutcome,
        ),
        (
            EffectFailure::Unavailable,
            ExecutionError::EffectUnavailable,
        ),
        (EffectFailure::Cancelled, ExecutionError::Cancelled),
    ] {
        let harness = Harness::new(FakeVerifier::accepting());
        let gateway = make_gateway(&harness);
        let action = l1_action();
        let executor = FakeExecutor::failing(failure);
        let authorization = gateway
            .authorize(
                &action,
                agent_core::security::policy::SubjectTrust::Verified,
                None,
            )
            .await
            .unwrap();
        let error = gateway
            .execute(&action, authorization, None, &executor)
            .await
            .unwrap_err();
        assert_eq!(error, expected);
        assert_eq!(executor.calls(), 1, "executor must not retry");
        assert_eq!(harness.audit.kinds().last(), Some(&"execution_outcome"));
    }
}

#[tokio::test]
async fn reports_audit_failure_after_the_effect_was_dispatched() {
    let harness = Harness::new(FakeVerifier::accepting());
    harness.audit.fail_at(1);
    let gateway = make_gateway(&harness);
    let action = l1_action();
    let executor = FakeExecutor::succeeding();
    let authorization = gateway
        .authorize(
            &action,
            agent_core::security::policy::SubjectTrust::Verified,
            None,
        )
        .await
        .unwrap();
    let error = gateway
        .execute(&action, authorization, None, &executor)
        .await
        .unwrap_err();
    assert_eq!(error, ExecutionError::AuditUnavailableAfterDispatch);
    assert!(error.may_have_dispatched());
    assert_eq!(executor.calls(), 1);
}

#[tokio::test]
async fn exposes_stable_error_codes_for_localized_copy() {
    assert_eq!(
        ExecutionError::Denied(agent_core::security::PolicyReason::ExplicitDeny).code(),
        "policy_denied"
    );
    assert_eq!(ExecutionError::StalePolicy.code(), "stale_policy");
    assert_eq!(ExecutionError::ChangedScope.code(), "changed_scope");
    assert_eq!(ExecutionError::UnknownOutcome.code(), "unknown_outcome");
    assert_eq!(
        ExecutionError::AuditUnavailableAfterDispatch.code(),
        "audit_unavailable_after_dispatch"
    );
    assert!(!ExecutionError::AuditUnavailable.may_have_dispatched());
    assert!(ExecutionError::UnknownOutcome.may_have_dispatched());
}
