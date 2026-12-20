//! 唯一的敏感执行用例：策略、审批、授权、审计与派发只在同一条路径上发生。
//!
//! 调用方先 `authorize` 取得一次动作的决策与（L2 时）审批挑战，完成可信用户验证后把
//! 证据交给 `execute`。`execute` 在派发前重新评估同一动作、复核绑定、签发并消费一次性
//! 授权，并把强制审计记录写入本地审计链；任何前置失败都不会触达执行器。

use agent_core::audit::{
    AuditApprovalOutcome, AuditCode, AuditEventBody, AuditEventDraft, AuditExecutionOutcome,
    AuditSink,
};
use agent_core::security::approval::{ApprovalChallenge, ApprovalError, ApprovalVerifier};
use agent_core::security::grants::{GrantError, GrantId, GrantStore};
use agent_core::security::policy::{LocalPolicy, PolicyEvaluation, SubjectTrust, VerifiedPlugin};
use agent_core::security::{PolicyDecision, PolicyReason, PreparedAction};
use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use thiserror::Error;

use crate::security::{consume_grant, issue_grant};

/// 授权阶段的结果。L2 动作携带审批挑战，执行前必须由可信平台验证并回传证据。
pub struct Authorization<'a> {
    evaluation: PolicyEvaluation,
    decision: PolicyDecision,
    trust: SubjectTrust,
    plugin: Option<VerifiedPlugin<'a>>,
    challenge: Option<ApprovalChallenge<'a>>,
}

impl std::fmt::Debug for Authorization<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 审批挑战含随机数与签名输入，诊断只暴露决策与是否存在挑战。
        formatter
            .debug_struct("Authorization")
            .field("decision", &self.decision)
            .field("evaluation", &self.evaluation)
            .field("has_challenge", &self.challenge.is_some())
            .finish()
    }
}

impl Authorization<'_> {
    pub fn decision(&self) -> PolicyDecision {
        self.decision
    }

    pub fn evaluation(&self) -> &PolicyEvaluation {
        &self.evaluation
    }

    pub fn challenge(&self) -> Option<&ApprovalChallenge<'_>> {
        self.challenge.as_ref()
    }
}

/// 副作用执行端口。只在授权与强制审计完成后被调用；实现不得自动重试不确定的外呼。
#[async_trait]
pub trait EffectExecutor: Send + Sync {
    async fn execute(&self, action: &PreparedAction) -> Result<EffectReceipt, EffectFailure>;
}

#[derive(Clone, PartialEq, Eq)]
pub struct EffectReceipt {
    status: u16,
    body: Vec<u8>,
}

impl EffectReceipt {
    pub fn new(status: u16, body: Vec<u8>) -> Self {
        Self { status, body }
    }

    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }
}

impl std::fmt::Debug for EffectReceipt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 响应正文可能包含模型或外部服务的私有数据，诊断只记录状态。
        formatter
            .debug_struct("EffectReceipt")
            .field("status", &self.status)
            .field("body", &"[REDACTED]")
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectFailure {
    /// 执行器确定副作用未发生，或目标明确返回失败。
    Failed,
    /// 请求可能已经到达目标，但结果未知；不得自动重试。
    UnknownOutcome,
    /// 执行器或凭证边界不可用，明确没有派发。
    Unavailable,
    Cancelled,
}

/// 安全、可映射为本地化文案的执行结果。错误不携带供应商正文、凭证或参数内容。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ExecutionError {
    #[error("the action was denied by policy")]
    Denied(PolicyReason),
    #[error("the action policy revision is stale")]
    StalePolicy,
    #[error("the prepared action changed after authorization")]
    ChangedScope,
    #[error("the approval evidence is missing")]
    ApprovalRequired,
    #[error("the user rejected the approval")]
    ApprovalRejected,
    #[error("the approval was cancelled")]
    ApprovalCancelled,
    #[error("the approval has expired")]
    ApprovalExpired,
    #[error("the approval evidence is invalid")]
    InvalidEvidence,
    #[error("trusted verification is unavailable")]
    VerifierUnavailable,
    #[error("the grant has expired")]
    GrantExpired,
    #[error("the grant has been revoked")]
    GrantRevoked,
    #[error("the grant has already been consumed")]
    GrantExhausted,
    #[error("the grant store is unavailable")]
    GrantUnavailable,
    #[error("trusted time is unavailable")]
    ClockUnavailable,
    #[error("audit storage is unavailable")]
    AuditUnavailable,
    #[error("audit storage failed after the effect was dispatched")]
    AuditUnavailableAfterDispatch,
    #[error("the effect dispatch failed")]
    DispatchFailed,
    #[error("the effect outcome is unknown")]
    UnknownOutcome,
    #[error("the effect executor or credential boundary is unavailable")]
    EffectUnavailable,
    #[error("the effect was cancelled")]
    Cancelled,
    #[error("the action is not eligible for this execution path")]
    IneligibleAction,
}

