//! Tauri IPC 命令：只做输入校验、用例调用与展示数据映射。

use std::collections::BTreeMap;
use std::sync::Arc;

use agent_app::agent::{AgentLoopError, Cancellation};
use agent_app::catalog::Translator;
use agent_app::skill::{SkillLoadError, SkillResolveError};
use agent_core::conversation::{
    ConversationMessage, ConversationStoreError, DispatchRecord, ExecutionState, ExecutionStop,
    MessageBody, ToolCallRecord, ToolOutcome, TurnInput,
};
use agent_core::identity::ExecutionId;
use agent_core::mcp::{McpConnectionState, McpServerCatalog, McpServerId};
use agent_core::memory::{MemoryId, MemoryItem, MemoryKind, MemoryProvenance, MemoryQuery};
use agent_core::model::{ModelProviderError, ModelStreamObserver};
use agent_core::security::PermissionMode;
use agent_core::skill::{SkillId, SkillScope};
use agent_host::{DesktopHost, HostError};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use uuid::Uuid;

use crate::approval::ApprovalChoice;
use crate::desktop::{AppState, ProviderInput, ProviderStatus};

const UI_KEYS: &[&str] = &[
    "app.title",
    "action.send",
    "action.retry",
    "action.cancel",
    "action.search",
    "action.save",
    "action.inspect",
    "action.delete",
    "action.hide",
    "conversation.empty",
    "conversation.restarted",
    "conversation.restore_failed",
    "timeline.model_response",
    "timeline.status.completed",
    "timeline.status.failed",
    "timeline.status.cancelled",
    "timeline.status.timed_out",
    "memory.saved",
    "memory.deleted",
    "memory.inspect_empty",
    "memory.scope",
    "skill.loaded",
    "skill.not_found",
    "skill.duplicate",
    "status.ready",
    "status.thinking",
    "ui.timeline_empty",
    "ui.memory_placeholder",
    "ui.memory_capture_placeholder",
    "ui.memory.title",
    "ui.memory.eyebrow",
    "ui.memory.subtitle",
    "ui.memory.initial",
    "ui.memory_empty",
    "ui.memory.need_query",
    "ui.memory.need_content",
    "ui.memory.hide",
    "ui.memory.confirm_delete",
    "ui.memory.updated",
    "ui.memory.source",
    "ui.memory.id",
    "ui.skill_empty",
    "ui.skills.title",
    "ui.skills.eyebrow",
    "ui.skills.subtitle",
    "ui.skills.refresh",
    "ui.skills.refreshed",
    "ui.skills.refresh_failed",
    "ui.skills.load_failed",
    "ui.skills.version",
    "ui.skills.scope",
    "ui.skills.digest",
    "ui.skills.body",
    "ui.mcp.title",
    "ui.mcp.eyebrow",
    "ui.mcp.subtitle",
    "ui.mcp.config_hint",
    "ui.mcp.refresh",
    "ui.mcp.empty",
    "ui.mcp.connect",
    "ui.mcp.disconnect",
    "ui.mcp.retry",
    "ui.mcp.error",
    "ui.mcp.server",
    "ui.mcp.version",
    "ui.mcp.transport",
    "ui.mcp.capabilities",
    "ui.mcp.no_capabilities",
    "ui.mcp.state.configured",
    "ui.mcp.state.connecting",
    "ui.mcp.state.ready",
    "ui.mcp.state.needs_auth",
    "ui.mcp.state.failed",
    "ui.mcp.state.disabled",
    "ui.mcp.kind.tool",
    "ui.mcp.kind.resource",
    "ui.mcp.kind.prompt",
    "ui.mcp.kind.skill",
    "ui.memory_saved_hint",
    "ui.retry_hint",
    "error.provider_unavailable",
    "error.credential_unavailable",
    "error.storage_unavailable",
    "error.policy_denied",
    "error.approval_required",
    "error.approval_rejected",
    "error.approval_expired",
    "error.changed_scope",
    "error.stale_policy",
    "error.timeout",
    "error.cancelled",
    "error.unknown_outcome",
    "error.audit_unavailable",
    "error.model_denied",
    "error.execution_in_progress",
    "error.round_limit",
    "error.context_budget",
    "error.response_limit",
    "error.empty_reply",
    "error.invalid_input",
    "error.generic",
    "error.setup_required",
    "error.interrupted",
    "action.stop",
    "data_scope.public",
    "data_scope.agent_private",
    "data_scope.sensitive",
    "ui.setup.aside_eyebrow",
    "ui.setup.aside_title",
    "ui.setup.aside_body",
    "ui.setup.eyebrow",
    "ui.setup.title",
    "ui.setup.lede",
    "ui.setup.provider",
    "ui.setup.provider_value",
    "ui.setup.endpoint",
    "ui.setup.model",
    "ui.setup.api_key",
    "ui.setup.key_placeholder",
    "ui.setup.note",
    "ui.setup.connect",
    "ui.setup.connecting",
    "ui.setup.echo",
    "ui.setup.echo_hint",
    "ui.setup.error_key",
    "ui.setup.error_connect",
    "ui.setup.foot",
    "ui.boot.failed",
    "ui.chat.room",
    "ui.chat.empty_title",
    "ui.chat.empty_body",
    "ui.chat.placeholder",
    "ui.chat.hint.read_only",
    "ui.chat.hint.workspace_write",
    "ui.chat.hint.full_access",
    "ui.chat.send_hint",
    "ui.turn.stopped",
    "ui.turn.not_run",
    "ui.error.retry_hint",
    "ui.provider.development",
    "ui.provider.unconfigured",
    "ui.results.eyebrow",
    "ui.results.title",
    "ui.results.subtitle",
    "ui.results.section",
    "ui.results.empty",
    "ui.results.kind",
    "ui.results.outcome_result",
    "ui.results.outcome_error",
    "ui.results.preview",
    "ui.results.tool",
    "ui.results.call",
    "ui.results.outcome",
    "ui.results.summary",
    "ui.results.body",
    "ui.results.close",
    "ui.results.view",
    "ui.approval.kicker",
    "ui.approval.generic_title",
    "ui.approval.local_destination",
    "ui.approval.action",
    "ui.approval.destination",
    "ui.approval.scope",
    "ui.approval.plugin",
    "ui.approval.artifact",
    "ui.approval.note",
    "ui.approval.allow_once",
    "ui.approval.allow_session",
    "ui.approval.deny",
    "ui.approval.details_summary",
    "ui.approval.waiting",
    "ui.approval.approved_once",
    "ui.approval.approved_session",
    "ui.approval.denied_title",
    "ui.approval.denied_body",
    "ui.approval.device_failed_title",
    "ui.approval.device_failed_body",
    "ui.approval.expired_title",
    "ui.approval.expired_body",
    "ui.approval.try_again",
    "ui.approval.allowed_once",
    "ui.approval.allowed_session",
    "ui.approval.session_chip",
    "ui.approval.session_revoke",
    "a11y.message_input",
    "a11y.message_list",
    "a11y.send",
    "a11y.working",
    "a11y.results",
    "a11y.provider",
    "a11y.close",
    "a11y.setup",
    "a11y.approval",
    "a11y.result_preview",
    "a11y.stop",
    "a11y.memory",
    "a11y.memory_list",
    "a11y.skills",
    "a11y.skill_list",
    "a11y.mcp",
    "a11y.mcp_list",
    "ui.permissions.label",
    "ui.permissions.read_only",
    "ui.permissions.workspace_write",
    "ui.permissions.full_access",
    "a11y.permission_mode",
];

