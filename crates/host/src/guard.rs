//! 宿主受守卫外部效果管线：统一动作构建、策略评估、审批、grant 与结果审计。
//!
//! 工具调用、模型出站、`mcp.read`、终端与用户 hook 都只通过这里触达策略和审计，
//! 避免每条路径各自编排授权步骤而出现安全语义漂移。

use agent_app::authorization::AuthorizationError;
use agent_app::security::prepare_action;
use agent_core::audit::{
    AuditCode, AuditCorrelation, AuditEventBody, AuditEventDraft, AuditExecutionOutcome, AuditSink,
    AuditSubject,
};
use agent_core::identity::{AgentDid, DeviceId, TaskId, UserId};
use agent_core::security::grants::{GrantAccess, GrantId, GrantIssuance, GrantStore};
use agent_core::security::policy::{LocalPolicy, PolicyEvaluation, SubjectTrust, VerifiedPlugin};
use agent_core::security::{
    ActionContext, ActionDestination, ActionFacts, ActionId, ActionPlugin, ActionProposal,
    ActionResource, ActionTarget, DataScope, PolicyDecision, PreparedAction,
};
use serde_json::Value;
use uuid::Uuid;

use crate::ActionApprover;

/// 宿主动作身份；所有动作事实从同一身份构造。
#[derive(Debug, Clone)]
pub(crate) struct HostActionIdentity {
    pub(crate) owner: UserId,
    pub(crate) agent_did: AgentDid,
    pub(crate) device: DeviceId,
}

impl HostActionIdentity {
    pub(crate) fn new(owner: UserId, agent_did: AgentDid, device: DeviceId) -> Self {
        Self {
            owner,
            agent_did,
            device,
        }
    }
}

/// 一次动作的准备输入；调用方只描述动作语义，不直接拼装 `ActionFacts`。
pub(crate) struct HostActionRequest<'a> {
    pub(crate) task: TaskId,
    pub(crate) request_id: Uuid,
    pub(crate) action_id: &'a str,
    pub(crate) resource: String,
    pub(crate) destination: ActionDestination,
    pub(crate) data_scope: DataScope,
    pub(crate) plugin: Option<ActionPlugin>,
    pub(crate) parameters: Value,
}

/// 用当前策略版本构造并校验 `PreparedAction`；所有宿主动作都经此函数。
pub(crate) fn prepare_policy_action(
    policy: &LocalPolicy,
    identity: &HostActionIdentity,
    request: HostActionRequest<'_>,
) -> Result<PreparedAction, AuthorizationError> {
    let revision = policy.revision().ok_or(AuthorizationError::Unavailable)?;
    let action_id = ActionId::try_from(request.action_id.to_owned())
        .map_err(|_| AuthorizationError::Unavailable)?;
    let context = ActionContext {
        owner: identity.owner,
        agent_did: identity.agent_did.clone(),
        device: identity.device,
        task: request.task,
        request_id: request.request_id,
        attempt_id: Uuid::now_v7(),
    };
    let resource = ActionResource::new(identity.agent_did.clone(), request.resource)
        .map_err(|_| AuthorizationError::Unavailable)?;
    let facts = ActionFacts {
        action_id: action_id.clone(),
        context,
        target: ActionTarget {
            resource,
            data_scope: request.data_scope,
            destination: request.destination,
            plugin: request.plugin,
        },
        policy_revision: revision,
    };
    let proposal: ActionProposal =
        serde_json::from_value(serde_json::json!({ "action_id": action_id.as_str() }))
            .map_err(|_| AuthorizationError::Unavailable)?;
    prepare_action(proposal, facts, request.parameters).map_err(|_| AuthorizationError::Unavailable)
}

/// 将稳定结果码映射为审计执行结果；工具、模型、终端共用同一映射。
pub(crate) fn audit_execution_outcome(code: &str) -> AuditExecutionOutcome {
    match code {
        "completed" => AuditExecutionOutcome::Succeeded,
        "policy_denied" | "permission_denied" => AuditExecutionOutcome::Denied,
        "cancelled" | "terminal_closed" => AuditExecutionOutcome::Cancelled,
        "unknown_outcome" => AuditExecutionOutcome::Unknown,
        _ => AuditExecutionOutcome::Failed,
    }
}

/// 授权结果：L1 / 白名单动作无 grant，L2 动作携带已签发（或已消费）的 grant。
pub(crate) enum AuthorizationFlow {
    Allowed,
    Granted {
        evaluation: PolicyEvaluation,
        grant: GrantId,
    },
}

