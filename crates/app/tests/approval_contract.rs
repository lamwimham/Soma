use std::sync::atomic::{AtomicUsize, Ordering};

use agent_app::security::ApprovalService;
use agent_core::identity::AgentDid;
use agent_core::security::approval::{
    ApprovalChallenge, ApprovalError, ApprovalVerifier, VerificationFailure,
};
use agent_core::security::policy::{LocalPolicy, PolicyEvaluation, SubjectTrust};
use agent_core::security::{
    ActionContext, ActionDestination, ActionFacts, ActionId, ActionResource, ActionTarget,
    DataScope, HttpsEndpoint, PreparedAction,
};
use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

const POLICY: &str = r#"{
  "schema_version": 1,
  "revision": 7,
  "rules": [{"action_id": "model.invoke", "destination": "https://provider.example/chat", "max_data_scope": "agent_private"}]
}"#;
const LIFETIME: TimeDelta = TimeDelta::seconds(90);
const EVIDENCE_ID: Uuid = Uuid::from_u128(42);

struct FakeVerifier(Result<Uuid, VerificationFailure>);

#[async_trait]
impl ApprovalVerifier for FakeVerifier {
    async fn verify(
        &self,
        challenge: &ApprovalChallenge<'_>,
        evidence: &[u8],
    ) -> Result<Uuid, VerificationFailure> {
        // 测试替身用原始挑战字节模拟正确绑定，不承担平台签名验证。
        if challenge.signing_bytes().unwrap() != evidence {
            return Err(VerificationFailure::InvalidEvidence);
        }
        self.0
    }
}

fn start_time() -> DateTime<Utc> {
    "2026-01-02T03:04:05Z".parse().unwrap()
}

fn action_facts() -> ActionFacts {
    let agent_did = AgentDid::try_from("did:web:owner.example".to_owned()).unwrap();
    ActionFacts {
        action_id: ActionId::try_from("model.invoke".to_owned()).unwrap(),
        context: ActionContext {
            owner: Uuid::from_u128(1).into(),
            agent_did: agent_did.clone(),
            device: Uuid::from_u128(2).into(),
            task: Uuid::from_u128(3).into(),
            request_id: Uuid::from_u128(4),
            attempt_id: Uuid::from_u128(5),
        },
        target: ActionTarget {
            resource: ActionResource::new(agent_did, "conversation/one".to_owned()).unwrap(),
            data_scope: DataScope::AgentPrivate,
            destination: ActionDestination::Https(
                HttpsEndpoint::try_from("https://provider.example/chat").unwrap(),
            ),
            plugin: None,
        },
        policy_revision: 7.try_into().unwrap(),
    }
}

fn action(facts: ActionFacts, text: &str) -> PreparedAction {
    PreparedAction::new(facts, json!({"message": text})).unwrap()
}

fn evaluate(action: &PreparedAction) -> PolicyEvaluation {
    LocalPolicy::load(Some(POLICY)).evaluate(action, SubjectTrust::Verified, None)
}

#[tokio::test]
async fn verified_evidence_yields_a_bound_grant_issuance_input() {
    let action = action(action_facts(), "Example message");
    let policy = evaluate(&action);
    let service = ApprovalService::new(FakeVerifier(Ok(EVIDENCE_ID)), || Some(start_time()));
    let challenge = service.start(&action, &policy, LIFETIME).unwrap();
    let nonce = challenge.nonce();
    let evidence = challenge.signing_bytes().unwrap();
    let wire: Value = serde_json::from_slice(&evidence).unwrap();
    assert_eq!(
        wire,
        json!([
            "soma.l2_approval",
            2,
            action.binding(),
            nonce,
            1,
            "2026-01-02T03:04:05Z",
            "2026-01-02T03:05:35Z"
        ])
    );
    let present = |locale, label| {
        let prepared = challenge.action();
        json!({
            "locale": locale,
            "label": label,
            "target": prepared.facts().target,
            "effect": prepared.parameters(),
            "expires_at": challenge.expires_at(),
        })
    };
    let english = present("en", "Send message");
    let french = present("fr", "Envoyer le message");
    for key in ["target", "effect", "expires_at"] {
        assert_eq!(english[key], french[key], "{key}");
    }
    assert_eq!(challenge.signing_bytes().unwrap(), evidence);
    let verified = service
        .verify(challenge, &action, &policy, &evidence)
        .await
        .unwrap();
    assert_eq!(verified.binding(), action.binding());
    assert_eq!(verified.nonce(), nonce);
    assert_eq!(verified.evidence_id(), EVIDENCE_ID);
    assert_eq!(verified.expires_at(), start_time() + LIFETIME);
}