#[derive(Serialize)]
pub struct Bootstrap {
    pub agent_did: String,
    pub conversation_id: String,
    pub locale: String,
    pub messages: BTreeMap<String, String>,
    pub skills: Vec<SkillView>,
    pub provider: ProviderStatus,
    pub permission_mode: PermissionMode,
}

#[derive(Serialize)]
pub struct SkillView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: Option<String>,
    pub scope: String,
    pub content_digest: String,
}

#[derive(Serialize)]
pub struct SkillContentView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: Option<String>,
    pub scope: String,
    pub content_digest: String,
    pub content: String,
}

#[derive(Serialize)]
pub struct McpCapabilityView {
    pub kind: String,
    pub name: String,
    pub description: String,
}

#[derive(Serialize)]
pub struct McpCatalogView {
    pub server_name: String,
    pub server_version: String,
    pub transport: String,
    pub capabilities: Vec<McpCapabilityView>,
}

#[derive(Serialize)]
pub struct McpServerView {
    pub id: String,
    pub state: String,
    pub catalog: Option<McpCatalogView>,
}

#[derive(Serialize)]
pub struct MemoryView {
    pub memory_id: String,
    pub kind: String,
    pub content: String,
    pub source_ref: Option<String>,
    pub updated_at: String,
}

#[derive(Serialize)]
pub struct ToolView {
    pub call_id: String,
    pub name: String,
    pub outcome: String,
    pub summary: String,
    pub body: Option<String>,
}

