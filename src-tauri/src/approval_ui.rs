//! 桌面审批界面桥：把待审批动作送到 Tauri 界面，收到用户选择后再做系统在场确认。
//!
//! 审批事实只来自同一份 `PreparedAction` 与 `PolicyEvaluation`，不包含工具参数正文或凭据。
//! 界面只负责收集 Deny / Once / Session；真正的系统确认仍由 `UserConfirmation` 完成，
//! 失败、超时和取消一律 fail closed。审批记录仍由 `agent-host` 的共享授权路径写入审计。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::security::policy::{PolicyEvaluation, RiskLevel};
use agent_core::security::{ActionDestination, DataScope, PreparedAction};
use async_trait::async_trait;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::oneshot;
use tokio::time::timeout;
use uuid::Uuid;

use crate::approval::{ApprovalChoice, UserConfirmation};

/// 用户必须在界面里做出选择的时间上限；超时视为拒绝并清理等待项。
const APPROVAL_WAIT: Duration = Duration::from_secs(300);

/// 界面展示的审批目的地；`Local` 不携带任何端点。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ApprovalDestinationView {
    pub kind: String,
    pub endpoint: Option<String>,
}

/// 仅展示来源与制品摘要，不携带插件内部实现或参数。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ApprovalPluginView {
    pub identity: String,
    pub artifact_sha256: String,
}

/// 推送给界面的审批事实。字段名保持稳定，文案由界面消息目录根据结构化值生成。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ApprovalRequestView {
    pub request_id: String,
    pub action_id: String,
    pub destination: ApprovalDestinationView,
    pub data_scope: String,
    pub resource: String,
    pub plugin: Option<ApprovalPluginView>,
    pub risk: Option<String>,
    pub policy_revision: Option<u64>,
    pub binding_sha256: String,
}

/// 审批结果事件；界面据此把卡片切换到已批准、拒绝、系统确认失败或超时。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ApprovalResolvedView {
    pub request_id: String,
    pub outcome: String,
    pub decision: Option<String>,
}

/// 纯数据转换：测试可直接验证不会把 payload 或凭据带入界面。
pub fn approval_view(
    request_id: &str,
    action: &PreparedAction,
    evaluation: &PolicyEvaluation,
) -> ApprovalRequestView {
    let facts = action.facts();
    let destination = match &facts.target.destination {
        ActionDestination::Local => ApprovalDestinationView {
            kind: "local".to_owned(),
            endpoint: None,
        },
        ActionDestination::Https(endpoint) => ApprovalDestinationView {
            kind: "https".to_owned(),
            endpoint: Some(endpoint.as_str().to_owned()),
        },
    };
    let data_scope = match facts.target.data_scope {
        DataScope::Public => "public",
        DataScope::AgentPrivate => "agent_private",
        DataScope::Sensitive => "sensitive",
    }
    .to_owned();
    let risk = evaluation
        .risk()
        .map(|risk| match risk {
            RiskLevel::L1 => "l1",
            RiskLevel::L2 => "l2",
            RiskLevel::L3 => "l3",
        })
        .map(str::to_owned);
    ApprovalRequestView {
        request_id: request_id.to_owned(),
        action_id: facts.action_id.as_str().to_owned(),
        destination,
        data_scope,
        resource: facts.target.resource.reference().to_owned(),
        plugin: facts
            .target
            .plugin
            .as_ref()
            .map(|plugin| ApprovalPluginView {
                identity: plugin.identity().to_owned(),
                artifact_sha256: plugin.artifact_sha256().to_owned(),
            }),
        risk,
        policy_revision: evaluation.policy_revision().map(|revision| revision.get()),
        binding_sha256: action.binding().sha256().to_owned(),
    }
}

struct PendingGuard {
    coordinator: Arc<ApprovalCoordinator>,
    request_id: String,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        // Future 被取消或超时后，清理仍在等待的发送端；迟到的界面响应会被拒绝。
        self.coordinator.remove(&self.request_id);
    }
}

/// 进程内的待审批表：每个请求只允许被解决一次，取消时自动移除。
#[derive(Default)]
pub struct ApprovalCoordinator {
    pending: Mutex<HashMap<String, oneshot::Sender<ApprovalChoice>>>,
}