impl ExecutionError {
    /// 稳定的展示码。结构化原因保留在错误载荷中，文案由消息目录渲染。
    pub fn code(&self) -> &'static str {
        match self {
            Self::Denied(_) => "policy_denied",
            Self::StalePolicy => "stale_policy",
            Self::ChangedScope => "changed_scope",
            Self::ApprovalRequired => "approval_required",
            Self::ApprovalRejected => "approval_rejected",
            Self::ApprovalCancelled => "approval_cancelled",
            Self::ApprovalExpired => "approval_expired",
            Self::InvalidEvidence => "invalid_evidence",
            Self::VerifierUnavailable => "verifier_unavailable",
            Self::GrantExpired => "grant_expired",
            Self::GrantRevoked => "grant_revoked",
            Self::GrantExhausted => "grant_exhausted",
            Self::GrantUnavailable => "grant_unavailable",
            Self::ClockUnavailable => "clock_unavailable",
            Self::AuditUnavailable => "audit_unavailable",
            Self::AuditUnavailableAfterDispatch => "audit_unavailable_after_dispatch",
            Self::DispatchFailed => "dispatch_failed",
            Self::UnknownOutcome => "unknown_outcome",
            Self::EffectUnavailable => "effect_unavailable",
            Self::Cancelled => "cancelled",
            Self::IneligibleAction => "ineligible_action",
        }
    }

    /// 副作用可能已经发生或已经派发；宿主必须按请求/尝试 ID 对账而不是重试。
    pub fn may_have_dispatched(&self) -> bool {
        matches!(
            self,
            Self::AuditUnavailableAfterDispatch | Self::UnknownOutcome | Self::Cancelled
        )
    }
}

pub struct AuthorizationGateway<'a, V, C>
where
    V: ApprovalVerifier,
    C: Fn() -> Option<DateTime<Utc>> + Send + Sync,
{
    policy: LocalPolicy,
    verifier: &'a V,
    clock: C,
    grants: &'a dyn GrantStore,
    audit: &'a dyn AuditSink,
    approval_lifetime: TimeDelta,
    approval_max_uses: u8,
}