#[derive(Serialize)]
pub struct MessageView {
    pub role: String,
    pub text: String,
    pub tool_calls: Vec<ToolView>,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct UiError {
    pub code: String,
    pub message: String,
}

#[derive(Serialize)]
pub struct TurnView {
    pub status: String,
    pub reply: Option<String>,
    pub error: Option<UiError>,
    pub messages: Vec<MessageView>,
}

#[tauri::command]
pub fn bootstrap(state: State<'_, AppState>) -> Bootstrap {
    bootstrap_view(&state)
}

#[tauri::command]
pub fn set_permission_mode(
    state: State<'_, AppState>,
    mode: PermissionMode,
) -> Result<(), UiError> {
    state
        .set_permission_mode(mode)
        .map_err(|error| ui_error(&state, &error))
}

fn bootstrap_view(state: &AppState) -> Bootstrap {
    let mut messages = BTreeMap::new();
    for key in UI_KEYS {
        messages.insert((*key).to_owned(), state.translator.translate(key, &[]));
    }
    Bootstrap {
        agent_did: state.conversation.agent_did.as_str().to_owned(),
        conversation_id: Uuid::from(state.conversation.conversation_id).to_string(),
        locale: state.translator.active_locale().as_str().to_owned(),
        messages,
        skills: skill_views(state),
        provider: state.provider(),
        permission_mode: state.permission_mode(),
    }
}

#[tauri::command]
pub async fn send_message(state: State<'_, AppState>, input: String) -> Result<TurnView, UiError> {
    run_input(state, TurnInput::UserMessage(input.trim().to_owned())).await
}

#[tauri::command]
pub async fn retry_turn(state: State<'_, AppState>) -> Result<TurnView, UiError> {
    let latest = state
        .host()
        .latest_execution(&state.scope())
        .await
        .map_err(|error| ui_error(&state, &error))?;
    match latest.state {
        ExecutionState::Stopped(ExecutionStop::Failed | ExecutionStop::Interrupted) => {
            run_input(state, TurnInput::Retry(latest.execution_id)).await
        }
        _ => Err(UiError {
            code: "invalid_input".to_owned(),
            message: state.translator.translate("error.invalid_input", &[]),
        }),
    }
}

#[tauri::command]
pub fn cancel_turn(state: State<'_, AppState>) {
    if let Some(cancellation) = state.active.lock().ok().and_then(|active| active.clone()) {
        cancellation.cancel();
    }
}

/// 把模型读取路径中的文本增量转发给当前窗口；这里的文本只用于临时展示。
#[derive(Clone, Serialize)]
struct ModelStreamEvent {
    kind: &'static str,
    text: String,
}

struct TauriModelStream {
    app: AppHandle,
}

impl ModelStreamObserver for TauriModelStream {
    fn on_round_started(&self) {
        let _ = self.app.emit(
            "model-stream",
            ModelStreamEvent {
                kind: "reset",
                text: String::new(),
            },
        );
    }