impl ApprovalCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    fn register(self: &Arc<Self>) -> (String, oneshot::Receiver<ApprovalChoice>, PendingGuard) {
        let request_id = Uuid::now_v7().to_string();
        let (sender, receiver) = oneshot::channel();
        if let Ok(mut pending) = self.pending.lock() {
            pending.insert(request_id.clone(), sender);
        }
        let guard = PendingGuard {
            coordinator: Arc::clone(self),
            request_id: request_id.clone(),
        };
        (request_id, receiver, guard)
    }

    fn remove(&self, request_id: &str) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(request_id);
        }
    }

    /// 把界面选择送回等待中的审批；重复响应、过期或未知请求返回 false。
    pub fn resolve(&self, request_id: &str, choice: ApprovalChoice) -> bool {
        let sender = self
            .pending
            .lock()
            .ok()
            .and_then(|mut pending| pending.remove(request_id));
        match sender {
            Some(sender) => sender.send(choice).is_ok(),
            None => false,
        }
    }

    #[cfg(test)]
    pub fn pending_count(&self) -> usize {
        self.pending
            .lock()
            .map(|pending| pending.len())
            .unwrap_or(0)
    }
}

/// Tauri 审批实现：先把结构化动作事实推送给界面，再等待 Deny/Once/Session，最后做系统确认。
pub struct TauriApprovalConfirmation {
    app: AppHandle,
    coordinator: Arc<ApprovalCoordinator>,
    presence: Arc<dyn UserConfirmation>,
}

impl TauriApprovalConfirmation {
    pub fn new(
        app: AppHandle,
        coordinator: Arc<ApprovalCoordinator>,
        presence: Arc<dyn UserConfirmation>,
    ) -> Self {
        Self {
            app,
            coordinator,
            presence,
        }
    }

    fn emit_resolved(&self, request_id: &str, outcome: &str, decision: Option<&str>) {
        let _ = self.app.emit(
            "approval-resolved",
            ApprovalResolvedView {
                request_id: request_id.to_owned(),
                outcome: outcome.to_owned(),
                decision: decision.map(str::to_owned),
            },
        );
    }
}