impl<'a, V, C> AuthorizationGateway<'a, V, C>
where
    V: ApprovalVerifier,
    C: Fn() -> Option<DateTime<Utc>> + Send + Sync,
{
    pub fn new(
        policy: LocalPolicy,
        verifier: &'a V,
        clock: C,
        grants: &'a dyn GrantStore,
        audit: &'a dyn AuditSink,
    ) -> Self {
        Self {
            policy,
            verifier,
            clock,
            grants,
            audit,
            approval_lifetime: TimeDelta::seconds(90),
            approval_max_uses: 1,
        }
    }

    /// 调整 L2 审批窗口与允许次数。零次数在 `authorize` 时被拒绝。
    pub fn with_approval(mut self, lifetime: TimeDelta, max_uses: u8) -> Self {
        self.approval_lifetime = lifetime;
        self.approval_max_uses = max_uses;
        self
    }

    /// 评估策略并写入决策审计。L2 动作返回审批挑战；Deny 与 L3 在此终止。
    pub async fn authorize<'b>(
        &self,
        action: &'b PreparedAction,
        trust: SubjectTrust,
        plugin: Option<VerifiedPlugin<'b>>,
    ) -> Result<Authorization<'b>, ExecutionError> {
        let evaluation = self.policy.evaluate(action, trust, copy_plugin(&plugin));
        if evaluation.policy_revision() != Some(action.facts().policy_revision) {
            self.audit_decision(action, &evaluation, PolicyReason::PolicyRevisionMismatch)?;
            self.audit_outcome(action, "stale_policy")?;
            return Err(ExecutionError::StalePolicy);
        }

        self.audit_decision(action, &evaluation, evaluation.reason())?;
        match evaluation.decision() {
            PolicyDecision::Deny => {
                self.audit_outcome(action, "policy_denied")?;
                Err(ExecutionError::Denied(evaluation.reason()))
            }
            PolicyDecision::Allow => Ok(Authorization {
                evaluation,
                decision: PolicyDecision::Allow,
                trust,
                plugin,
                challenge: None,
            }),
            PolicyDecision::RequireApproval => {
                let now = (self.clock)().ok_or(ExecutionError::ClockUnavailable)?;
                let challenge = ApprovalChallenge::new_with_uses(
                    action,
                    &evaluation,
                    now,
                    self.approval_lifetime,
                    self.approval_max_uses,
                )
                .map_err(|_| ExecutionError::IneligibleAction)?;
                Ok(Authorization {
                    evaluation,
                    decision: PolicyDecision::RequireApproval,
                    trust,
                    plugin,
                    challenge: Some(challenge),
                })
            }
        }
    }

    /// 在派发前重新评估同一动作，完成审批、授权消费与强制审计，然后调用执行器。
    pub async fn execute(
        &self,
        action: &PreparedAction,
        authorization: Authorization<'_>,
        evidence: Option<&[u8]>,
        executor: &dyn EffectExecutor,
    ) -> Result<EffectReceipt, ExecutionError> {
        let Authorization {
            evaluation,
            decision,
            trust,
            plugin,
            challenge,
        } = authorization;

        // 执行点重新评估：策略或绑定必须在授权与派发之间保持不变。
        let current = self.policy.evaluate(action, trust, copy_plugin(&plugin));
        if current.binding() != evaluation.binding() || current.binding() != action.binding() {
            self.audit_outcome(action, "changed_scope")?;
            return Err(ExecutionError::ChangedScope);
        }
        if current.policy_revision() != Some(action.facts().policy_revision) {
            self.audit_outcome(action, "stale_policy")?;
            return Err(ExecutionError::StalePolicy);
        }
        if current.decision() != decision {
            self.audit_outcome(action, "changed_scope")?;
            return Err(ExecutionError::ChangedScope);
        }

        match decision {
            PolicyDecision::Allow => self.dispatch(action, executor).await,
            PolicyDecision::Deny => {
                self.audit_outcome(action, "policy_denied")?;
                Err(ExecutionError::Denied(current.reason()))
            }
            PolicyDecision::RequireApproval => {
                let challenge = challenge.ok_or(ExecutionError::ApprovalRequired)?;
                let evidence = evidence
                    .filter(|bytes| !bytes.is_empty())
                    .ok_or(ExecutionError::ApprovalRequired)?;
                let verified = match challenge
                    .verify(action, &current, evidence, self.verifier, &self.clock)
                    .await
                {
                    Ok(verified) => verified,
                    Err(error) => return Err(self.approval_failure(action, error)),
                };
                let evidence_id = verified.evidence_id();
                let expires_at = verified.expires_at();
                let max_uses = verified.max_uses();
                self.audit_approval(
                    action,
                    AuditApprovalOutcome::Approved,
                    evidence_id,
                    expires_at,
                    max_uses,
                )?;

                let grant = match issue_grant(self.grants, verified, action, &current) {
                    Ok(grant) => grant,
                    Err(error) => return Err(self.grant_failure(action, error)),
                };
                self.audit_grant(action, grant, evidence_id, expires_at, max_uses)?;

                // 消费即终局：失败后必须重新审批，不能复用同一证据重试。
                if let Err(error) = consume_grant(self.grants, grant, action, &current) {
                    return Err(self.grant_failure(action, error));
                }
                // 强制派发前审计：写入失败时绝不执行副作用。
                self.audit_grant_used(action, grant)?;
                self.dispatch(action, executor).await
            }
        }
    }

    async fn dispatch(
        &self,
        action: &PreparedAction,
        executor: &dyn EffectExecutor,
    ) -> Result<EffectReceipt, ExecutionError> {
        match executor.execute(action).await {
            Ok(receipt) => match self.audit_outcome(action, "completed") {
                Ok(()) => Ok(receipt),
                // 副作用已经发生但结果审计失败；宿主必须对账而不是重试。
                Err(_) => Err(ExecutionError::AuditUnavailableAfterDispatch),
            },
            Err(EffectFailure::Failed) => {
                self.audit_outcome(action, "dispatch_failed")?;
                Err(ExecutionError::DispatchFailed)
            }
            Err(EffectFailure::UnknownOutcome) => {
                self.audit_outcome(action, "unknown_outcome")?;
                Err(ExecutionError::UnknownOutcome)
            }
            Err(EffectFailure::Unavailable) => {
                self.audit_outcome(action, "effect_unavailable")?;
                Err(ExecutionError::EffectUnavailable)
            }
            Err(EffectFailure::Cancelled) => {
                self.audit_outcome(action, "cancelled")?;
                Err(ExecutionError::Cancelled)
            }
        }
    }

    fn approval_failure(&self, action: &PreparedAction, error: ApprovalError) -> ExecutionError {
        let (outcome, mapped) = match error {
            ApprovalError::Rejected => (
                AuditApprovalOutcome::Rejected,
                ExecutionError::ApprovalRejected,
            ),
            ApprovalError::Cancelled => (
                AuditApprovalOutcome::Cancelled,
                ExecutionError::ApprovalCancelled,
            ),
            ApprovalError::Expired => (
                AuditApprovalOutcome::Expired,
                ExecutionError::ApprovalExpired,
            ),
            ApprovalError::ActionChanged => {
                (AuditApprovalOutcome::Failed, ExecutionError::ChangedScope)
            }
            ApprovalError::VerifierUnavailable => (
                AuditApprovalOutcome::Failed,
                ExecutionError::VerifierUnavailable,
            ),
            ApprovalError::ClockUnavailable => (
                AuditApprovalOutcome::Failed,
                ExecutionError::ClockUnavailable,
            ),
            ApprovalError::MissingEvidence | ApprovalError::InvalidEvidence => (
                AuditApprovalOutcome::Failed,
                ExecutionError::InvalidEvidence,
            ),
            _ => (
                AuditApprovalOutcome::Failed,
                ExecutionError::IneligibleAction,
            ),
        };
        let _ = self.audit_approval_failure(action, outcome);
        mapped
    }

    fn grant_failure(&self, action: &PreparedAction, error: GrantError) -> ExecutionError {
        let mapped = match error {
            GrantError::StalePolicy => ExecutionError::StalePolicy,
            GrantError::ScopeMismatch => ExecutionError::ChangedScope,
            GrantError::Expired => ExecutionError::GrantExpired,
            GrantError::Revoked => ExecutionError::GrantRevoked,
            GrantError::Exhausted | GrantError::AlreadyIssued => ExecutionError::GrantExhausted,
            GrantError::ClockUnavailable => ExecutionError::ClockUnavailable,
            GrantError::GrantNotFound | GrantError::StorageUnavailable => {
                ExecutionError::GrantUnavailable
            }
        };
        let _ = self.audit_outcome(action, mapped.code());
        mapped
    }

    fn audit_decision(
        &self,
        action: &PreparedAction,
        evaluation: &PolicyEvaluation,
        reason: PolicyReason,
    ) -> Result<(), ExecutionError> {
        self.audit_event(
            action,
            AuditEventBody::PolicyDecision {
                decision: evaluation.decision(),
                reason,
                policy_revision: evaluation
                    .policy_revision()
                    .unwrap_or(action.facts().policy_revision),
            },
        )
    }

    fn audit_outcome(&self, action: &PreparedAction, code: &str) -> Result<(), ExecutionError> {
        let outcome = match code {
            "completed" => AuditExecutionOutcome::Succeeded,
            "policy_denied" => AuditExecutionOutcome::Denied,
            "unknown_outcome" => AuditExecutionOutcome::Unknown,
            "cancelled" => AuditExecutionOutcome::Cancelled,
            _ => AuditExecutionOutcome::Failed,
        };
        self.audit_event(
            action,
            AuditEventBody::ExecutionOutcome {
                outcome,
                code: AuditCode::new(code).expect("stable audit code"),
            },
        )
    }

    fn audit_approval(
        &self,
        action: &PreparedAction,
        outcome: AuditApprovalOutcome,
        evidence_id: uuid::Uuid,
        expires_at: DateTime<Utc>,
        max_uses: u8,
    ) -> Result<(), ExecutionError> {
        self.audit_event(
            action,
            AuditEventBody::ApprovalOutcome {
                outcome,
                evidence_id: Some(evidence_id),
                expires_at: Some(expires_at),
                max_uses: Some(max_uses),
            },
        )
    }

    fn audit_approval_failure(
        &self,
        action: &PreparedAction,
        outcome: AuditApprovalOutcome,
    ) -> Result<(), ExecutionError> {
        self.audit_event(
            action,
            AuditEventBody::ApprovalOutcome {
                outcome,
                evidence_id: None,
                expires_at: None,
                max_uses: None,
            },
        )
    }

    fn audit_grant(
        &self,
        action: &PreparedAction,
        grant: GrantId,
        evidence_id: uuid::Uuid,
        expires_at: DateTime<Utc>,
        max_uses: u8,
    ) -> Result<(), ExecutionError> {
        self.audit_event(
            action,
            AuditEventBody::GrantIssued {
                grant_id: grant,
                evidence_id,
                expires_at,
                max_uses,
            },
        )
    }

    fn audit_grant_used(
        &self,
        action: &PreparedAction,
        grant: GrantId,
    ) -> Result<(), ExecutionError> {
        self.audit_event(
            action,
            AuditEventBody::GrantUsed {
                grant_id: grant,
                use_number: 1,
            },
        )
    }

    fn audit_event(
        &self,
        action: &PreparedAction,
        body: AuditEventBody,
    ) -> Result<(), ExecutionError> {
        let draft = AuditEventDraft {
            subject: agent_core::audit::AuditSubject::for_action(action),
            correlation: agent_core::audit::AuditCorrelation::for_action(action),
            body,
        };
        self.audit
            .append(draft)
            .map(|_| ())
            .map_err(|_| ExecutionError::AuditUnavailable)
    }
}