    fn on_text_delta(&self, delta: &str) {
        if delta.is_empty() {
            return;
        }
        let _ = self.app.emit(
            "model-stream",
            ModelStreamEvent {
                kind: "delta",
                text: delta.to_owned(),
            },
        );
    }
}

async fn run_input(state: State<'_, AppState>, input: TurnInput) -> Result<TurnView, UiError> {
    if !state.provider().is_ready() {
        return Err(UiError {
            code: "setup_required".to_owned(),
            message: state.translator.translate("error.setup_required", &[]),
        });
    }
    let cancellation = Cancellation::new();
    if let Ok(mut active) = state.active.lock() {
        *active = Some(cancellation.clone());
    }
    let host = state.host();
    let stream = TauriModelStream {
        app: state.app_handle(),
    };
    let outcome = host
        .run_turn_streaming(
            &state.scope(),
            Uuid::now_v7(),
            input,
            &cancellation,
            &stream,
        )
        .await;
    if let Ok(mut active) = state.active.lock() {
        *active = None;
    }
    let messages = history_views(&host, &state.scope(), &state.translator).await;
    Ok(match outcome {
        Ok(outcome) => TurnView {
            status: execution_status(outcome.execution.state),
            reply: outcome.reply,
            error: None,
            messages,
        },
        Err(error) => TurnView {
            status: "failed".to_owned(),
            reply: None,
            error: Some(ui_error(&state, &error)),
            messages,
        },
    })
}

#[tauri::command]
pub async fn history(state: State<'_, AppState>) -> Result<Vec<MessageView>, UiError> {
    let host = state.host();
    Ok(history_views(&host, &state.scope(), &state.translator).await)
}

#[tauri::command]
pub async fn memory_search(
    state: State<'_, AppState>,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<MemoryView>, UiError> {
    let limit = limit.unwrap_or(5).clamp(1, 100);
    let query = MemoryQuery::new(query.trim().to_owned(), limit).map_err(|_| UiError {
        code: "invalid_input".to_owned(),
        message: state.translator.translate("error.invalid_input", &[]),
    })?;
    let matches = state
        .host()
        .search_memory(query)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(matches
        .into_iter()
        .map(|matched| memory_view(matched.item))
        .collect())
}

#[tauri::command]
pub async fn memory_capture(
    state: State<'_, AppState>,
    content: String,
) -> Result<MemoryView, UiError> {
    let item = state
        .host()
        .capture_memory(
            MemoryKind::Fact,
            content.trim().to_owned(),
            MemoryProvenance::UserAuthored,
            Some("desktop".to_owned()),
        )
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(memory_view(item))
}

#[tauri::command]
pub async fn memory_inspect(
    state: State<'_, AppState>,
    memory_id: String,
) -> Result<MemoryView, UiError> {
    let id = parse_memory_id(&state, &memory_id)?;
    let item = state
        .host()
        .inspect_memory(id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(memory_view(item))
}

#[tauri::command]
pub async fn memory_delete(state: State<'_, AppState>, memory_id: String) -> Result<(), UiError> {
    let id = parse_memory_id(&state, &memory_id)?;
    state
        .host()
        .delete_memory(id)
        .await
        .map_err(|error| ui_error(&state, &error))
}

#[tauri::command]
pub fn list_skills(state: State<'_, AppState>) -> Vec<SkillView> {
    skill_views(&state)
}

#[tauri::command]
pub fn refresh_skills(state: State<'_, AppState>) -> Result<Vec<SkillView>, UiError> {
    state
        .host()
        .refresh_skills()
        .map_err(|error| skill_error(&state, &error))?;
    Ok(skill_views(&state))
}

/// 列出已配置的 MCP 服务器状态与就绪目录。
#[tauri::command]
pub fn mcp_servers(state: State<'_, AppState>) -> Vec<McpServerView> {
    mcp_views(&state.host())
}

#[tauri::command]
pub async fn mcp_connect(
    state: State<'_, AppState>,
    server_id: String,
) -> Result<Vec<McpServerView>, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    let host = state.host();
    host.mcp_connect(&id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_views(&host))
}

#[tauri::command]
pub async fn mcp_disconnect(
    state: State<'_, AppState>,
    server_id: String,
) -> Result<Vec<McpServerView>, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    let host = state.host();
    host.mcp_disconnect(&id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_views(&host))
}

#[tauri::command]
pub async fn mcp_reconnect(
    state: State<'_, AppState>,
    server_id: String,
) -> Result<Vec<McpServerView>, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    let host = state.host();
    host.mcp_reconnect(&id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_views(&host))
}

/// 仅按调用者指定技能读取正文；目录中的来源校验与摘要比对由宿主完成。
#[tauri::command]
pub async fn skill_content(
    state: State<'_, AppState>,
    skill_id: String,
    scope: Option<String>,
) -> Result<SkillContentView, UiError> {
    let id = SkillId::try_from(skill_id).map_err(|_| {
        skill_error(
            &state,
            &HostError::SkillResolve(SkillResolveError::NotFound),
        )
    })?;
    let scope = match scope.as_deref() {
        Some("user") => Some(SkillScope::User),
        Some("project") => Some(SkillScope::Project),
        None => None,
        Some(_) => return Err(invalid_input(&state)),
    };
    let loaded = state
        .host()
        .load_skill(&id, scope)
        .await
        .map_err(|error| skill_error(&state, &error))?;
    Ok(SkillContentView {
        id: loaded.metadata.id.as_str().to_owned(),
        name: loaded.metadata.name,
        description: loaded.metadata.description,
        version: loaded.metadata.version,
        scope: skill_scope_label(loaded.metadata.scope).to_owned(),
        content_digest: loaded.metadata.content_digest,
        content: loaded.content,
    })
}

#[tauri::command]
pub fn translate(
    state: State<'_, AppState>,
    key: String,
    args: Option<BTreeMap<String, String>>,
) -> String {
    let args = args.unwrap_or_default();
    let arguments = args
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect::<Vec<_>>();
    state.translator.translate(&key, &arguments)
}