#[async_trait]
impl UserConfirmation for TauriApprovalConfirmation {
    async fn confirm(
        &self,
        action: &PreparedAction,
        evaluation: &PolicyEvaluation,
    ) -> Result<ApprovalChoice, ()> {
        let (request_id, receiver, _guard) = self.coordinator.register();
        let view = approval_view(&request_id, action, evaluation);
        if self.app.emit("approval-requested", &view).is_err() {
            // 没有界面可询问时 fail closed；等待项由 guard 自动清理。
            return Err(());
        }
        let choice = match timeout(APPROVAL_WAIT, receiver).await {
            Ok(Ok(choice)) => choice,
            _ => {
                self.emit_resolved(&request_id, "expired", None);
                return Err(());
            }
        };
        match choice {
            ApprovalChoice::Deny => {
                self.emit_resolved(&request_id, "denied", None);
                Ok(ApprovalChoice::Deny)
            }
            ApprovalChoice::Once | ApprovalChoice::Session => {
                match self.presence.confirm(action, evaluation).await {
                    Ok(_) => {
                        let decision = if choice == ApprovalChoice::Session {
                            "session"
                        } else {
                            "once"
                        };
                        self.emit_resolved(&request_id, "approved", Some(decision));
                        Ok(choice)
                    }
                    Err(()) => {
                        self.emit_resolved(&request_id, "device_failed", None);
                        Err(())
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_app::security::prepare_action;
    use agent_core::identity::{AgentDid, DeviceId, TaskId, UserId};
    use agent_core::security::policy::{LocalPolicy, SubjectTrust};
    use agent_core::security::{
        ActionContext, ActionFacts, ActionId, ActionProposal, ActionResource, ActionTarget,
        HttpsEndpoint,
    };
    use serde_json::json;

    const POLICY: &str = r#"{
      "schema_version": 1,
      "revision": 7,
      "rules": [
        {"action_id": "model.invoke", "destination": "https://provider.example/chat", "max_data_scope": "agent_private"}
      ]
    }"#;

    fn prepared() -> (PreparedAction, PolicyEvaluation) {
        let policy = LocalPolicy::load(Some(POLICY));
        let agent = AgentDid::try_from("did:web:local.soma".to_owned()).unwrap();
        let facts = ActionFacts {
            action_id: ActionId::try_from("model.invoke".to_owned()).unwrap(),
            context: ActionContext {
                owner: UserId::from(Uuid::from_u128(1)),
                agent_did: agent.clone(),
                device: DeviceId::from(Uuid::from_u128(2)),
                task: TaskId::from(Uuid::from_u128(3)),
                request_id: Uuid::from_u128(4),
                attempt_id: Uuid::from_u128(5),
            },
            target: ActionTarget {
                resource: ActionResource::new(agent, "provider/deepseek".to_owned()).unwrap(),
                data_scope: DataScope::AgentPrivate,
                destination: ActionDestination::Https(
                    HttpsEndpoint::try_from("https://provider.example/chat").unwrap(),
                ),
                plugin: None,
            },
            policy_revision: policy.revision().unwrap(),
        };
        let proposal: ActionProposal =
            serde_json::from_value(json!({"action_id": "model.invoke"})).unwrap();
        let action = prepare_action(
            proposal,
            facts,
            json!({"payload": {"messages": [{"content": "private prompt"}]}, "credential_reference": "secret-reference"}),
        )
        .unwrap();
        let evaluation = policy.evaluate(&action, SubjectTrust::Verified, None);
        (action, evaluation)
    }

    #[test]
    fn approval_view_uses_exact_action_facts_without_parameters() {
        let (action, evaluation) = prepared();
        let view = approval_view("req-1", &action, &evaluation);
        assert_eq!(view.request_id, "req-1");
        assert_eq!(view.action_id, "model.invoke");
        assert_eq!(view.destination.kind, "https");
        assert_eq!(
            view.destination.endpoint.as_deref(),
            Some("https://provider.example/chat")
        );
        assert_eq!(view.data_scope, "agent_private");
        assert_eq!(view.resource, "provider/deepseek");
        assert_eq!(view.risk.as_deref(), Some("l2"));
        assert_eq!(view.policy_revision, Some(7));
        assert_eq!(view.binding_sha256, action.binding().sha256());
        let encoded = serde_json::to_string(&view).unwrap();
        assert!(!encoded.contains("private prompt"));
        assert!(!encoded.contains("secret-reference"));
    }

    #[test]
    fn coordinator_resolves_once_and_rejects_late_or_unknown_requests() {
        let coordinator = Arc::new(ApprovalCoordinator::new());
        let (request_id, mut receiver, _guard) = coordinator.register();
        assert_eq!(coordinator.pending_count(), 1);
        assert!(coordinator.resolve(&request_id, ApprovalChoice::Session));
        assert_eq!(coordinator.pending_count(), 0);
        assert_eq!(receiver.try_recv(), Ok(ApprovalChoice::Session));
        assert!(!coordinator.resolve(&request_id, ApprovalChoice::Deny));
        assert!(!coordinator.resolve("missing", ApprovalChoice::Once));
    }

    #[test]
    fn dropping_a_pending_approval_clears_the_waiting_sender() {
        let coordinator = Arc::new(ApprovalCoordinator::new());
        let (request_id, receiver, guard) = coordinator.register();
        assert_eq!(coordinator.pending_count(), 1);
        drop(receiver);
        drop(guard);
        assert_eq!(coordinator.pending_count(), 0);
        assert!(!coordinator.resolve(&request_id, ApprovalChoice::Once));
    }

    #[tokio::test]
    async fn resolve_unblocks_a_waiting_approval_once() {
        let coordinator = Arc::new(ApprovalCoordinator::new());
        let (request_id, receiver, _guard) = coordinator.register();
        let resolver = Arc::clone(&coordinator);
        let responder = tokio::spawn(async move {
            tokio::task::yield_now().await;
            assert!(resolver.resolve(&request_id, ApprovalChoice::Deny));
        });
        let choice = timeout(Duration::from_secs(5), receiver)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(choice, ApprovalChoice::Deny);
        responder.await.unwrap();
    }
}
