use agent_core::security::approval::{
    ApprovalChallenge, ApprovalError, ApprovalVerifier, VerifiedApproval,
};
use agent_core::security::grants::{GrantAccess, GrantError, GrantId, GrantIssuance, GrantStore};
use agent_core::security::policy::PolicyEvaluation;
use agent_core::security::{ActionFacts, ActionPreparationError, ActionProposal, PreparedAction};
use chrono::{DateTime, TimeDelta, Utc};
use serde_json::Value;

/// 宿主先确定可信路由并校验操作参数，再把同一份参数交给审批和执行。
pub fn prepare_action(
    proposal: ActionProposal,
    trusted_facts: ActionFacts,
    validated_parameters: Value,
) -> Result<PreparedAction, ActionPreparationError> {
    if proposal.action_id != trusted_facts.action_id {
        return Err(ActionPreparationError::RouteMismatch);
    }

    PreparedAction::new(trusted_facts, validated_parameters)
}

pub fn issue_grant(
    store: &dyn GrantStore,
    approval: VerifiedApproval,
    action: &PreparedAction,
    policy: &PolicyEvaluation,
) -> Result<GrantId, GrantError> {
    let access = GrantAccess::new(action, policy)?;
    store.issue(&GrantIssuance::new(access, approval)?)
}

pub fn consume_grant(
    store: &dyn GrantStore,
    id: GrantId,
    action: &PreparedAction,
    policy: &PolicyEvaluation,
) -> Result<(), GrantError> {
    store.consume(id, &GrantAccess::new(action, policy)?)
}

pub struct ApprovalService<V, C> {
    verifier: V,
    clock: C,
}

impl<V, C> ApprovalService<V, C>
where
    V: ApprovalVerifier,
    C: Fn() -> Option<DateTime<Utc>> + Send + Sync,
{
    pub fn new(verifier: V, clock: C) -> Self {
        Self { verifier, clock }
    }

    pub fn start<'a>(
        &self,
        action: &'a PreparedAction,
        policy: &PolicyEvaluation,
        lifetime: TimeDelta,
    ) -> Result<ApprovalChallenge<'a>, ApprovalError> {
        self.start_with_uses(action, policy, lifetime, 1)
    }

    /// 审批证据允许的次数随挑战一起签名；零次在构造时被拒绝。
    pub fn start_with_uses<'a>(
        &self,
        action: &'a PreparedAction,
        policy: &PolicyEvaluation,
        lifetime: TimeDelta,
        max_uses: u8,
    ) -> Result<ApprovalChallenge<'a>, ApprovalError> {
        let now = (self.clock)().ok_or(ApprovalError::ClockUnavailable)?;
        ApprovalChallenge::new_with_uses(action, policy, now, lifetime, max_uses)
    }

    pub async fn verify(
        &self,
        challenge: ApprovalChallenge<'_>,
        current_action: &PreparedAction,
        current_policy: &PolicyEvaluation,
        evidence: &[u8],
    ) -> Result<VerifiedApproval, ApprovalError> {
        challenge
            .verify(
                current_action,
                current_policy,
                evidence,
                &self.verifier,
                &self.clock,
            )
            .await
    }
}