/// 首启配置：验证模型配置、写入本地凭据/非秘密配置并替换运行时。
#[tauri::command(rename_all = "snake_case")]
pub async fn configure_provider(
    state: State<'_, AppState>,
    input: ProviderInput,
) -> Result<Bootstrap, UiError> {
    state.configure_provider(input).map_err(|_| UiError {
        code: "invalid_input".to_owned(),
        message: state.translator.translate("ui.setup.error_connect", &[]),
    })?;
    Ok(bootstrap_view(&state))
}

/// 开发回显 provider：仅本次运行有效，供无模型端点的本地验证。
#[tauri::command]
pub async fn use_development_provider(state: State<'_, AppState>) -> Result<Bootstrap, UiError> {
    state.use_development_provider().map_err(|_| UiError {
        code: "invalid_input".to_owned(),
        message: state.translator.translate("ui.setup.error_connect", &[]),
    })?;
    Ok(bootstrap_view(&state))
}

fn approval_choice(decision: &str) -> Option<ApprovalChoice> {
    match decision.trim() {
        "deny" => Some(ApprovalChoice::Deny),
        "once" => Some(ApprovalChoice::Once),
        "session" => Some(ApprovalChoice::Session),
        _ => None,
    }
}

/// 界面把用户选择的审批范围送回等待中的审批；随后才进行系统在场确认。
#[tauri::command(rename_all = "snake_case")]
pub fn respond_approval(
    state: State<'_, AppState>,
    request_id: String,
    decision: String,
) -> Result<(), UiError> {
    let choice = approval_choice(&decision).ok_or_else(|| invalid_input(&state))?;
    if request_id.trim().is_empty() || !state.approvals.resolve(request_id.trim(), choice) {
        return Err(UiError {
            code: "approval_expired".to_owned(),
            message: state.translator.translate("error.approval_expired", &[]),
        });
    }
    Ok(())
}

/// 返回当前仍在有效期的会话审批到期时间（RFC 3339）；未开启时为 None。
#[tauri::command]
pub fn approval_session(state: State<'_, AppState>) -> Option<String> {
    state
        .approval_session_until()
        .map(|until| until.to_rfc3339())
}

/// 撤销当前宿主内存中的会话审批；之后相同动作需要重新审批。
#[tauri::command]
pub fn revoke_approval_session(state: State<'_, AppState>) {
    state.revoke_approval_session();
}

fn parse_memory_id(state: &AppState, value: &str) -> Result<MemoryId, UiError> {
    Uuid::parse_str(value)
        .map(MemoryId::from)
        .map_err(|_| UiError {
            code: "invalid_input".to_owned(),
            message: state.translator.translate("error.invalid_input", &[]),
        })
}

fn skill_scope_label(scope: SkillScope) -> &'static str {
    match scope {
        SkillScope::User => "user",
        SkillScope::Project => "project",
    }
}

fn skill_views(state: &AppState) -> Vec<SkillView> {
    state
        .host()
        .skill_summaries()
        .iter()
        .map(|skill| SkillView {
            id: skill.id.as_str().to_owned(),
            name: skill.name.clone(),
            description: skill.description.clone(),
            version: skill.version.clone(),
            scope: skill_scope_label(skill.scope).to_owned(),
            content_digest: skill.content_digest.clone(),
        })
        .collect()
}

fn mcp_state_label(state: McpConnectionState) -> &'static str {
    match state {
        McpConnectionState::Configured => "configured",
        McpConnectionState::Connecting => "connecting",
        McpConnectionState::Ready => "ready",
        McpConnectionState::NeedsAuth => "needs_auth",
        McpConnectionState::Failed => "failed",
        McpConnectionState::Disabled => "disabled",
    }
}

fn mcp_catalog_view(catalog: &McpServerCatalog) -> McpCatalogView {
    McpCatalogView {
        server_name: catalog.server_name.clone(),
        server_version: catalog.server_version.clone(),
        transport: catalog.transport.to_owned(),
        capabilities: catalog
            .capabilities
            .iter()
            .map(|capability| McpCapabilityView {
                kind: capability.kind.as_str().to_owned(),
                name: capability.name.clone(),
                description: capability.description.clone(),
            })
            .collect(),
    }
}

fn mcp_views(host: &DesktopHost) -> Vec<McpServerView> {
    host.mcp_context()
        .servers
        .into_iter()
        .map(|server| McpServerView {
            id: server.server_id.to_string(),
            state: mcp_state_label(server.state).to_owned(),
            catalog: server.catalog.as_ref().map(mcp_catalog_view),
        })
        .collect()
}