/// 受守卫效果：唯一允许编排策略、审批、grant 与结果审计的入口。
pub(crate) struct EffectGuard<'a> {
    policy: &'a LocalPolicy,
    audit: &'a dyn AuditSink,
    grants: &'a dyn GrantStore,
    approver: &'a dyn ActionApprover,
}

impl<'a> EffectGuard<'a> {
    pub(crate) fn new(
        policy: &'a LocalPolicy,
        audit: &'a dyn AuditSink,
        grants: &'a dyn GrantStore,
        approver: &'a dyn ActionApprover,
    ) -> Self {
        Self {
            policy,
            audit,
            grants,
            approver,
        }
    }

    pub(crate) fn policy(&self) -> &LocalPolicy {
        self.policy
    }

    /// 策略评估与决策审计 → L2 审批与审批审计 → 签发 grant 与授权审计 → 可选立即消费。
    /// 模型出站由凭据代理消费（`consume_now = false`）；工具、终端、MCP 读取与 hook 立即消费。
    pub(crate) async fn authorize(
        &self,
        action: &PreparedAction,
        plugin: Option<VerifiedPlugin<'_>>,
        consume_now: bool,
    ) -> Result<AuthorizationFlow, AuthorizationError> {
        let revision = self
            .policy
            .revision()
            .ok_or(AuthorizationError::Unavailable)?;
        let evaluation = self.policy.evaluate(action, SubjectTrust::Verified, plugin);
        if evaluation.policy_revision() != Some(revision)
            || evaluation.policy_revision() != Some(action.facts().policy_revision)
        {
            return Err(AuthorizationError::Unavailable);
        }
        self.record_event(
            action,
            AuditEventBody::PolicyDecision {
                decision: evaluation.decision(),
                reason: evaluation.reason(),
                policy_revision: revision,
            },
        )?;
        match evaluation.decision() {
            PolicyDecision::Allow => Ok(AuthorizationFlow::Allowed),
            PolicyDecision::Deny => Err(AuthorizationError::Denied),
            PolicyDecision::RequireApproval => {
                let verified = self
                    .approver
                    .verify(action, &evaluation, chrono::TimeDelta::seconds(90), 1)
                    .await
                    .map_err(|_| AuthorizationError::Denied)?;
                self.record_event(
                    action,
                    AuditEventBody::ApprovalOutcome {
                        outcome: agent_core::audit::AuditApprovalOutcome::Approved,
                        evidence_id: Some(verified.evidence_id()),
                        expires_at: Some(verified.expires_at()),
                        max_uses: Some(verified.max_uses()),
                    },
                )?;
                let access = GrantAccess::new(action, &evaluation)
                    .map_err(|_| AuthorizationError::Unavailable)?;
                let issuance = GrantIssuance::new(access, verified)
                    .map_err(|_| AuthorizationError::Unavailable)?;
                let grant = self
                    .grants
                    .issue(&issuance)
                    .map_err(|_| AuthorizationError::Unavailable)?;
                self.record_event(
                    action,
                    AuditEventBody::GrantIssued {
                        grant_id: grant,
                        evidence_id: issuance.evidence_id(),
                        expires_at: issuance.expires_at(),
                        max_uses: issuance.max_uses(),
                    },
                )?;
                if consume_now {
                    self.grants
                        .consume(
                            grant,
                            &GrantAccess::new(action, &evaluation)
                                .map_err(|_| AuthorizationError::Unavailable)?,
                        )
                        .map_err(|_| AuthorizationError::Unavailable)?;
                    self.record_grant_used(action, grant)?;
                }
                Ok(AuthorizationFlow::Granted { evaluation, grant })
            }
        }
    }

    pub(crate) fn record_grant_used(
        &self,
        action: &PreparedAction,
        grant: GrantId,
    ) -> Result<(), AuthorizationError> {
        self.record_event(
            action,
            AuditEventBody::GrantUsed {
                grant_id: grant,
                use_number: 1,
            },
        )
    }

    /// 写入标准 `ExecutionOutcome` 审计；结果码到结果枚举的映射统一由本模块决定。
    pub(crate) fn record_outcome(
        &self,
        action: &PreparedAction,
        code: &str,
    ) -> Result<(), AuthorizationError> {
        let code = AuditCode::new(code).map_err(|_| AuthorizationError::Unavailable)?;
        self.record_event(
            action,
            AuditEventBody::ExecutionOutcome {
                outcome: audit_execution_outcome(code.as_str()),
                code,
            },
        )
    }

