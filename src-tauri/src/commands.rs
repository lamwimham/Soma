//! Tauri IPC 命令：只做输入校验、用例调用与展示数据映射。

use std::collections::BTreeMap;
use std::sync::Arc;

use agent_app::agent::{AgentLoopError, Cancellation};
use agent_core::conversation::{
    ConversationMessage, ConversationStoreError, ExecutionState, ExecutionStop, MessageBody,
    ToolCallRecord, ToolOutcome, TurnInput,
};
use agent_core::memory::{MemoryId, MemoryItem, MemoryKind, MemoryProvenance, MemoryQuery};
use agent_core::model::ModelProviderError;
use agent_core::skill::SkillScope;
use agent_host::{DesktopHost, HostError};
use serde::Serialize;
use tauri::State;
use uuid::Uuid;

use crate::desktop::AppState;

const UI_KEYS: &[&str] = &[
    "app.title",
    "action.send",
    "action.retry",
    "action.cancel",
    "action.inspect",
    "action.delete",
    "conversation.empty",
    "conversation.restored",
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
    "ui.skill_empty",
    "ui.memory_empty",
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
];

#[derive(Serialize)]
pub struct Bootstrap {
    pub agent_did: String,
    pub conversation_id: String,
    pub locale: String,
    pub messages: BTreeMap<String, String>,
    pub skills: Vec<SkillView>,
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
    let mut messages = BTreeMap::new();
    for key in UI_KEYS {
        messages.insert((*key).to_owned(), state.translator.translate(key, &[]));
    }
    Bootstrap {
        agent_did: state.conversation.agent_did.as_str().to_owned(),
        conversation_id: Uuid::from(state.conversation.conversation_id).to_string(),
        locale: state.translator.active_locale().as_str().to_owned(),
        messages,
        skills: skill_views(&state),
    }
}

#[tauri::command]
pub async fn send_message(state: State<'_, AppState>, input: String) -> Result<TurnView, UiError> {
    run_input(state, TurnInput::UserMessage(input.trim().to_owned())).await
}

#[tauri::command]
pub async fn retry_turn(state: State<'_, AppState>) -> Result<TurnView, UiError> {
    let latest = state
        .host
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

async fn run_input(state: State<'_, AppState>, input: TurnInput) -> Result<TurnView, UiError> {
    let cancellation = Cancellation::new();
    if let Ok(mut active) = state.active.lock() {
        *active = Some(cancellation.clone());
    }
    let outcome = state
        .host
        .run_turn(&state.scope(), Uuid::now_v7(), input, &cancellation)
        .await;
    if let Ok(mut active) = state.active.lock() {
        *active = None;
    }
    let messages = history_views(&state.host, &state.scope()).await;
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
    Ok(history_views(&state.host, &state.scope()).await)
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
        .host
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
        .host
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
        .host
        .inspect_memory(id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(memory_view(item))
}

#[tauri::command]
pub async fn memory_delete(state: State<'_, AppState>, memory_id: String) -> Result<(), UiError> {
    let id = parse_memory_id(&state, &memory_id)?;
    state
        .host
        .delete_memory(id)
        .await
        .map_err(|error| ui_error(&state, &error))
}

#[tauri::command]
pub fn list_skills(state: State<'_, AppState>) -> Vec<SkillView> {
    skill_views(&state)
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

fn parse_memory_id(state: &AppState, value: &str) -> Result<MemoryId, UiError> {
    Uuid::parse_str(value)
        .map(MemoryId::from)
        .map_err(|_| UiError {
            code: "invalid_input".to_owned(),
            message: state.translator.translate("error.invalid_input", &[]),
        })
}

fn skill_views(state: &AppState) -> Vec<SkillView> {
    state
        .host
        .skill_summaries()
        .iter()
        .map(|skill| SkillView {
            id: skill.id.as_str().to_owned(),
            name: skill.name.clone(),
            description: skill.description.clone(),
            version: skill.version.clone(),
            scope: match skill.scope {
                SkillScope::User => "user".to_owned(),
                SkillScope::Project => "project".to_owned(),
            },
            content_digest: skill.content_digest.clone(),
        })
        .collect()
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
) -> Vec<MessageView> {
    host.history(scope, None, 100)
        .await
        .map(|messages| messages.iter().map(message_view).collect())
        .unwrap_or_default()
}

fn message_view(message: &ConversationMessage) -> MessageView {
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
            tool_calls: tool_calls.iter().map(tool_view).collect(),
            created_at: message.created_at.to_rfc3339(),
        },
    }
}

fn tool_view(record: &ToolCallRecord) -> ToolView {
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
        body,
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
        _ => ("generic", "error.generic"),
    };
    UiError {
        code: code.to_owned(),
        message: state.translator.translate(key, &[]),
    }
}