fn mcp_server_id(state: &AppState, value: &str) -> Result<McpServerId, UiError> {
    McpServerId::try_from(value).map_err(|_| UiError {
        code: "mcp_error".to_owned(),
        message: state.translator.translate("ui.mcp.error", &[]),
    })
}

fn memory_view(item: MemoryItem) -> MemoryView {
    MemoryView {
        memory_id: Uuid::from(item.memory_id).to_string(),
        kind: match item.kind {
            MemoryKind::Fact => "fact",
            MemoryKind::Preference => "preference",
            MemoryKind::Knowledge => "knowledge",
        }
        .to_owned(),
        content: item.content,
        source_ref: item.source_ref,
        updated_at: item.updated_at.to_rfc3339(),
    }
}

async fn history_views(
    host: &Arc<DesktopHost>,
    scope: &agent_core::conversation::ConversationScope,
    translator: &Translator,
) -> Vec<MessageView> {
    host.history(scope, None, 100)
        .await
        .map(|messages| {
            messages
                .iter()
                .map(|message| message_view(message, translator))
                .collect()
        })
        .unwrap_or_default()
}

fn message_view(message: &ConversationMessage, translator: &Translator) -> MessageView {
    match &message.body {
        MessageBody::User(text) => MessageView {
            role: "user".to_owned(),
            text: text.clone(),
            tool_calls: Vec::new(),
            created_at: message.created_at.to_rfc3339(),
        },
        MessageBody::Assistant { text, tool_calls } => MessageView {
            role: "assistant".to_owned(),
            text: text.clone().unwrap_or_default(),
            tool_calls: tool_calls
                .iter()
                .map(|record| tool_view(record, translator))
                .collect(),
            created_at: message.created_at.to_rfc3339(),
        },
    }
}

fn tool_view(record: &ToolCallRecord, translator: &Translator) -> ToolView {
    let summary = tool_summary(translator, &record.name, &record.outcome);
    let (outcome, body) = match &record.outcome {
        ToolOutcome::Result { value } => {
            let encoded = serde_json::to_string(value).unwrap_or_default();
            let body = if encoded.len() > 4000 {
                format!("{}…", &encoded[..4000])
            } else {
                encoded
            };
            ("result", Some(body))
        }
        ToolOutcome::Error { code } => ("error", Some(code.clone())),
    };
    ToolView {
        call_id: record.call_id.clone(),
        name: record.name.clone(),
        outcome: outcome.to_owned(),
        summary,
        body,
    }
}

