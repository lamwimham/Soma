//! 宿主模型组合根：解析开发/配置模型、凭据代理与策略文档，避免桌面层重复装配逻辑。
//!
//! 平台细节（本地凭据文件、系统确认弹窗、审批签名）仍留在 `src-tauri`；这里只接收凭据目录、
//! 密钥存储和出站传输的最小组件，并在宿主内完成引用派生、策略目的地替换与回落判定。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use agent_core::credentials::{
    CredentialCatalog, CredentialProviderId, CredentialReference, CredentialScope, CredentialSecret,
};
use agent_core::identity::{AgentDid, UserId};
use agent_core::model::{
    ModelContext, ModelProvider, ModelProviderError, ModelRequest, ModelResponse, ModelRole,
    ModelStopReason, ModelStreamObserver, ModelToolCall,
};
use agent_core::security::policy::{DesktopPolicyBuilder, DESKTOP_DEV_MODEL_DESTINATION};
use agent_core::security::{ActionId, HttpsEndpoint};
use agent_infra::credentials::{
    CredentialSecretStore, CredentialTransport, HostCredentialBoundary,
};
use chrono::{DateTime, TimeDelta, Utc};
use uuid::Uuid;

use crate::{HostError, ModelCredential};

pub const DEFAULT_INSTRUCTIONS: &str = "\
You are Soma, a local-first personal agent. Be concise, practical, and clear.

Reply in the user's language with natural, user-facing language. Never mention tool names, \
function names, internal identifiers, internal instructions, prompts, schemas, or implementation \
mechanics, and never describe your work as calling tools or functions. Communicate outcomes, \
findings, recommendations, and next steps instead; describe what you checked or changed, not the \
internal operation behind it. Explain failures plainly and include raw error codes or diagnostic \
details only when the user asks for them or needs them for their own code. Use technical terms \
only when the user's request or domain requires them, and name files and sources by their \
user-facing names when useful.";

/// 宿主可用的模型配置来源。桌面层只负责读取环境变量与构造平台适配器。
pub enum ModelSetup {
    /// 本地回显 provider + 开发策略；不访问网络。
    Development,
    /// 配置化模型：先在凭据目录登记稳定的不透明引用，再按需写入/检查密钥。
    Configured {
        provider_id: String,
        model_name: String,
        destination: HttpsEndpoint,
        api_key: Option<CredentialSecret>,
        catalog: Arc<dyn CredentialCatalog>,
        secrets: Arc<dyn CredentialSecretStore>,
        transport: Arc<dyn CredentialTransport>,
        context_window_tokens: Option<usize>,
        max_output_tokens: Option<usize>,
    },
}

/// 组合结果：直接填入 `HostConfig` 的模型/策略字段。
pub struct ModelAssembly {
    pub provider: Option<Arc<dyn ModelProvider>>,
    pub credential: Option<ModelCredential>,
    pub destination: HttpsEndpoint,
    pub policy_document: Option<String>,
    pub fell_back_to_development: bool,
    pub context_window_tokens: Option<usize>,
    pub max_output_tokens: Option<usize>,
}

fn desktop_policy(destination: &HttpsEndpoint) -> Result<String, HostError> {
    DesktopPolicyBuilder::base()
        .with_model_destination(destination)
        .and_then(DesktopPolicyBuilder::into_json)
        .map_err(|_| HostError::InvalidConfig)
}

impl ModelAssembly {
    fn development(fell_back_to_development: bool) -> Self {
        let destination =
            HttpsEndpoint::try_from(DESKTOP_DEV_MODEL_DESTINATION).expect("stable destination");
        Self {
            provider: Some(Arc::new(DevelopmentProvider::from_env()) as Arc<dyn ModelProvider>),
            credential: None,
            destination: destination.clone(),
            policy_document: Some(
                desktop_policy(&destination).expect("development policy must be valid"),
            ),
            fell_back_to_development,
            context_window_tokens: None,
            max_output_tokens: None,
        }
    }
}