    /// 写入与该动作绑定的任意审计事件（hook 与 MCP 能力事件复用同一主体/关联）。
    pub(crate) fn record_event(
        &self,
        action: &PreparedAction,
        body: AuditEventBody,
    ) -> Result<(), AuthorizationError> {
        let draft = AuditEventDraft {
            subject: AuditSubject::for_action(action),
            correlation: AuditCorrelation::for_action(action),
            body,
        };
        self.audit
            .append(draft)
            .map(|_| ())
            .map_err(|_| AuthorizationError::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_core::security::ActionResource;

    fn identity() -> HostActionIdentity {
        HostActionIdentity::new(
            UserId::from(Uuid::from_u128(1)),
            AgentDid::try_from("did:web:agent.example".to_owned()).unwrap(),
            DeviceId::from(Uuid::from_u128(2)),
        )
    }

    fn policy() -> LocalPolicy {
        LocalPolicy::load(Some(
            r#"{
              "schema_version": 1,
              "revision": 7,
              "rules": [
                {"action_id": "memory.read", "max_data_scope": "agent_private"}
              ]
            }"#,
        ))
    }

    #[test]
    fn outcome_mapping_covers_execution_and_terminal_codes() {
        use AuditExecutionOutcome::*;
        assert_eq!(audit_execution_outcome("completed"), Succeeded);
        assert_eq!(audit_execution_outcome("policy_denied"), Denied);
        assert_eq!(audit_execution_outcome("permission_denied"), Denied);
        assert_eq!(audit_execution_outcome("cancelled"), Cancelled);
        assert_eq!(audit_execution_outcome("terminal_closed"), Cancelled);
        assert_eq!(audit_execution_outcome("unknown_outcome"), Unknown);
        assert_eq!(audit_execution_outcome("tool_failed"), Failed);
        assert_eq!(audit_execution_outcome("anything_else"), Failed);
    }

    #[test]
    fn prepare_policy_action_builds_action_from_shared_identity_and_revision() {
        let policy = policy();
        let identity = identity();
        let action = prepare_policy_action(
            &policy,
            &identity,
            HostActionRequest {
                task: TaskId::from(Uuid::from_u128(3)),
                request_id: Uuid::from_u128(4),
                action_id: "memory.read",
                resource: "memory/query".to_owned(),
                destination: ActionDestination::Local,
                data_scope: DataScope::AgentPrivate,
                plugin: None,
                parameters: serde_json::json!({"path": "notes.txt"}),
            },
        )
        .expect("action prepares");
        let facts = action.facts();
        assert_eq!(facts.action_id.as_str(), "memory.read");
        assert_eq!(facts.context.owner, identity.owner);
        assert_eq!(facts.context.agent_did, identity.agent_did);
        assert_eq!(facts.context.device, identity.device);
        assert_eq!(facts.context.task, TaskId::from(Uuid::from_u128(3)));
        assert_eq!(facts.context.request_id, Uuid::from_u128(4));
        assert_eq!(facts.policy_revision.get(), 7);
        assert_eq!(
            facts.target.resource,
            ActionResource::new(identity.agent_did, "memory/query".to_owned()).unwrap()
        );
    }

    #[test]
    fn prepare_policy_action_rejects_invalid_action_or_missing_policy_revision() {
        let policy = policy();
        let identity = identity();
        let invalid = prepare_policy_action(
            &policy,
            &identity,
            HostActionRequest {
                task: TaskId::from(Uuid::from_u128(3)),
                request_id: Uuid::from_u128(4),
                action_id: "Not Valid",
                resource: "workspace/file".to_owned(),
                destination: ActionDestination::Local,
                data_scope: DataScope::AgentPrivate,
                plugin: None,
                parameters: serde_json::json!({}),
            },
        );
        assert!(matches!(invalid, Err(AuthorizationError::Unavailable)));

        let unavailable = LocalPolicy::load(None);
        let denied = prepare_policy_action(
            &unavailable,
            &identity,
            HostActionRequest {
                task: TaskId::from(Uuid::from_u128(3)),
                request_id: Uuid::from_u128(4),
                action_id: "memory.read",
                resource: "memory/query".to_owned(),
                destination: ActionDestination::Local,
                data_scope: DataScope::AgentPrivate,
                plugin: None,
                parameters: serde_json::json!({}),
            },
        );
        assert!(matches!(denied, Err(AuthorizationError::Unavailable)));
    }
}