/// 工具结果摘要只使用目录文案与稳定错误码；原始结构化结果仍放在 details 中。
fn tool_summary(translator: &Translator, name: &str, outcome: &ToolOutcome) -> String {
    match outcome {
        ToolOutcome::Result { value } => match name {
            "memory_search" => {
                let count = value
                    .get("matches")
                    .and_then(serde_json::Value::as_array)
                    .map_or(0, Vec::len);
                translator.translate("tool.memory_matches", &[("count", &count.to_string())])
            }
            "load_skill" => {
                let id = value
                    .get("id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                translator.translate("tool.skill_loaded", &[("id", id)])
            }
            "write_file" => {
                let path = value
                    .get("path")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                translator.translate("tool.file_written", &[("path", path)])
            }
            _ => translator.translate("tool.result", &[]),
        },
        ToolOutcome::Error { code } => {
            translator.translate("tool.error", &[("code", code.as_str())])
        }
    }
}

fn execution_status(state: ExecutionState) -> String {
    match state {
        ExecutionState::Running => "running",
        ExecutionState::Completed => "completed",
        ExecutionState::Stopped(ExecutionStop::Failed) => "failed",
        ExecutionState::Stopped(ExecutionStop::Cancelled) => "cancelled",
        ExecutionState::Stopped(ExecutionStop::TimedOut) => "timed_out",
        ExecutionState::Stopped(ExecutionStop::Interrupted) => "interrupted",
    }
    .to_owned()
}

fn skill_error(state: &AppState, error: &HostError) -> UiError {
    let (code, key) = match error {
        HostError::SkillResolve(SkillResolveError::NotFound) => {
            ("skill_not_found", "skill.not_found")
        }
        HostError::SkillResolve(SkillResolveError::Ambiguous) => {
            ("skill_duplicate", "skill.duplicate")
        }
        HostError::SkillLoad(SkillLoadError::SourceChanged) => ("skill_changed", "skill.changed"),
        HostError::SkillLoad(_) => ("skill_unavailable", "ui.skills.load_failed"),
        _ => ("skill_unavailable", "ui.skills.refresh_failed"),
    };
    UiError {
        code: code.to_owned(),
        message: state.translator.translate(key, &[]),
    }
}

fn ui_error(state: &AppState, error: &HostError) -> UiError {
    let (code, key) = match error {
        HostError::Loop(AgentLoopError::Provider(provider)) => match provider {
            ModelProviderError::ProviderUnavailable => {
                ("provider_unavailable", "error.provider_unavailable")
            }
            ModelProviderError::CredentialUnavailable => {
                ("credential_unavailable", "error.credential_unavailable")
            }
            ModelProviderError::InvalidRequest(_) | ModelProviderError::InvalidResponse(_) => {
                ("invalid_input", "error.invalid_input")
            }
            ModelProviderError::UnsupportedCapability => ("invalid_input", "error.invalid_input"),
        },
        HostError::Loop(AgentLoopError::ExecutionInProgress) => {
            ("execution_in_progress", "error.execution_in_progress")
        }
        HostError::Loop(AgentLoopError::RoundLimit) => ("round_limit", "error.round_limit"),
        HostError::Loop(AgentLoopError::ResponseLimit) => {
            ("response_limit", "error.response_limit")
        }
        HostError::Loop(AgentLoopError::ContextBudget) => {
            ("context_budget", "error.context_budget")
        }
        HostError::Loop(AgentLoopError::EmptyReply) => ("empty_reply", "error.empty_reply"),
        HostError::Loop(AgentLoopError::Store(ConversationStoreError::Unavailable))
        | HostError::Conversation(ConversationStoreError::Unavailable) => {
            ("storage_unavailable", "error.storage_unavailable")
        }
        HostError::Loop(AgentLoopError::ModelDenied(_)) => ("model_denied", "error.model_denied"),
        HostError::Audit(_) => ("audit_unavailable", "error.audit_unavailable"),
        HostError::Mcp(_) => ("mcp_error", "ui.mcp.error"),
        _ => ("generic", "error.generic"),
    };
    UiError {
        code: code.to_owned(),
        message: state.translator.translate(key, &[]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_app::catalog::{CatalogError, Translator};

    fn result(value: serde_json::Value) -> ToolOutcome {
        ToolOutcome::Result { value }
    }

    #[test]
    fn every_bootstrap_ui_key_exists_in_the_catalog() {
        let translator = Translator::default();
        for key in UI_KEYS {
            match translator.translate_strict(key, &[]) {
                Ok(_) | Err(CatalogError::MissingArgument) => {}
                Err(error) => panic!("bootstrap key {key} is not usable: {error:?}"),
            }
        }
    }

    #[test]
    fn summarizes_memory_and_skill_outcomes_from_the_catalog() {
        let translator = Translator::default();
        assert_eq!(
            tool_summary(
                &translator,
                "memory_search",
                &result(serde_json::json!({"matches": [{"content": "a"}, {"content": "b"}]}))
            ),
            "2 memory matches"
        );
        assert_eq!(
            tool_summary(
                &translator,
                "load_skill",
                &result(serde_json::json!({"id": "cooking", "content": "Stir."}))
            ),
            "Skill loaded: cooking"
        );
        assert_eq!(
            tool_summary(
                &translator,
                "other",
                &result(serde_json::json!({"ok": true}))
            ),
            "Tool completed."
        );
        assert_eq!(
            tool_summary(
                &translator,
                "write_file",
                &result(serde_json::json!({"path": "notes/todo.txt", "bytes": 5}))
            ),
            "File written: notes/todo.txt"
        );
    }

    #[test]
    fn parses_only_known_approval_decisions() {
        assert_eq!(approval_choice("deny"), Some(ApprovalChoice::Deny));
        assert_eq!(approval_choice("once"), Some(ApprovalChoice::Once));
        assert_eq!(approval_choice("session"), Some(ApprovalChoice::Session));
        assert_eq!(approval_choice(" allow "), None);
        assert_eq!(approval_choice(""), None);
    }

    #[test]
    fn summarizes_errors_with_the_stable_code() {
        let translator = Translator::default();
        assert_eq!(
            tool_summary(
                &translator,
                "memory_search",
                &ToolOutcome::Error {
                    code: "permission_denied".to_owned(),
                }
            ),
            "Tool failed: permission_denied"
        );
    }
}

#[derive(Debug, Serialize, PartialEq)]
pub struct DispatchView {
    pub call_id: String,
    pub tool_name: String,
    pub started_at: String,
    pub outcome: Option<serde_json::Value>,
}

/// 用户对未决派发给出的确认结果；由前端在核对目标状态后提交。
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DispatchResolution {
    Completed { value: serde_json::Value },
    NotExecuted,
    Unknown,
}

fn resolution_outcome(resolution: DispatchResolution) -> ToolOutcome {
    match resolution {
        DispatchResolution::Completed { value } => ToolOutcome::Result { value },
        DispatchResolution::NotExecuted => ToolOutcome::Error {
            code: agent_app::NOT_EXECUTED.to_owned(),
        },
        DispatchResolution::Unknown => ToolOutcome::Error {
            code: agent_app::UNKNOWN_OUTCOME.to_owned(),
        },
    }
}

fn parse_execution_id(state: &AppState, execution_id: &str) -> Result<ExecutionId, UiError> {
    Uuid::parse_str(execution_id)
        .map(ExecutionId::from)
        .map_err(|_| invalid_input(state))
}

fn dispatch_view(record: DispatchRecord) -> DispatchView {
    DispatchView {
        call_id: record.attempt.call_id,
        tool_name: record.attempt.tool_name,
        started_at: record.attempt.started_at.to_rfc3339(),
        outcome: record
            .outcome
            .and_then(|outcome| serde_json::to_value(outcome).ok()),
    }
}

fn invalid_input(state: &AppState) -> UiError {
    UiError {
        code: "invalid_input".to_owned(),
        message: state.translator.translate("error.invalid_input", &[]),
    }
}

/// 列出一次执行的派发记录（pending 与已确认），供恢复界面展示。
#[tauri::command]
pub async fn dispatches(
    state: State<'_, AppState>,
    execution_id: String,
) -> Result<Vec<DispatchView>, UiError> {
    let execution = parse_execution_id(&state, &execution_id)?;
    let records = state
        .host()
        .dispatches(&state.scope(), execution)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(records.into_iter().map(dispatch_view).collect())
}

/// 用用户确认的结果解决一个未决派发，并返回更新后的记录列表。
#[tauri::command]
pub async fn resolve_dispatch(
    state: State<'_, AppState>,
    execution_id: String,
    call_id: String,
    resolution: DispatchResolution,
) -> Result<Vec<DispatchView>, UiError> {
    let execution = parse_execution_id(&state, &execution_id)?;
    if call_id.trim().is_empty() {
        return Err(invalid_input(&state));
    }
    state
        .host()
        .resolve_dispatch(
            &state.scope(),
            execution,
            &call_id,
            resolution_outcome(resolution),
        )
        .await
        .map_err(|error| ui_error(&state, &error))?;
    let records = state
        .host()
        .dispatches(&state.scope(), execution)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(records.into_iter().map(dispatch_view).collect())
}

#[cfg(test)]
mod dispatch_ipc_tests {
    use super::*;
    use chrono::TimeZone;

    fn record(outcome: Option<ToolOutcome>) -> DispatchRecord {
        DispatchRecord {
            attempt: agent_core::conversation::ToolAttempt {
                execution_id: ExecutionId::from(Uuid::from_u128(1)),
                call_id: "call_1".to_owned(),
                tool_name: "echo".to_owned(),
                started_at: chrono::Utc.timestamp_opt(1_800_000_000, 0).unwrap(),
            },
            outcome,
        }
    }

    #[test]
    fn maps_resolutions_to_stable_tool_outcomes() {
        assert_eq!(
            resolution_outcome(DispatchResolution::Completed {
                value: serde_json::json!({"ok": true})
            }),
            ToolOutcome::Result {
                value: serde_json::json!({"ok": true})
            }
        );
        assert_eq!(
            resolution_outcome(DispatchResolution::NotExecuted),
            ToolOutcome::Error {
                code: "not_executed".to_owned()
            }
        );
        assert_eq!(
            resolution_outcome(DispatchResolution::Unknown),
            ToolOutcome::Error {
                code: "unknown_outcome".to_owned()
            }
        );
    }

    #[test]
    fn maps_dispatch_records_with_optional_outcome() {
        let pending = dispatch_view(record(None));
        assert_eq!(pending.call_id, "call_1");
        assert!(pending.outcome.is_none());
        let confirmed = dispatch_view(record(Some(ToolOutcome::Error {
            code: "unknown_outcome".to_owned(),
        })));
        assert_eq!(
            confirmed.outcome,
            Some(serde_json::json!({"kind": "error", "code": "unknown_outcome"}))
        );
    }
}