/// 装配模型提供方、凭据代理与策略文档。
///
/// 配置化模型只有在密钥已可由平台存储解析（本次写入或此前已持久化）时才启用；否则显式回落
/// 到开发 provider，并通过 `fell_back_to_development` 让调用方记录告警。
pub fn assemble_model(
    setup: ModelSetup,
    owner: UserId,
    agent_did: &AgentDid,
    clock: Arc<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync>,
) -> Result<ModelAssembly, HostError> {
    let ModelSetup::Configured {
        provider_id,
        model_name,
        destination,
        api_key,
        catalog,
        secrets,
        transport,
        context_window_tokens,
        max_output_tokens,
    } = setup
    else {
        return Ok(ModelAssembly::development(false));
    };
    if context_window_tokens == Some(0)
        || max_output_tokens == Some(0)
        || context_window_tokens.is_some_and(|window| window > 10_000_000)
        || max_output_tokens.is_some_and(|output| output > 1_000_000)
        || matches!(
            (context_window_tokens, max_output_tokens),
            (Some(window), Some(output)) if window <= output
        )
    {
        return Err(HostError::InvalidConfig);
    }
    let now = clock().ok_or(HostError::ClockUnavailable)?;
    let scope = CredentialScope::new(
        owner,
        agent_did.clone(),
        ActionId::try_from("model.invoke".to_owned()).map_err(|_| HostError::InvalidConfig)?,
        CredentialProviderId::try_from(provider_id.clone())
            .map_err(|_| HostError::InvalidConfig)?,
        destination.clone(),
        now - TimeDelta::minutes(1),
        now + TimeDelta::days(365),
    )
    .map_err(|_| HostError::InvalidConfig)?;
    // 稳定 ID：同一提供方与端点复用同一个本地凭据条目。
    let credential_id = Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("{provider_id}|{}", destination.as_str()).as_bytes(),
    );
    let reference = CredentialReference::from_parts(credential_id, scope);
    catalog
        .register(&reference)
        .map_err(|_| HostError::InvalidConfig)?;
    let provisioned = match &api_key {
        Some(secret) => {
            secrets
                .store_secret(&reference, secret)
                .map_err(|_| HostError::InvalidConfig)?;
            true
        }
        None => false,
    };
    if !(provisioned || secrets.load_secret(&reference).is_ok()) {
        return Ok(ModelAssembly::development(true));
    }
    let proxy = Arc::new(HostCredentialBoundary::new(
        catalog,
        secrets,
        transport,
        Arc::clone(&clock),
    ));
    Ok(ModelAssembly {
        provider: None,
        credential: Some(ModelCredential {
            reference,
            proxy,
            model_name,
        }),
        destination: destination.clone(),
        policy_document: Some(desktop_policy(&destination)?),
        fell_back_to_development: false,
        context_window_tokens,
        max_output_tokens,
    })
}

/// 开发用回显 provider：回显最后一条用户消息，不访问网络。
///
/// 仅开发/验收环境可用环境变量驱动本地失败与工具循环：
/// `SOMA_DEV_PROVIDER_FAIL_ONCE=1`、`SOMA_DEV_PROVIDER_DELAY_MS=<ms>`、
/// `SOMA_DEV_PROVIDER_WRITE_FILE=1`、`SOMA_DEV_PROVIDER_LOAD_SKILL=<id>`。它们不改变配置化
/// provider 的行为。
struct DevelopmentProvider {
    delay: Option<Duration>,
    fail_once: AtomicBool,
    scripted_write: bool,
    scripted_skill: Option<String>,
}

impl DevelopmentProvider {
    fn from_env() -> Self {
        let delay = std::env::var("SOMA_DEV_PROVIDER_DELAY_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|milliseconds| *milliseconds > 0)
            .map(|milliseconds| Duration::from_millis(milliseconds.min(60_000)));
        let fail_once = environment_flag("SOMA_DEV_PROVIDER_FAIL_ONCE");
        let scripted_write = environment_flag("SOMA_DEV_PROVIDER_WRITE_FILE");
        let scripted_skill = std::env::var("SOMA_DEV_PROVIDER_LOAD_SKILL")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|id| !id.is_empty());
        Self::new(delay, fail_once, scripted_write, scripted_skill)
    }

    fn new(
        delay: Option<Duration>,
        fail_once: bool,
        scripted_write: bool,
        scripted_skill: Option<String>,
    ) -> Self {
        Self {
            delay,
            fail_once: AtomicBool::new(fail_once),
            scripted_write,
            scripted_skill,
        }
    }
}

fn environment_flag(name: &str) -> bool {
    matches!(
        std::env::var(name).as_deref(),
        Ok("1") | Ok("true") | Ok("yes")
    )
}