#[tokio::test]
async fn changed_action_or_policy_cannot_reuse_approval() {
    let original = action(action_facts(), "Example message");
    let policy = evaluate(&original);
    let service = ApprovalService::new(FakeVerifier(Ok(EVIDENCE_ID)), || Some(start_time()));
    let mut device = action_facts();
    device.context.device = Uuid::from_u128(13).into();
    let mut agent = action_facts();
    agent.context.agent_did = AgentDid::try_from("did:web:other.example".to_owned()).unwrap();
    let mut revision = action_facts();
    revision.policy_revision = 8.try_into().unwrap();
    for changed in [
        action(device, "Example message"),
        action(agent, "Example message"),
        action(revision, "Example message"),
        action(action_facts(), "Different message"),
    ] {
        let challenge = service.start(&original, &policy, LIFETIME).unwrap();
        let evidence = challenge.signing_bytes().unwrap();
        assert_eq!(
            service
                .verify(challenge, &changed, &evaluate(&changed), &evidence)
                .await
                .err(),
            Some(ApprovalError::ActionChanged)
        );
    }
    let challenge = service.start(&original, &policy, LIFETIME).unwrap();
    let evidence = challenge.signing_bytes().unwrap();
    let withdrawn = LocalPolicy::load(None).evaluate(&original, SubjectTrust::Verified, None);
    assert_eq!(
        service
            .verify(challenge, &original, &withdrawn, &evidence)
            .await
            .err(),
        Some(ApprovalError::IneligibleAction)
    );
    assert_eq!(
        service.start(&original, &withdrawn, LIFETIME).err(),
        Some(ApprovalError::IneligibleAction)
    );
    assert_eq!(
        service.start(&original, &policy, TimeDelta::zero()).err(),
        Some(ApprovalError::InvalidLifetime)
    );
    assert_eq!(
        ApprovalChallenge::new_with_uses(&original, &policy, start_time(), LIFETIME, 0).err(),
        Some(ApprovalError::InvalidUseCount)
    );
}

#[tokio::test]
async fn missing_forged_cancelled_rejected_or_unavailable_evidence_fails_closed() {
    let action = action(action_facts(), "Example message");
    let policy = evaluate(&action);
    let service = ApprovalService::new(FakeVerifier(Ok(EVIDENCE_ID)), || Some(start_time()));
    let first = service.start(&action, &policy, LIFETIME).unwrap();
    let second = service.start(&action, &policy, LIFETIME).unwrap();
    assert_ne!(first.nonce(), second.nonce());
    let first_evidence = first.signing_bytes().unwrap();
    assert_eq!(
        service.verify(first, &action, &policy, &[]).await.err(),
        Some(ApprovalError::MissingEvidence)
    );
    assert_eq!(
        service
            .verify(second, &action, &policy, &first_evidence)
            .await
            .err(),
        Some(ApprovalError::InvalidEvidence)
    );

    for (failure, code, wire_code) in [
        (
            VerificationFailure::Cancelled,
            ApprovalError::Cancelled,
            "cancelled",
        ),
        (
            VerificationFailure::Rejected,
            ApprovalError::Rejected,
            "rejected",
        ),
        (
            VerificationFailure::Unavailable,
            ApprovalError::VerifierUnavailable,
            "verifier_unavailable",
        ),
    ] {
        let service = ApprovalService::new(FakeVerifier(Err(failure)), || Some(start_time()));
        let challenge = service.start(&action, &policy, LIFETIME).unwrap();
        let evidence = challenge.signing_bytes().unwrap();
        assert_eq!(
            service
                .verify(challenge, &action, &policy, &evidence)
                .await
                .err(),
            Some(code)
        );
        assert_eq!(serde_json::to_value(code).unwrap(), wire_code);
    }
}

#[tokio::test]
async fn expiry_and_clock_failure_before_or_after_verification_fail_closed() {
    let action = action(action_facts(), "Example message");
    let policy = evaluate(&action);
    let time = start_time();
    let expires_at = time + LIFETIME;
    for (before, after, expected) in [
        (Some(expires_at), Some(expires_at), ApprovalError::Expired),
        (Some(time), Some(expires_at), ApprovalError::Expired),
        (Some(time), None, ApprovalError::ClockUnavailable),
        (
            Some(time + TimeDelta::seconds(1)),
            Some(time),
            ApprovalError::ClockUnavailable,
        ),
    ] {
        let calls = AtomicUsize::new(0);
        let service = ApprovalService::new(FakeVerifier(Ok(EVIDENCE_ID)), || {
            match calls.fetch_add(1, Ordering::Relaxed) {
                0 => Some(time),
                1 => before,
                _ => after,
            }
        });
        let challenge = service.start(&action, &policy, LIFETIME).unwrap();
        let evidence = challenge.signing_bytes().unwrap();
        assert_eq!(
            service
                .verify(challenge, &action, &policy, &evidence)
                .await
                .err(),
            Some(expected)
        );
    }
}