/// `VerifiedPlugin` 只借用制品与清单，重建同内容的借用值即可复用同一份可信事实。
fn copy_plugin<'a>(plugin: &Option<VerifiedPlugin<'a>>) -> Option<VerifiedPlugin<'a>> {
    plugin.as_ref().map(|plugin| VerifiedPlugin {
        artifact: plugin.artifact,
        manifest: plugin.manifest,
    })
}

/// 稳定的策略原因码，与 `PolicyReason` 的序列化名一致。
pub fn policy_reason_code(reason: PolicyReason) -> &'static str {
    match reason {
        PolicyReason::AllowedByPolicy => "allowed_by_policy",
        PolicyReason::ApprovalRequiredByPolicy => "approval_required_by_policy",
        PolicyReason::UnknownAction => "unknown_action",
        PolicyReason::PolicyUnavailable => "policy_unavailable",
        PolicyReason::InvalidPolicy => "invalid_policy",
        PolicyReason::UntrustedSubject => "untrusted_subject",
        PolicyReason::CrossAgentResource => "cross_agent_resource",
        PolicyReason::DestinationNotAllowed => "destination_not_allowed",
        PolicyReason::DataScopeNotAllowed => "data_scope_not_allowed",
        PolicyReason::PluginNotAllowed => "plugin_not_allowed",
        PolicyReason::ExplicitDeny => "explicit_deny",
        PolicyReason::UserOperationRequired => "user_operation_required",
        PolicyReason::ActionNotAllowed => "action_not_allowed",
        PolicyReason::PolicyRevisionMismatch => "policy_revision_mismatch",
    }
}