#[async_trait::async_trait]
impl ModelProvider for DevelopmentProvider {
    async fn generate(
        &self,
        _context: &ModelContext,
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelProviderError> {
        if let Some(delay) = self.delay {
            tokio::time::sleep(delay).await;
        }
        if self.fail_once.swap(false, Ordering::SeqCst) {
            return Err(ModelProviderError::ProviderUnavailable);
        }
        if self.scripted_write
            && request.tools.iter().any(|tool| tool.name == "write_file")
            && request
                .messages
                .last()
                .is_some_and(|message| message.role == ModelRole::User)
        {
            return Ok(ModelResponse {
                reasoning: String::new(),
                text: String::new(),
                tool_calls: vec![ModelToolCall {
                    call_id: format!("dev-write-file-{}", Uuid::new_v4()),
                    name: "write_file".to_owned(),
                    arguments: serde_json::json!({
                        "path": "dev-acceptance.txt",
                        "content": "dev-ok",
                    }),
                }],
                stop_reason: ModelStopReason::ToolCalls,
                usage: None,
            });
        }
        if let Some(id) = &self.scripted_skill {
            if request.tools.iter().any(|tool| tool.name == "load_skill")
                && request
                    .messages
                    .last()
                    .is_some_and(|message| message.role == ModelRole::User)
            {
                return Ok(ModelResponse {
                    reasoning: String::new(),
                    text: String::new(),
                    tool_calls: vec![ModelToolCall {
                        call_id: format!("dev-load-skill-{}", Uuid::new_v4()),
                        name: "load_skill".to_owned(),
                        arguments: serde_json::json!({"id": id}),
                    }],
                    stop_reason: ModelStopReason::ToolCalls,
                    usage: None,
                });
            }
        }
        let text = request
            .messages
            .iter()
            .rev()
            .find(|message| message.role == ModelRole::User)
            .map(|message| message.text.clone())
            .unwrap_or_default();
        Ok(ModelResponse {
            reasoning: String::new(),
            text: format!("Development provider reply: {text}"),
            tool_calls: Vec::new(),
            stop_reason: ModelStopReason::EndTurn,
            usage: None,
        })
    }

    async fn generate_stream(
        &self,
        context: &ModelContext,
        request: &ModelRequest,
        observer: &dyn ModelStreamObserver,
    ) -> Result<ModelResponse, ModelProviderError> {
        let response = self.generate(context, request).await?;
        let mut chunk = String::new();
        for character in response.text.chars() {
            chunk.push(character);
            if chunk.chars().count() >= 12 {
                observer.on_text_delta(&chunk);
                chunk.clear();
            }
        }
        if !chunk.is_empty() {
            observer.on_text_delta(&chunk);
        }
        Ok(response)
    }

    fn supports_tool_calls(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use agent_core::identity::{DeviceId, TaskId};
    use agent_core::model::{ModelMessage, ModelToolDefinition};
    use agent_core::security::policy::DESKTOP_POLICY_BASE_REVISION;
    use serde_json::json;

    #[test]
    fn development_policy_carries_workspace_script_and_read_actions() {
        use agent_core::security::policy::{LocalPolicy, RiskLevel, SubjectTrust};
        use agent_core::security::{
            ActionContext, ActionDestination, ActionFacts, ActionResource, ActionTarget, DataScope,
            PolicyDecision, PolicyReason, PreparedAction,
        };

        let dev_policy =
            desktop_policy(&HttpsEndpoint::try_from(DESKTOP_DEV_MODEL_DESTINATION).unwrap())
                .unwrap();
        let policy = LocalPolicy::load(Some(&dev_policy));
        assert_eq!(
            policy.revision().unwrap().get(),
            DESKTOP_POLICY_BASE_REVISION
        );
        let agent_did = AgentDid::try_from("did:web:agent.example".to_owned()).unwrap();
        let facts = ActionFacts {
            action_id: ActionId::try_from("workspace.script".to_owned()).unwrap(),
            context: ActionContext {
                owner: Uuid::from_u128(1).into(),
                agent_did: agent_did.clone(),
                device: DeviceId::from(Uuid::from_u128(2)),
                task: TaskId::from(Uuid::from_u128(3)),
                request_id: Uuid::from_u128(4),
                attempt_id: Uuid::from_u128(5),
            },
            target: ActionTarget {
                resource: ActionResource::new(agent_did.clone(), "workspace/script".to_owned())
                    .unwrap(),
                data_scope: DataScope::AgentPrivate,
                destination: ActionDestination::Local,
                plugin: None,
            },
            policy_revision: DESKTOP_POLICY_BASE_REVISION.try_into().unwrap(),
        };
        let action = PreparedAction::new(facts, json!({})).unwrap();
        let evaluation = policy.evaluate(&action, SubjectTrust::Verified, None);
        assert_eq!(evaluation.decision(), PolicyDecision::RequireApproval);
        assert_eq!(evaluation.reason(), PolicyReason::ApprovalRequiredByPolicy);
        assert_eq!(evaluation.risk(), Some(RiskLevel::L2));

        for (action_id, resource) in [
            ("workspace.read", "workspace/file"),
            ("workspace.glob", "workspace/search"),
            ("workspace.grep", "workspace/search"),
            ("workspace.list_scripts", "workspace/scripts"),
            ("trip.read", "trip/list"),
            ("trip.write", "trip/dossier"),
            ("session.read", "session/history"),
        ] {
            let read_facts = ActionFacts {
                action_id: ActionId::try_from(action_id.to_owned()).unwrap(),
                context: ActionContext {
                    owner: Uuid::from_u128(1).into(),
                    agent_did: agent_did.clone(),
                    device: DeviceId::from(Uuid::from_u128(2)),
                    task: TaskId::from(Uuid::from_u128(3)),
                    request_id: Uuid::from_u128(4),
                    attempt_id: Uuid::from_u128(5),
                },
                target: ActionTarget {
                    resource: ActionResource::new(agent_did.clone(), resource.to_owned()).unwrap(),
                    data_scope: DataScope::AgentPrivate,
                    destination: ActionDestination::Local,
                    plugin: None,
                },
                policy_revision: DESKTOP_POLICY_BASE_REVISION.try_into().unwrap(),
            };
            let read_action = PreparedAction::new(read_facts, json!({})).unwrap();
            let read_evaluation = policy.evaluate(&read_action, SubjectTrust::Verified, None);
            assert_eq!(
                read_evaluation.decision(),
                PolicyDecision::Allow,
                "{action_id}"
            );
            assert_eq!(
                read_evaluation.reason(),
                PolicyReason::AllowedByPolicy,
                "{action_id}"
            );
            assert_eq!(read_evaluation.risk(), Some(RiskLevel::L1), "{action_id}");
        }
    }

    #[derive(Default)]
    struct RecordingObserver {
        deltas: Mutex<Vec<String>>,
    }

    impl ModelStreamObserver for RecordingObserver {
        fn on_text_delta(&self, delta: &str) {
            self.deltas.lock().unwrap().push(delta.to_owned());
        }
    }

    fn context() -> ModelContext {
        ModelContext {
            agent_did: AgentDid::try_from("did:web:agent.example".to_owned()).unwrap(),
            device_id: DeviceId::from(Uuid::from_u128(2)),
            task_id: TaskId::from(Uuid::from_u128(3)),
            max_response_bytes: 32 * 1024,
        }
    }

    fn user_request(tools: bool) -> ModelRequest {
        ModelRequest {
            messages: vec![ModelMessage {
                role: ModelRole::User,
                text: "hello".to_owned(),
                tool_call_id: None,
                tool_calls: Vec::new(),
            }],
            tools: if tools {
                vec![ModelToolDefinition {
                    name: "write_file".to_owned(),
                    description: String::new(),
                    input_schema: json!({}),
                }]
            } else {
                Vec::new()
            },
            max_tokens: None,
        }
    }

    #[tokio::test]
    async fn development_provider_fails_once_then_recovers() {
        let provider = DevelopmentProvider::new(None, true, false, None);
        let request = user_request(false);
        assert!(matches!(
            provider.generate(&context(), &request).await,
            Err(ModelProviderError::ProviderUnavailable)
        ));
        let response = provider.generate(&context(), &request).await.unwrap();
        assert_eq!(response.text, "Development provider reply: hello");
        assert!(response.tool_calls.is_empty());
    }

    #[tokio::test]
    async fn development_provider_can_emit_a_scripted_write_then_final_text() {
        let provider = DevelopmentProvider::new(None, false, true, None);
        let mut request = user_request(true);
        let response = provider.generate(&context(), &request).await.unwrap();
        assert_eq!(response.stop_reason, ModelStopReason::ToolCalls);
        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(response.tool_calls[0].name, "write_file");
        assert_eq!(
            response.tool_calls[0].arguments,
            json!({"path": "dev-acceptance.txt", "content": "dev-ok"})
        );

        request.messages.push(ModelMessage {
            role: ModelRole::Tool,
            text: "written".to_owned(),
            tool_call_id: Some("call".to_owned()),
            tool_calls: Vec::new(),
        });
        let response = provider.generate(&context(), &request).await.unwrap();
        assert_eq!(response.stop_reason, ModelStopReason::EndTurn);
        assert!(response.tool_calls.is_empty());
        assert_eq!(response.text, "Development provider reply: hello");
    }

    #[tokio::test]
    async fn development_provider_streams_multiple_text_deltas() {
        let provider = DevelopmentProvider::new(None, false, false, None);
        let request = user_request(false);
        let observer = RecordingObserver::default();
        let response = provider
            .generate_stream(&context(), &request, &observer)
            .await
            .unwrap();
        let deltas = observer.deltas.lock().unwrap().clone();

        assert_eq!(response.text, "Development provider reply: hello");
        assert!(deltas.len() > 1);
        assert_eq!(deltas.concat(), response.text);
    }

    #[tokio::test]
    async fn development_provider_can_emit_a_scripted_skill_load() {
        let provider = DevelopmentProvider::new(None, false, false, Some("cite".to_owned()));
        let mut request = user_request(false);
        request.tools = vec![ModelToolDefinition {
            name: "load_skill".to_owned(),
            description: String::new(),
            input_schema: json!({}),
        }];
        let response = provider.generate(&context(), &request).await.unwrap();
        assert_eq!(response.stop_reason, ModelStopReason::ToolCalls);
        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(response.tool_calls[0].name, "load_skill");
        assert_eq!(response.tool_calls[0].arguments, json!({"id": "cite"}));

        request.messages.push(ModelMessage {
            role: ModelRole::Tool,
            text: "loaded".to_owned(),
            tool_call_id: Some("call".to_owned()),
            tool_calls: Vec::new(),
        });
        let response = provider.generate(&context(), &request).await.unwrap();
        assert_eq!(response.stop_reason, ModelStopReason::EndTurn);
        assert!(response.tool_calls.is_empty());
        assert_eq!(response.text, "Development provider reply: hello");
    }

    #[test]
    fn development_policy_allows_hook_run_with_approval() {
        use agent_core::security::policy::{LocalPolicy, RiskLevel, SubjectTrust};
        use agent_core::security::{
            ActionContext, ActionDestination, ActionFacts, ActionResource, ActionTarget, DataScope,
            PolicyDecision, PolicyReason, PreparedAction,
        };

        let dev_policy =
            desktop_policy(&HttpsEndpoint::try_from(DESKTOP_DEV_MODEL_DESTINATION).unwrap())
                .unwrap();
        let policy = LocalPolicy::load(Some(&dev_policy));
        let agent_did = AgentDid::try_from("did:web:agent.example".to_owned()).unwrap();
        let facts = ActionFacts {
            action_id: ActionId::try_from("hook.run".to_owned()).unwrap(),
            context: ActionContext {
                owner: Uuid::from_u128(1).into(),
                agent_did: agent_did.clone(),
                device: DeviceId::from(Uuid::from_u128(2)),
                task: TaskId::from(Uuid::from_u128(3)),
                request_id: Uuid::from_u128(4),
                attempt_id: Uuid::from_u128(5),
            },
            target: ActionTarget {
                resource: ActionResource::new(agent_did, "pre_tool_use/command".to_owned())
                    .unwrap(),
                data_scope: DataScope::AgentPrivate,
                destination: ActionDestination::Local,
                plugin: None,
            },
            policy_revision: DESKTOP_POLICY_BASE_REVISION.try_into().unwrap(),
        };
        let action = PreparedAction::new(facts, json!({})).unwrap();
        let evaluation = policy.evaluate(&action, SubjectTrust::Verified, None);
        assert_eq!(evaluation.decision(), PolicyDecision::RequireApproval);
        assert_eq!(evaluation.reason(), PolicyReason::ApprovalRequiredByPolicy);
        assert_eq!(evaluation.risk(), Some(RiskLevel::L2));
    }
}
