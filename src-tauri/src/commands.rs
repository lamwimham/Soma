//! Tauri IPC 命令：只做输入校验、用例调用与展示数据映射。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use agent_app::agent::{AgentLoopError, Cancellation};
use agent_app::catalog::{CatalogError, Translator};
use agent_app::memory::{MemoryDraft, MemoryServiceError};
use agent_app::skill::{SkillLoadError, SkillResolveError};
use agent_app::trip::{TripOperation, DEFAULT_TRIP_QUERY_LIMIT, MAX_TRIP_QUERY_LIMIT};
use agent_core::conversation::{
    assistant_blocks, AssistantBlock, CompactionCheckpoint, ConversationMessage, ConversationScope,
    ConversationStoreError, DispatchRecord, ExecutionState, ExecutionStop, MessageBody,
    ToolCallRecord, ToolOutcome, TurnInput,
};
use agent_core::hook::HookRunRecord;
use agent_core::identity::{ConversationId, ExecutionId, ProjectId, QuestionBatchId, QuestionId};
use agent_core::mcp::{McpConnectionState, McpServerCatalog, McpServerId};
use agent_core::memory::{
    MemoryId, MemoryItem, MemoryKind, MemoryProvenance, MemoryQuery, MemoryScopeKind,
    MemorySensitivity, MemoryStoreError,
};
use agent_core::model::{ModelProviderError, ModelStreamObserver};
use agent_core::project::{Project, ProjectStatus, ProjectStoreError};
use agent_core::question::{
    QuestionAnswer, QuestionReplyOutcome, QuestionResolution, QuestionStoreError, UserQuestion,
};
use agent_core::question_batch::{
    BatchAnswer, BatchAnswers, BatchQuestion, BatchStatus, QuestionBatch,
};
use agent_core::security::PermissionMode;
use agent_core::skill::{SkillId, SkillScope};
use agent_core::trip::{Trip, TripId};
use agent_host::{
    trip_error_ipc, ConfirmedProject, DesktopHost, HostError, ProjectDraft, TerminalError,
    TerminalSnapshot, TripContract, TripDossier,
};
use agent_infra::mcp::{
    McpLoadedRemoteSkill, McpPromptResult, McpRemoteSkill, McpRemoteSkillFileContent,
    McpResourceContent, McpResourceItem,
};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;

use crate::desktop::{ActiveTurn, AppState, ProviderInput, ProviderStatus};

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
    "ui.project.inbox",
    "ui.project.switch",
    "ui.project.switcher_title",
    "ui.project.search_placeholder",
    "ui.project.new",
    "ui.project.new_name",
    "ui.project.pinned",
    "ui.project.recent",
    "ui.project.pin",
    "ui.project.unpin",
    "ui.project.duplicate_name",
    "ui.project.manage",
    "ui.project.name",
    "ui.project.aliases",
    "ui.project.summary",
    "ui.project.save",
    "ui.project.saved",
    "ui.project.archive",
    "ui.project.restore",
    "ui.project.duplicate",
    "ui.project.duplicated",
    "ui.project.delete",
    "ui.project.deleted",
    "ui.project.created",
    "ui.project.archived",
    "ui.project.default",
    "ui.project.confirm_delete",
    "ui.project.merge",
    "ui.project.merge_into",
    "ui.project.confirm_merge",
    "ui.project.merged",
    "ui.project.empty",
    "ui.project.aliases_placeholder",
    "ui.project.name_placeholder",
    "ui.project.summary_placeholder",
    "ui.control.nav.projects",
    "ui.control.projects.eyebrow",
    "ui.control.projects.title",
    "ui.control.projects.subtitle",
    "a11y.project_chip",
    "a11y.project_switcher",
    "a11y.project_search",
    "a11y.project_list",
    "a11y.project_pin",
    "ui.question.title",
    "ui.question.free_text_placeholder",
    "ui.question.submit",
    "ui.question.skip",
    "ui.question.later",
    "ui.question.required",
    "ui.question.answer_value",
    "ui.question.status.answered",
    "ui.question.status.declined",
    "ui.question.status.expired",
    "ui.question.status.cancelled",
    "ui.question.status.pending",
    "ui.question.continuing",
    "ui.question.unavailable",
    "ui.question.batch.title",
    "ui.question.batch.progress",
    "ui.question.batch.progress_saved",
    "ui.question.batch.saving",
    "ui.question.batch.submitted",
    "ui.question.batch.expired",
    "ui.question.batch.cancelled",
    "ui.question.batch.optional",
    "ui.question.batch.optional_hint",
    "ui.question.batch.recommended",
    "ui.question.batch.item_required",
    "ui.question.batch.undo_skip",
    "ui.question.batch.save",
    "ui.question.batch.continue",
    "error.question_conflict",
    "error.question_missing_required",
    "error.memory_not_found",
    "error.memory_invalid_transition",
    "a11y.question_card",
    "a11y.question_answer_input",
    "conversation.restore_failed",
    "timeline.model_response",
    "timeline.status.completed",
    "timeline.status.failed",
    "timeline.status.cancelled",
    "timeline.status.timed_out",
    "memory.saved",
    "memory.deleted",
    "memory.updated",
    "memory.confirmed",
    "memory.dismissed",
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
    "ui.memory.scope_filter",
    "ui.memory.scope.all",
    "ui.memory.scope.global",
    "ui.memory.scope.project",
    "ui.memory.scope.trip",
    "ui.memory.kind",
    "ui.memory.kind.fact",
    "ui.memory.kind.preference",
    "ui.memory.kind.knowledge",
    "ui.memory.kind.profile",
    "ui.memory.kind.constraint",
    "ui.memory.kind.relationship",
    "ui.memory.kind.past_trip_insight",
    "ui.memory.kind.note",
    "ui.memory.source_ref",
    "ui.memory.source_ref_placeholder",
    "ui.memory.forget_scope",
    "ui.memory.last_used",
    "ui.memory.use_count",
    "ui.memory.sensitivity",
    "ui.memory.sensitivity.normal",
    "ui.memory.sensitivity.sensitive",
    "ui.memory.sensitivity.secret_ref",
    "ui.memory.redacted",
    "ui.memory.export",
    "ui.memory.exported",
    "ui.memory.forget_all",
    "ui.memory.confirm_forget",
    "ui.memory.forgotten",
    "ui.memory.need_query",
    "ui.memory.need_content",
    "ui.memory.candidates_title",
    "ui.memory.candidates_note",
    "ui.memory.edit",
    "ui.memory.save_edit",
    "ui.memory.cancel_edit",
    "ui.memory.confirm",
    "ui.memory.dismiss",
    "ui.memory.hide",
    "ui.memory.confirm_delete",
    "ui.memory.updated",
    "ui.memory.source",
    "ui.memory.id",
    "ui.memory.status",
    "ui.memory.confidence",
    "ui.memory.valid_until",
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
    "ui.mcp.config_error",
    "ui.mcp.refresh",
    "ui.mcp.empty",
    "ui.mcp.connect",
    "ui.mcp.disconnect",
    "ui.mcp.retry",
    "ui.mcp.enable",
    "ui.mcp.disable",
    "ui.mcp.remove",
    "ui.mcp.confirm_remove",
    "ui.mcp.cancel",
    "ui.mcp.error",
    "ui.mcp.server",
    "ui.mcp.version",
    "ui.mcp.transport",
    "ui.mcp.capabilities",
    "ui.mcp.no_capabilities",
    "ui.mcp.read",
    "ui.mcp.get_prompt",
    "ui.mcp.load_skill",
    "ui.mcp.read_file",
    "ui.mcp.arguments",
    "ui.mcp.arguments_invalid",
    "ui.mcp.no_content",
    "ui.mcp.binary_item",
    "ui.mcp.unsupported_item",
    "ui.mcp.truncated",
    "ui.mcp.instructions",
    "ui.mcp.files",
    "ui.mcp.messages",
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
    "error.changed_scope",
    "error.stale_policy",
    "error.timeout",
    "error.cancelled",
    "error.unknown_outcome",
    "error.audit_unavailable",
    "error.model_denied",
    "error.hook_denied",
    "error.execution_in_progress",
    "error.round_limit",
    "error.context_budget",
    "error.context_not_found",
    "error.permission_denied",
    "error.terminal_not_found",
    "error.terminal_limit_reached",
    "error.terminal_closed",
    "error.terminal_unavailable",
    "error.response_limit",
    "error.empty_reply",
    "error.invalid_input",
    "error.generic",
    "error.setup_required",
    "error.interrupted",
    "action.stop",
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
    "ui.markdown.code",
    "ui.markdown.copy",
    "ui.markdown.copied",
    "ui.markdown.copy_failed",
    "ui.markdown.image",
    "ui.markdown.image_alt",
    "ui.conversation.worked",
    "ui.conversation.worked_for",
    "ui.conversation.working",
    "ui.conversation.status.thinking",
    "ui.conversation.status.tool",
    "ui.conversation.status.answering",
    "ui.conversation.show_process",
    "ui.conversation.hide_process",
    "ui.conversation.thinking",
    "ui.conversation.thought",
    "ui.conversation.tool_preparing",
    "ui.conversation.tool_running",
    "ui.conversation.tool_ok",
    "ui.conversation.tool_stopped",
    "ui.conversation.tool_details",
    "ui.conversation.tool.write_file",
    "ui.conversation.tool.run_script",
    "ui.conversation.tool.list_scripts",
    "ui.conversation.tool.ask_question",
    "ui.conversation.tool.memory_search",
    "ui.conversation.tool.memory_propose",
    "ui.conversation.tool.memory_write",
    "ui.conversation.tool.memory_get",
    "ui.conversation.tool.trip_list",
    "ui.conversation.tool.trip_get",
    "ui.conversation.tool.trip_update",
    "ui.conversation.tool.session_search",
    "ui.conversation.tool.session_get",
    "ui.conversation.tool.load_skill",
    "ui.conversation.tool.workspace_read",
    "ui.conversation.tool.workspace_list",
    "ui.conversation.tool.workspace_glob",
    "ui.conversation.tool.workspace_grep",
    "ui.conversation.card_tool",
    "ui.conversation.card_summary",
    "ui.conversation.card_path",
    "ui.conversation.card_bytes",
    "ui.conversation.card_bytes_value",
    "ui.conversation.card_script",
    "ui.conversation.card_interpreter",
    "ui.conversation.card_exit_code",
    "ui.conversation.card_exit_unknown",
    "ui.conversation.card_stdout",
    "ui.conversation.card_stderr",
    "ui.conversation.card_matches",
    "ui.conversation.card_match_count",
    "ui.conversation.card_no_matches",
    "ui.conversation.card_skill",
    "ui.conversation.card_scope",
    "ui.conversation.card_version",
    "ui.conversation.card_description",
    "ui.conversation.card_digest",
    "ui.conversation.card_instructions",
    "ui.conversation.card_duration",
    "ui.conversation.card_truncated",
    "ui.conversation.open_results",
    "ui.conversation.copy_reply",
    "ui.hooks.summary",
    "ui.hooks.attention",
    "ui.hooks.source.builtin",
    "ui.hooks.source.user",
    "ui.hooks.source.plugin",
    "ui.hooks.outcome.ok",
    "ui.hooks.outcome.denied",
    "ui.hooks.outcome.failed",
    "ui.hooks.outcome.skipped",
    "a11y.hook_runs",
    "a11y.reasoning_details",
    "ui.turn.stopped",
    "ui.turn.stopping",
    "ui.turn.stats",
    "ui.error.retry_hint",
    "ui.provider.configured",
    "ui.provider.development",
    "ui.provider.unconfigured",
    "ui.results.eyebrow",
    "ui.results.title",
    "ui.results.subtitle",
    "ui.results.section",
    "ui.results.empty",
    "ui.results.kind_file",
    "ui.results.kind_script",
    "ui.results.outcome_result",
    "ui.results.outcome_error",
    "ui.results.open_file",
    "a11y.message_input",
    "a11y.message_list",
    "a11y.markdown_copy",
    "a11y.markdown_copy_link",
    "a11y.markdown_table",
    "a11y.markdown_task_done",
    "a11y.markdown_task_todo",
    "a11y.send",
    "a11y.working",
    "a11y.results",
    "a11y.results_count",
    "a11y.provider",
    "a11y.close",
    "a11y.setup",
    "a11y.stop",
    "a11y.memory",
    "a11y.memory_list",
    "error.trip_not_found",
    "error.trip_record_not_found",
    "error.trip_archived",
    "ui.control.nav.trips",
    "ui.trips.eyebrow",
    "ui.trips.title",
    "ui.trips.subtitle",
    "ui.trips.new",
    "ui.trips.select",
    "ui.trips.none",
    "ui.trips.create_title",
    "ui.trips.save",
    "ui.trips.saved",
    "ui.trips.title_label",
    "ui.trips.destination",
    "ui.trips.timezone",
    "ui.trips.starts_at",
    "ui.trips.ends_at",
    "ui.trips.status",
    "ui.trips.status.planning",
    "ui.trips.status.active",
    "ui.trips.status.completed",
    "ui.trips.status.archived",
    "ui.trips.details",
    "ui.trips.travelers",
    "ui.trips.travelers_empty",
    "ui.trips.traveler_name",
    "ui.trips.traveler_relationship",
    "ui.trips.add_traveler",
    "ui.trips.itinerary",
    "ui.trips.itinerary_empty",
    "ui.trips.item_title",
    "ui.trips.location",
    "ui.trips.notes",
    "ui.trips.position",
    "ui.trips.add_item",
    "ui.trips.edit",
    "ui.trips.item_status.planned",
    "ui.trips.item_status.confirmed",
    "ui.trips.item_status.cancelled",
    "ui.trips.bookings",
    "ui.trips.bookings_empty",
    "ui.trips.booking_kind",
    "ui.trips.booking_title",
    "ui.trips.provider",
    "ui.trips.confirmation_ref",
    "ui.trips.currency",
    "ui.trips.add_booking",
    "ui.trips.booking_kind.flight",
    "ui.trips.booking_kind.lodging",
    "ui.trips.booking_kind.train",
    "ui.trips.booking_kind.car",
    "ui.trips.booking_kind.activity",
    "ui.trips.booking_kind.other",
    "ui.trips.booking_status.planned",
    "ui.trips.booking_status.confirmed",
    "ui.trips.booking_status.cancelled",
    "ui.trips.tasks",
    "ui.trips.tasks_empty",
    "ui.trips.task_title",
    "ui.trips.due_at",
    "ui.trips.add_task",
    "ui.trips.complete",
    "ui.trips.reopen",
    "ui.trips.task_status.open",
    "ui.trips.task_status.done",
    "ui.trips.task_status.cancelled",
    "ui.trips.events",
    "ui.trips.events_empty",
    "ui.trips.unscheduled",
    "a11y.trip_select",
    "a11y.trip_dossier",
    "a11y.skills",
    "a11y.skill_list",
    "a11y.mcp",
    "a11y.mcp_list",
    "ui.permissions.label",
    "ui.permissions.read_only",
    "ui.permissions.workspace_write",
    "ui.permissions.full_access",
    "a11y.permission_mode",
    "ui.rail.workbench",
    "ui.rail.control_center",
    "ui.rail.workers",
    "ui.rail.collapse",
    "ui.rail.expand",
    "ui.workbench.guide",
    "ui.workbench.guide_title",
    "ui.workbench.guide_body",
    "ui.workbench.open_results",
    "ui.workbench.close",
    "ui.control.title",
    "ui.control.eyebrow",
    "ui.control.back",
    "ui.control.sections",
    "ui.control.nav.memory",
    "ui.control.nav.skills",
    "ui.control.nav.connections",
    "ui.control.nav.model",
    "ui.control.nav.permissions",
    "ui.control.nav.diagnostics",
    "ui.control.connections.title",
    "ui.control.connections.eyebrow",
    "ui.control.connections.subtitle",
    "ui.control.connections.advanced",
    "ui.control.model.title",
    "ui.control.model.eyebrow",
    "ui.control.model.subtitle",
    "ui.control.model.current",
    "ui.control.model.key_hint",
    "ui.control.model.updated",
    "ui.control.model.save",
    "ui.control.permissions.title",
    "ui.control.permissions.eyebrow",
    "ui.control.permissions.subtitle",
    "ui.control.diagnostics.title",
    "ui.control.diagnostics.eyebrow",
    "ui.control.diagnostics.subtitle",
    "ui.control.diagnostics.version",
    "ui.control.diagnostics.ok",
    "a11y.rail",
    "a11y.control_center",
    "a11y.workbench",
    "a11y.workbench_tabs",
    "a11y.activity_timeline",
    "a11y.rail_expand",
    "a11y.rail_collapse",
    "ui.workbench.files",
    "ui.workbench.activity",
    "ui.workbench.preview",
    "ui.workbench.files_refresh",
    "ui.workbench.files_empty",
    "ui.workbench.preview_empty",
    "ui.workbench.preview_binary",
    "ui.workbench.preview_meta",
    "ui.workbench.preview_path",
    "ui.workbench.activity_empty",
    "ui.workbench.activity_tool",
    "ui.activity.eyebrow",
    "ui.activity.title",
    "ui.activity.subtitle",
    "ui.activity.turn",
    "ui.activity.call_count_one",
    "ui.activity.call_count_other",
    "ui.activity.call",
    "ui.activity.detail",
    "ui.activity.no_detail",
    "ui.activity.locate",
    "ui.activity.empty",
    "ui.activity.duration_ms",
    "ui.activity.duration_seconds",
    "ui.workbench.split",
    "ui.workbench.split_unavailable",
    "ui.workbench.move_pane",
    "ui.workbench.close_tab",
    "a11y.workbench_split",
    "a11y.workbench_panes",
    "error.workspace_invalid_path",
    "error.workspace_overlap",
    "error.workspace_not_found",
    "error.workspace_too_large",
    "error.workspace_unavailable",
    "error.workspace_changed",
    "error.workspace_open_unavailable",
    "error.question_not_found",
    "error.question_not_pending",
    "error.question_expired",
    "error.project_not_found",
    "error.project_archived",
    "error.project_invalid",
    "error.project_unavailable",
    "ui.control.filter",
    "ui.error.open_settings",
    "ui.workspace.label",
    "ui.workspace.choose_title",
    "ui.workspace.change",
    "ui.workspace.changed",
    "ui.workbench.expand",
    "ui.workbench.maximize_conversation",
    "ui.workbench.restore_workbench",
    "ui.workbench.open_native",
    "ui.workbench.open_with",
    "ui.open_with.eyebrow",
    "ui.open_with.title",
    "ui.open_with.empty",
    "ui.open_with.loading",
    "ui.open_with.close",
    "ui.workbench.collapse",
    "ui.workbench.fullscreen",
    "ui.workbench.exit_fullscreen",
    "ui.workbench.add_tab",
    "ui.workbench.split_narrow",
    "ui.workbench.split_requires_tabs",
    "ui.workbench.drop_center",
    "ui.workbench.drop_left",
    "ui.workbench.drop_right",
    "ui.workbench.dock_float",
    "ui.context.eyebrow",
    "ui.context.title",
    "ui.context.subtitle",
    "ui.context.summary",
    "ui.context.model",
    "ui.context.prompt_version",
    "ui.context.prompt_version_value",
    "ui.context.shadowed_range",
    "ui.context.shadowed_range_value",
    "ui.context.input_tokens",
    "ui.context.output_tokens",
    "ui.context.not_reported",
    "ui.context.created_at",
    "ui.context.checkpoint_id",
    "ui.context.summary_truncated",
    "ui.context.empty",
    "ui.context.guide_title",
    "ui.context.guide_body",
    "ui.context.boundary",
    "ui.context.boundary_show",
    "ui.context.boundary_hide",
    "ui.context.boundary_open",
    "ui.terminal.title",
    "ui.terminal.tab_title",
    "ui.terminal.guide_title",
    "ui.terminal.guide_body",
    "ui.terminal.guide_read_only",
    "ui.terminal.placeholder",
    "ui.terminal.input_label",
    "ui.terminal.interrupt",
    "ui.terminal.status_running",
    "ui.terminal.status_exited",
    "ui.terminal.status_closed",
    "ui.terminal.exit_code",
    "ui.terminal.signal",
    "ui.terminal.truncated",
    "ui.terminal.closed_note",
    "a11y.terminal_output",
    "ui.workbench.guide_files_title",
    "ui.workbench.guide_files_body",
    "ui.workbench.guide_results_title",
    "ui.workbench.guide_results_body",
    "ui.workbench.guide_activity_title",
    "ui.workbench.guide_activity_body",
    "ui.workbench.files_root",
    "ui.workbench.files_loading",
    "a11y.workbench_expand",
    "a11y.workbench_maximize_conversation",
    "a11y.workbench_restore",
    "a11y.workbench_collapse",
    "a11y.workbench_fullscreen",
    "a11y.workbench_add_tab",
    "a11y.workbench_close_tab",
    "a11y.workbench_resize",
    "a11y.workbench_drop",
];

const MAX_CONTEXT_SUMMARY_BYTES: usize = 16 * 1024;
const MAX_OPEN_WITH_APPLICATIONS: usize = 200;

/// Open With… 列表项；只暴露名称与规范化应用路径。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct OpenWithApplicationView {
    pub name: String,
    pub path: String,
}

#[derive(Serialize)]
pub struct Bootstrap {
    pub agent_did: String,
    pub conversation_id: String,
    pub locale: String,
    pub messages: BTreeMap<String, String>,
    pub skills: Vec<SkillView>,
    pub provider: ProviderStatus,
    pub permission_mode: PermissionMode,
    pub workspace_root: String,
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
pub struct McpResourceItemView {
    pub kind: String,
    pub uri: Option<String>,
    pub mime_type: Option<String>,
    pub text: Option<String>,
    pub bytes: Option<usize>,
}

#[derive(Serialize)]
pub struct McpResourceView {
    pub server_id: String,
    pub uri: String,
    pub items: Vec<McpResourceItemView>,
    pub truncated: bool,
}

#[derive(Serialize)]
pub struct McpPromptMessageView {
    pub role: String,
    pub text: String,
}

#[derive(Serialize)]
pub struct McpPromptView {
    pub server_id: String,
    pub name: String,
    pub messages: Vec<McpPromptMessageView>,
    pub truncated: bool,
}

#[derive(Serialize)]
pub struct McpRemoteSkillFileView {
    pub path: String,
    pub digest: Option<String>,
}

#[derive(Serialize)]
pub struct McpRemoteSkillView {
    pub server_id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub digest: String,
    pub files: Vec<McpRemoteSkillFileView>,
}

#[derive(Serialize)]
pub struct McpLoadedSkillView {
    pub skill: McpRemoteSkillView,
    pub instructions: String,
    pub truncated: bool,
}

#[derive(Serialize)]
pub struct McpSkillFileView {
    pub server_id: String,
    pub skill: String,
    pub path: String,
    pub digest: Option<String>,
    pub text: String,
    pub truncated: bool,
}

#[derive(Serialize)]
pub struct MemoryView {
    pub memory_id: String,
    pub kind: String,
    pub content: String,
    pub source_ref: Option<String>,
    pub status: String,
    pub scope_kind: String,
    pub scope_id: Option<String>,
    pub confidence: f64,
    pub pinned: bool,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
    pub supersedes_id: Option<String>,
    pub sensitivity: String,
    pub redacted: bool,
    pub last_used_at: Option<String>,
    pub use_count: u64,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MemoryScopeOptionView {
    pub scope_kind: Option<String>,
    pub scope_id: Option<String>,
    pub name: Option<String>,
}

#[derive(Serialize)]
pub struct ToolView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interaction_id: Option<Uuid>,
    pub call_id: String,
    pub name: String,
    pub outcome: String,
    pub summary: String,
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// 产出型工具（write_file / run_script）成功后的规范化工作区相对路径。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// run_script 成功结果的结构化退出码；UI 不得解析截断 body 来判断成败。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

#[derive(Serialize)]
pub struct MessageView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interaction_id: Option<Uuid>,
    pub message_id: i64,
    pub role: String,
    pub text: String,
    pub tool_calls: Vec<ToolView>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<AssistantBlock>,
    pub created_at: String,
}

/// 当前会话最新压缩 checkpoint 的有界只读视图；摘要按 UTF-8 边界截断。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ContextCheckpointView {
    pub checkpoint_id: String,
    pub shadowed_from_message_id: i64,
    pub shadowed_to_message_id: i64,
    pub summary: String,
    pub summary_truncated: bool,
    pub model: String,
    pub prompt_version: u32,
    pub input_tokens: Option<u32>,
    pub output_tokens: Option<u32>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TerminalOpenedView {
    pub terminal_id: String,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TerminalSnapshotView {
    pub terminal_id: String,
    pub status: String,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub data: String,
    pub next_cursor: u64,
    pub truncated: bool,
    pub has_more: bool,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, Serialize)]
pub struct QuestionOptionView {
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct QuestionAnswerView {
    pub option_id: Option<String>,
    pub text: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct QuestionView {
    pub origin_message_id: Option<i64>,
    pub question_id: String,
    pub project_id: Option<String>,
    pub session_id: String,
    pub turn_id: Option<String>,
    pub source: String,
    pub kind: String,
    pub prompt: String,
    pub options: Vec<QuestionOptionView>,
    pub allow_free_text: bool,
    pub blocking: bool,
    pub status: String,
    pub answer: Option<QuestionAnswerView>,
    pub created_at: String,
    pub updated_at: String,
    pub answered_at: Option<String>,
    pub expires_at: Option<String>,
    pub consumed_at: Option<String>,
}

fn question_view(question: UserQuestion) -> QuestionView {
    QuestionView {
        origin_message_id: question.origin_message_id,
        question_id: Uuid::from(question.question_id).to_string(),
        project_id: question.project_id.map(|id| Uuid::from(id).to_string()),
        session_id: Uuid::from(question.conversation_id).to_string(),
        turn_id: question.turn_id.map(|id| Uuid::from(id).to_string()),
        source: question.source.as_str().to_owned(),
        kind: question.kind.as_str().to_owned(),
        prompt: question.prompt,
        options: question
            .options
            .into_iter()
            .map(|option| QuestionOptionView {
                id: option.id,
                label: option.label,
                description: option.description,
            })
            .collect(),
        allow_free_text: question.allow_free_text,
        blocking: question.blocking,
        status: question.status.as_str().to_owned(),
        answer: question.answer.map(|answer| QuestionAnswerView {
            option_id: answer.option_id,
            text: answer.text,
        }),
        created_at: question.created_at.to_rfc3339(),
        updated_at: question.updated_at.to_rfc3339(),
        answered_at: question.answered_at.map(|time| time.to_rfc3339()),
        expires_at: question.expires_at.map(|time| time.to_rfc3339()),
        consumed_at: question.consumed_at.map(|time| time.to_rfc3339()),
    }
}

#[derive(Serialize)]
pub struct QuestionBatchView {
    batch_id: QuestionBatchId,
    origin_message_id: Option<i64>,
    blocking: bool,
    questions: Vec<BatchQuestion>,
    status: BatchStatus,
    revision: u32,
    answers: BatchAnswers,
    created_at: String,
}

impl From<QuestionBatch> for QuestionBatchView {
    fn from(batch: QuestionBatch) -> Self {
        Self {
            batch_id: batch.batch_id,
            origin_message_id: batch.origin_message_id,
            blocking: batch.blocking,
            questions: batch.questions,
            status: batch.status,
            revision: batch.revision,
            answers: batch.answers,
            created_at: batch.created_at.to_rfc3339(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionBatchInput {
    batch_id: QuestionBatchId,
    revision: u32,
    answers: BatchAnswers,
}

fn parse_question_id(state: &AppState, question_id: &str) -> Result<QuestionId, UiError> {
    Uuid::parse_str(question_id.trim())
        .map(QuestionId::from)
        .map_err(|_| invalid_input(state))
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectView {
    pub project_id: String,
    pub name: String,
    pub summary: String,
    pub aliases: Vec<String>,
    pub workspace_root: Option<String>,
    pub status: String,
    pub is_default: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectOverviewView {
    pub projects: Vec<ProjectView>,
    pub default_project_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectSessionView {
    pub project_id: Option<String>,
    pub session_id: String,
}

fn project_view(project: Project, default_project_id: Option<ProjectId>) -> ProjectView {
    ProjectView {
        project_id: Uuid::from(project.project_id).to_string(),
        name: project.name,
        summary: project.summary,
        aliases: project.aliases,
        workspace_root: project.workspace_root,
        status: project.status.as_str().to_owned(),
        is_default: default_project_id == Some(project.project_id),
        created_at: project.created_at.to_rfc3339(),
        updated_at: project.updated_at.to_rfc3339(),
    }
}

fn parse_project_uuid(state: &AppState, project_id: &str) -> Result<ProjectId, UiError> {
    Uuid::parse_str(project_id.trim())
        .map(ProjectId::from)
        .map_err(|_| invalid_input(state))
}

#[derive(Serialize)]
pub struct UiError {
    pub code: String,
    pub message: String,
}

/// 本轮轨迹统计的 IPC 表示；与前端状态和结果一并返回。
#[derive(Clone, Serialize)]
pub struct TurnStatsView {
    pub model_rounds: u32,
    pub tool_calls: u32,
    pub compactions: u32,
    pub compacted_messages: u32,
    pub summary_tokens: u32,
    pub duration_ms: u64,
}

#[derive(Serialize)]
pub struct TurnView {
    pub request_id: String,
    pub session_id: String,
    pub project_id: Option<String>,
    pub status: String,
    pub reply: Option<String>,
    pub error: Option<UiError>,
    pub messages: Vec<MessageView>,
    pub stats: Option<TurnStatsView>,
    /// 本轮各 hook 点的运行记录；零 hook 时为空。失败回合也携带已完成的记录。
    pub hook_runs: Vec<HookRunRecord>,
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

/// UI 启动目录：无参数文案静态渲染；带占位符的文案保留模板供前端格式化。
fn bootstrap_messages(translator: &Translator) -> BTreeMap<String, String> {
    let mut messages = BTreeMap::new();
    for key in UI_KEYS {
        let value = match translator.translate_strict(key, &[]) {
            Ok(rendered) => rendered,
            Err(CatalogError::MissingArgument) => translator
                .template_text(key)
                .unwrap_or_else(|| (*key).to_owned()),
            Err(_) => translator.translate(key, &[]),
        };
        messages.insert((*key).to_owned(), value);
    }
    messages
}

fn bootstrap_view(state: &AppState) -> Bootstrap {
    Bootstrap {
        agent_did: state.conversation.agent_did.as_str().to_owned(),
        conversation_id: Uuid::from(state.conversation.conversation_id).to_string(),
        locale: state.translator.active_locale().as_str().to_owned(),
        messages: bootstrap_messages(&state.translator),
        skills: skill_views(state),
        provider: state.provider(),
        permission_mode: state.permission_mode(),
        workspace_root: state.workspace_root().to_string_lossy().into_owned(),
    }
}

/// 打开系统文件夹选择器；取消时返回 None，不改变当前工作区。
#[tauri::command]
pub async fn choose_workspace_folder(
    state: State<'_, AppState>,
) -> Result<Option<String>, UiError> {
    let title = state.translator.translate("ui.workspace.choose_title", &[]);
    let mut picker = state.app_handle().dialog().file().set_title(title);
    let current = state.workspace_root();
    if current.is_dir() {
        picker = picker.set_directory(&current);
    }
    match picker.blocking_pick_folder() {
        None => Ok(None),
        Some(folder) => folder
            .into_path()
            .map(|path| Some(path.to_string_lossy().into_owned()))
            .map_err(|_| UiError {
                code: "workspace_invalid_path".to_owned(),
                message: state
                    .translator
                    .translate("error.workspace_invalid_path", &[]),
            }),
    }
}

/// 切换工作区根目录并重建宿主运行时；先校验路径，空闲时才允许切换。
#[tauri::command]
pub async fn set_workspace_root(
    state: State<'_, AppState>,
    path: String,
) -> Result<Bootstrap, UiError> {
    state
        .set_workspace_root(std::path::Path::new(path.trim()))
        .map_err(|error| match error {
            HostError::Workspace(agent_host::WorkspaceError::InvalidPath) => UiError {
                code: "workspace_invalid_path".to_owned(),
                message: state
                    .translator
                    .translate("error.workspace_invalid_path", &[]),
            },
            HostError::Workspace(agent_host::WorkspaceError::Overlap) => UiError {
                code: "workspace_overlap".to_owned(),
                message: state.translator.translate("error.workspace_overlap", &[]),
            },
            HostError::Workspace(agent_host::WorkspaceError::NotFound) => UiError {
                code: "workspace_not_found".to_owned(),
                message: state.translator.translate("error.workspace_not_found", &[]),
            },
            HostError::Workspace(agent_host::WorkspaceError::Unavailable) => UiError {
                code: "workspace_unavailable".to_owned(),
                message: state
                    .translator
                    .translate("error.workspace_unavailable", &[]),
            },
            HostError::Workspace(agent_host::WorkspaceError::Changed) => UiError {
                code: "workspace_changed".to_owned(),
                message: state.translator.translate("error.workspace_changed", &[]),
            },
            _ => UiError {
                code: "invalid_input".to_owned(),
                message: state
                    .translator
                    .translate("error.execution_in_progress", &[]),
            },
        })?;
    Ok(bootstrap_view(&state))
}

fn open_unavailable_error(state: &AppState) -> UiError {
    UiError {
        code: "workspace_open_unavailable".to_owned(),
        message: state
            .translator
            .translate("error.workspace_open_unavailable", &[]),
    }
}

/// 校验 Open With… 选择的应用包：必须是已存在的绝对 `.app` 目录，并规范化路径。
fn validate_application_bundle(path: &Path) -> Result<PathBuf, ()> {
    if path.as_os_str().is_empty() || !path.is_absolute() {
        return Err(());
    }
    let is_app = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("app"));
    if !is_app {
        return Err(());
    }
    let metadata = std::fs::metadata(path).map_err(|_| ())?;
    if !metadata.is_dir() {
        return Err(());
    }
    let canonical = std::fs::canonicalize(path).map_err(|_| ())?;
    if canonical.is_dir() {
        Ok(canonical)
    } else {
        Err(())
    }
}

/// 构造系统 opener 的参数列表；路径作为独立参数传递，不经过 shell，也不接受任意参数。
fn open_launch_args(target: &Path, application: Option<&Path>) -> Vec<OsString> {
    match application {
        Some(application) => vec![
            OsString::from("-a"),
            application.as_os_str().to_os_string(),
            target.as_os_str().to_os_string(),
        ],
        None => vec![target.as_os_str().to_os_string()],
    }
}

/// 使用 macOS LaunchServices 打开已校验的绝对路径。
fn launch_open(target: &Path, application: Option<&Path>) -> Result<(), ()> {
    #[cfg(target_os = "macos")]
    {
        let status = Command::new("/usr/bin/open")
            .args(open_launch_args(target, application))
            .status()
            .map_err(|_| ())?;
        if status.success() {
            Ok(())
        } else {
            Err(())
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (target, application);
        Err(())
    }
}

/// 扫描应用目录中的 `.app` 包，排序去重并限制数量；不跟随符号链接。
fn collect_open_with_applications(directories: &[PathBuf]) -> Vec<OpenWithApplicationView> {
    let mut apps = Vec::new();
    let mut seen = HashSet::new();
    for directory in directories {
        let Ok(entries) = std::fs::read_dir(directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !file_name.to_ascii_lowercase().ends_with(".app") {
                continue;
            }
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                continue;
            }
            let Ok(canonical) = std::fs::canonicalize(&path) else {
                continue;
            };
            if !seen.insert(canonical.clone()) {
                continue;
            }
            let name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or(file_name)
                .to_owned();
            apps.push(OpenWithApplicationView {
                name,
                path: canonical.to_string_lossy().into_owned(),
            });
        }
    }
    apps.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left.path.cmp(&right.path))
    });
    apps.truncate(MAX_OPEN_WITH_APPLICATIONS);
    apps
}

/// 返回 Open With… 可选的已安装应用；目录不可读时忽略该目录。
#[tauri::command]
pub fn list_open_with_applications(state: State<'_, AppState>) -> Vec<OpenWithApplicationView> {
    let mut directories = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
        PathBuf::from("/System/Applications/Utilities"),
    ];
    if let Ok(home) = state.app_handle().path().home_dir() {
        directories.push(home.join("Applications"));
    }
    collect_open_with_applications(&directories)
}

/// 以系统默认应用打开工作区内的文件；用户发起，不接受 shell 拼接或任意参数。
#[tauri::command]
pub async fn open_workspace_file(
    state: State<'_, AppState>,
    path: String,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<(), UiError> {
    let session = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let target = state
        .host()
        .workspace_resolve_file_for(&session.scope, path.trim())
        .await
        .map_err(|error| ui_error(&state, &error))?;
    launch_open(&target, None).map_err(|_| open_unavailable_error(&state))
}

/// 用 Open With… 选择的应用打开工作区内的文件；应用必须是已存在的 `.app` 目录。
#[tauri::command]
pub async fn open_workspace_file_with(
    state: State<'_, AppState>,
    path: String,
    application: String,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<(), UiError> {
    let session = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let target = state
        .host()
        .workspace_resolve_file_for(&session.scope, path.trim())
        .await
        .map_err(|error| ui_error(&state, &error))?;
    let application = validate_application_bundle(Path::new(application.trim()))
        .map_err(|_| open_unavailable_error(&state))?;
    launch_open(&target, Some(&application)).map_err(|_| open_unavailable_error(&state))
}

#[tauri::command]
pub async fn send_message(
    state: State<'_, AppState>,
    window: WebviewWindow,
    input: String,
    session_id: Option<String>,
    project_id: Option<String>,
    inbox: Option<bool>,
) -> Result<TurnView, UiError> {
    let target =
        resolve_turn_target(&state, session_id.as_deref(), project_id.as_deref(), inbox).await?;
    run_input(
        state,
        window,
        TurnInput::UserMessage(input.trim().to_owned()),
        target,
    )
    .await
}

#[tauri::command]
pub async fn retry_turn(
    state: State<'_, AppState>,
    window: WebviewWindow,
    session_id: Option<String>,
    project_id: Option<String>,
    inbox: Option<bool>,
) -> Result<TurnView, UiError> {
    let target =
        resolve_turn_target(&state, session_id.as_deref(), project_id.as_deref(), inbox).await?;
    let latest = state
        .host()
        .latest_execution(&target.scope)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    match latest.state {
        ExecutionState::Stopped(ExecutionStop::Failed | ExecutionStop::Interrupted) => {
            run_input(state, window, TurnInput::Retry(latest.execution_id), target).await
        }
        _ => Err(UiError {
            code: "invalid_input".to_owned(),
            message: state.translator.translate("error.invalid_input", &[]),
        }),
    }
}

#[tauri::command]
pub async fn cancel_turn(
    state: State<'_, AppState>,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<bool, UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    Ok(cancel_active_turn(
        &state.active,
        target.scope.conversation_id,
    ))
}

/// 把模型读取路径与工具生命周期的临时事件转发给当前窗口；它们只用于展示。
#[derive(Clone)]
struct StreamCorrelation {
    request_id: String,
    session_id: String,
    project_id: Option<String>,
}

impl StreamCorrelation {
    fn new(request_id: Uuid, scope: &ConversationScope, project_id: Option<ProjectId>) -> Self {
        Self {
            request_id: request_id.to_string(),
            session_id: Uuid::from(scope.conversation_id).to_string(),
            project_id: project_id.map(|id| Uuid::from(id).to_string()),
        }
    }
}

/// 把模型读取路径与工具生命周期的临时事件转发给当前窗口；它们只用于展示。
#[derive(Clone, Serialize)]
struct ModelStreamEvent {
    request_id: String,
    session_id: String,
    project_id: Option<String>,
    kind: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_ms: Option<u64>,
}

impl ModelStreamEvent {
    fn base(correlation: &StreamCorrelation, kind: &'static str, text: &str) -> Self {
        Self {
            request_id: correlation.request_id.clone(),
            session_id: correlation.session_id.clone(),
            project_id: correlation.project_id.clone(),
            kind,
            text: text.to_owned(),
            call_id: None,
            name: None,
            state: None,
            summary: None,
            outcome: None,
            duration_ms: None,
        }
    }

    fn reset(correlation: &StreamCorrelation) -> Self {
        Self::base(correlation, "reset", "")
    }

    fn text(correlation: &StreamCorrelation, kind: &'static str, text: &str) -> Self {
        Self::base(correlation, kind, text)
    }

    fn tool_started(correlation: &StreamCorrelation, call_id: &str, name: &str) -> Self {
        let mut event = Self::base(correlation, "tool_started", "");
        event.call_id = Some(call_id.to_owned());
        event.name = Some(name.to_owned());
        event.state = Some("running");
        event
    }

    fn tool_finished(
        correlation: &StreamCorrelation,
        translator: &Translator,
        call_id: &str,
        name: &str,
        outcome: &ToolOutcome,
        duration_ms: Option<u64>,
    ) -> Self {
        let outcome_kind = match outcome {
            ToolOutcome::Result { .. } => "result",
            ToolOutcome::Error { .. } => "error",
        };
        let summary = bounded_text(&tool_summary(translator, name, outcome), 512).0;
        let mut event = Self::base(correlation, "tool_finished", "");
        event.call_id = Some(call_id.to_owned());
        event.name = Some(name.to_owned());
        event.state = Some(tool_state(name, outcome));
        event.summary = Some(summary);
        event.outcome = Some(outcome_kind);
        event.duration_ms = duration_ms;
        event
    }
}

struct TauriModelStream {
    window: WebviewWindow,
    translator: Translator,
    correlation: StreamCorrelation,
}

impl TauriModelStream {
    fn emit(&self, event: ModelStreamEvent) {
        let _ = self.window.emit("model-stream", event);
    }
}

impl ModelStreamObserver for TauriModelStream {
    fn on_round_started(&self) {
        self.emit(ModelStreamEvent::reset(&self.correlation));
    }

    fn on_reasoning_delta(&self, delta: &str) {
        if !delta.is_empty() {
            self.emit(ModelStreamEvent::text(
                &self.correlation,
                "reasoning_delta",
                delta,
            ));
        }
    }

    fn on_text_delta(&self, delta: &str) {
        if !delta.is_empty() {
            self.emit(ModelStreamEvent::text(&self.correlation, "delta", delta));
        }
    }

    fn on_tool_started(&self, call_id: &str, name: &str) {
        self.emit(ModelStreamEvent::tool_started(
            &self.correlation,
            call_id,
            name,
        ));
    }

    fn on_tool_finished(
        &self,
        call_id: &str,
        name: &str,
        outcome: &ToolOutcome,
        duration_ms: Option<u64>,
    ) {
        self.emit(ModelStreamEvent::tool_finished(
            &self.correlation,
            &self.translator,
            call_id,
            name,
            outcome,
            duration_ms,
        ));
    }
}

#[derive(Debug, Clone)]
struct SessionTarget {
    scope: ConversationScope,
    project_id: Option<ProjectId>,
}

fn parse_session_id(
    default: ConversationId,
    session_id: Option<&str>,
) -> Result<ConversationId, ()> {
    match session_id.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => Uuid::parse_str(value)
            .map(ConversationId::from)
            .map_err(|_| ()),
        None => Ok(default),
    }
}

fn parse_project_id(project_id: Option<&str>) -> Result<Option<ProjectId>, ()> {
    match project_id.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => Uuid::parse_str(value)
            .map(|value| Some(ProjectId::from(value)))
            .map_err(|_| ()),
        None => Ok(None),
    }
}

/// 校验调用方声明的目标与存储中的会话归属是否一致。
///
/// `inbox = Some(true)` 表示界面显式选择 Inbox，要求会话仍无项目归属且未同时给出项目；
/// `Some(false)` 要求会话确有项目归属；`None` 保留旧调用省略项目时匹配任意归属的语义。
fn project_matches(
    requested: Option<ProjectId>,
    inbox: Option<bool>,
    actual: Option<ProjectId>,
) -> bool {
    match inbox {
        Some(true) => requested.is_none() && actual.is_none(),
        Some(false) => {
            actual.is_some() && requested.is_none_or(|project_id| Some(project_id) == actual)
        }
        None => requested.is_none_or(|project_id| Some(project_id) == actual),
    }
}

fn scope_for(state: &AppState, session_id: Option<&str>) -> Result<ConversationScope, UiError> {
    let conversation_id = parse_session_id(state.conversation.conversation_id, session_id)
        .map_err(|_| invalid_input(state))?;
    Ok(ConversationScope {
        agent_did: state.conversation.agent_did.clone(),
        conversation_id,
    })
}

/// 解析显式目标 Session/Project；项目归属以存储中的会话记录为准，调用方传入仅供校验。
async fn resolve_target(
    state: &AppState,
    session_id: Option<&str>,
    project_id: Option<&str>,
) -> Result<SessionTarget, UiError> {
    resolve_turn_target(state, session_id, project_id, None).await
}

/// 回合启动命令额外接受显式 Inbox 标记；`inbox=true` 时归属必须仍为 Inbox。
async fn resolve_turn_target(
    state: &AppState,
    session_id: Option<&str>,
    project_id: Option<&str>,
    inbox: Option<bool>,
) -> Result<SessionTarget, UiError> {
    let scope = scope_for(state, session_id)?;
    let requested = parse_project_id(project_id).map_err(|_| invalid_input(state))?;
    let host = state.host();
    let assignment = host
        .session_assignment(&scope)
        .await
        .map_err(|error| ui_error(state, &error))?;
    let actual = assignment.and_then(|assignment| assignment.project_id);
    if !project_matches(requested, inbox, actual) {
        return Err(invalid_input(state));
    }
    Ok(SessionTarget {
        scope,
        project_id: actual,
    })
}

fn execution_in_progress(state: &AppState) -> UiError {
    UiError {
        code: "execution_in_progress".to_owned(),
        message: state
            .translator
            .translate("error.execution_in_progress", &[]),
    }
}

fn cancel_active_turn(
    active: &Mutex<HashMap<ConversationId, ActiveTurn>>,
    session_id: ConversationId,
) -> bool {
    let active = active
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(turn) = active.get(&session_id) {
        turn.cancellation.cancel();
        true
    } else {
        false
    }
}

/// 函数提前返回或任务被丢弃时也释放该 Session 的活动回合，避免取消句柄滞留。
struct ActiveTurnGuard<'a> {
    active: &'a Mutex<HashMap<ConversationId, ActiveTurn>>,
    session_id: ConversationId,
    request_id: Uuid,
}

impl Drop for ActiveTurnGuard<'_> {
    fn drop(&mut self) {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if active
            .get(&self.session_id)
            .is_some_and(|turn| turn.request_id == self.request_id)
        {
            active.remove(&self.session_id);
        }
    }
}

async fn run_input(
    state: State<'_, AppState>,
    window: WebviewWindow,
    input: TurnInput,
    target: SessionTarget,
) -> Result<TurnView, UiError> {
    if !state.provider().is_ready() {
        return Err(UiError {
            code: "setup_required".to_owned(),
            message: state.translator.translate("error.setup_required", &[]),
        });
    }
    // 批次 ID 由宿主生成，重发同一批次时复用同一个接纳请求 ID。
    let request_id = match &input {
        TurnInput::QuestionBatchReply { batch_id, .. } => Uuid::from(*batch_id),
        _ => Uuid::now_v7(),
    };
    let cancellation = Cancellation::new();
    {
        let mut active = state
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if active.contains_key(&target.scope.conversation_id) {
            return Err(execution_in_progress(&state));
        }
        active.insert(
            target.scope.conversation_id,
            ActiveTurn {
                request_id,
                cancellation: cancellation.clone(),
            },
        );
    }
    let _active_guard = ActiveTurnGuard {
        active: &state.active,
        session_id: target.scope.conversation_id,
        request_id,
    };
    let host = state.host();
    let correlation = StreamCorrelation::new(request_id, &target.scope, target.project_id);
    let stream = TauriModelStream {
        window,
        translator: state.translator.clone(),
        correlation: correlation.clone(),
    };
    let outcome = host
        .run_turn_confirmed_streaming(
            &target.scope,
            request_id,
            input,
            &cancellation,
            ConfirmedProject(target.project_id),
            &stream,
        )
        .await;
    // 接纳前的归属漂移不是一轮失败：直接以稳定错误码拒绝，不改写上一轮或历史。
    if let Err(error @ HostError::Workspace(agent_host::WorkspaceError::Changed)) = &outcome {
        return Err(ui_error(&state, error));
    }
    if let Err(HostError::Loop(AgentLoopError::Store(ConversationStoreError::Question(error)))) =
        &outcome
    {
        return Err(ui_error(&state, &HostError::Question(*error)));
    }
    let messages = history_views(&host, &target.scope, &state.translator).await;
    let request_id = correlation.request_id;
    let session_id = correlation.session_id;
    let project_id = correlation.project_id;
    Ok(match outcome {
        Ok(outcome) => {
            let stats = TurnStatsView {
                model_rounds: outcome.stats.model_rounds,
                tool_calls: outcome.stats.tool_calls,
                compactions: outcome.stats.compactions,
                compacted_messages: outcome.stats.compacted_messages,
                summary_tokens: outcome.stats.summary_tokens,
                duration_ms: outcome.stats.duration_ms,
            };
            TurnView {
                request_id,
                session_id,
                project_id,
                status: execution_status(outcome.execution.state),
                reply: outcome.reply,
                error: None,
                messages,
                stats: Some(stats),
                hook_runs: outcome.hook_runs,
            }
        }
        Err(error) => {
            // fail-closed 的 hook 拒绝也把已记录的运行带回 UI；其它错误没有 hook 摘要。
            let hook_runs = match &error {
                HostError::Loop(AgentLoopError::HookDenied { hook_runs, .. }) => hook_runs.clone(),
                _ => Vec::new(),
            };
            TurnView {
                request_id,
                session_id,
                project_id,
                status: "failed".to_owned(),
                reply: None,
                error: Some(ui_error(&state, &error)),
                messages,
                stats: None,
                hook_runs,
            }
        }
    })
}

#[tauri::command]
pub async fn history(
    state: State<'_, AppState>,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<Vec<MessageView>, UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let host = state.host();
    Ok(history_views(&host, &target.scope, &state.translator).await)
}

#[tauri::command]
pub async fn context_checkpoint(
    state: State<'_, AppState>,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<ContextCheckpointView, UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let checkpoint = state
        .host()
        .latest_checkpoint(&target.scope)
        .await
        .map_err(|error| ui_error(&state, &error))?
        .ok_or_else(|| UiError {
            code: "context_not_found".to_owned(),
            message: state.translator.translate("error.context_not_found", &[]),
        })?;
    Ok(context_checkpoint_view(checkpoint))
}

#[tauri::command]
pub async fn questions(
    state: State<'_, AppState>,
    session_id: Option<String>,
    project_id: Option<String>,
    include_resolved: Option<bool>,
) -> Result<Vec<QuestionView>, UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let questions = state
        .host()
        .questions(&target.scope, include_resolved.unwrap_or(true))
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(questions.into_iter().map(question_view).collect())
}

#[tauri::command]
pub async fn question_batches(
    state: State<'_, AppState>,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<Vec<QuestionBatchView>, UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let batches = state
        .host()
        .question_batches(&target.scope)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(batches.into_iter().map(QuestionBatchView::from).collect())
}

#[tauri::command]
pub async fn save_question_batch(
    state: State<'_, AppState>,
    input: QuestionBatchInput,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<QuestionBatchView, UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    state
        .host()
        .save_question_batch(&target.scope, input.batch_id, input.revision, input.answers)
        .await
        .map(QuestionBatchView::from)
        .map_err(|error| ui_error(&state, &error))
}

#[tauri::command]
pub async fn submit_question_batch(
    state: State<'_, AppState>,
    window: WebviewWindow,
    input: QuestionBatchInput,
    session_id: Option<String>,
    project_id: Option<String>,
    inbox: Option<bool>,
) -> Result<TurnView, UiError> {
    let target =
        resolve_turn_target(&state, session_id.as_deref(), project_id.as_deref(), inbox).await?;
    run_input(
        state,
        window,
        TurnInput::QuestionBatchReply {
            batch_id: input.batch_id,
            revision: input.revision,
            answers: input.answers,
        },
        target,
    )
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn answer_question(
    state: State<'_, AppState>,
    window: WebviewWindow,
    question_id: String,
    option_id: Option<String>,
    text: Option<String>,
    session_id: Option<String>,
    project_id: Option<String>,
    inbox: Option<bool>,
) -> Result<TurnView, UiError> {
    let target =
        resolve_turn_target(&state, session_id.as_deref(), project_id.as_deref(), inbox).await?;
    let question_id = parse_question_id(&state, &question_id)?;
    let answer = QuestionAnswer {
        option_id: option_id.filter(|value| !value.trim().is_empty()),
        text: text.filter(|value| !value.trim().is_empty()),
    };
    run_input(
        state,
        window,
        TurnInput::QuestionReply {
            question_id,
            resolution: QuestionResolution::Answer(answer),
        },
        target,
    )
    .await
}

#[tauri::command]
pub async fn decline_question(
    state: State<'_, AppState>,
    window: WebviewWindow,
    question_id: String,
    session_id: Option<String>,
    project_id: Option<String>,
    inbox: Option<bool>,
) -> Result<TurnView, UiError> {
    let target =
        resolve_turn_target(&state, session_id.as_deref(), project_id.as_deref(), inbox).await?;
    let question_id = parse_question_id(&state, &question_id)?;
    run_input(
        state,
        window,
        TurnInput::QuestionReply {
            question_id,
            resolution: QuestionResolution::Skip,
        },
        target,
    )
    .await
}

#[tauri::command]
pub async fn projects_overview(state: State<'_, AppState>) -> Result<ProjectOverviewView, UiError> {
    let host = state.host();
    let projects = host
        .projects()
        .await
        .map_err(|error| ui_error(&state, &error))?;
    let default_project_id = host
        .default_project()
        .await
        .map_err(|error| ui_error(&state, &error))?
        .map(|project| project.project_id);
    Ok(ProjectOverviewView {
        projects: projects
            .into_iter()
            .map(|project| project_view(project, default_project_id))
            .collect(),
        default_project_id: default_project_id.map(|id| Uuid::from(id).to_string()),
    })
}

#[tauri::command]
pub async fn project_session(
    state: State<'_, AppState>,
    project_id: Option<String>,
) -> Result<ProjectSessionView, UiError> {
    let project_id = project_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| parse_project_uuid(&state, value))
        .transpose()?;
    let scope = state
        .host()
        .ensure_lead_session(project_id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(ProjectSessionView {
        project_id: project_id.map(|id| Uuid::from(id).to_string()),
        session_id: Uuid::from(scope.conversation_id).to_string(),
    })
}

#[tauri::command]
pub async fn create_project(
    state: State<'_, AppState>,
    name: String,
    summary: Option<String>,
    aliases: Option<Vec<String>>,
) -> Result<ProjectView, UiError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(invalid_input(&state));
    }
    let host = state.host();
    let project = host
        .create_project(ProjectDraft {
            name: name.to_owned(),
            summary: summary.unwrap_or_default(),
            aliases: aliases.unwrap_or_default(),
            workspace_root: None,
            status: ProjectStatus::Active,
        })
        .await
        .map_err(|error| ui_error(&state, &error))?;
    let default_project_id = host
        .default_project()
        .await
        .map_err(|error| ui_error(&state, &error))?
        .map(|project| project.project_id);
    Ok(project_view(project, default_project_id))
}

#[tauri::command]
pub async fn update_project(
    state: State<'_, AppState>,
    project_id: String,
    name: String,
    summary: Option<String>,
    aliases: Option<Vec<String>>,
    status: Option<String>,
) -> Result<ProjectView, UiError> {
    let project_id = parse_project_uuid(&state, &project_id)?;
    let host = state.host();
    let existing = host
        .project(project_id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    let status = match status.as_deref() {
        Some("draft") => ProjectStatus::Draft,
        Some("active") => ProjectStatus::Active,
        Some("archived") => ProjectStatus::Archived,
        Some(_) => return Err(invalid_input(&state)),
        None => existing.status,
    };
    let updated = host
        .update_project(
            project_id,
            ProjectDraft {
                name,
                summary: summary.unwrap_or(existing.summary),
                aliases: aliases.unwrap_or(existing.aliases),
                workspace_root: None,
                status,
            },
        )
        .await
        .map_err(|error| ui_error(&state, &error))?;
    let default_project_id = host
        .default_project()
        .await
        .map_err(|error| ui_error(&state, &error))?
        .map(|project| project.project_id);
    Ok(project_view(updated, default_project_id))
}

#[tauri::command]
pub async fn delete_project(state: State<'_, AppState>, project_id: String) -> Result<(), UiError> {
    let project_id = parse_project_uuid(&state, &project_id)?;
    state
        .host()
        .delete_project(project_id)
        .await
        .map_err(|error| ui_error(&state, &error))
}

#[tauri::command]
pub async fn duplicate_project(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<ProjectView, UiError> {
    let project_id = parse_project_uuid(&state, &project_id)?;
    let host = state.host();
    let existing = host
        .project(project_id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    let name = state.translator.translate(
        "ui.project.duplicate_name",
        &[("name", existing.name.as_str())],
    );
    let created = host
        .create_project(ProjectDraft {
            name,
            summary: existing.summary,
            aliases: existing.aliases,
            workspace_root: None,
            status: ProjectStatus::Active,
        })
        .await
        .map_err(|error| ui_error(&state, &error))?;
    let default_project_id = host
        .default_project()
        .await
        .map_err(|error| ui_error(&state, &error))?
        .map(|project| project.project_id);
    Ok(project_view(created, default_project_id))
}

#[tauri::command]
pub async fn merge_projects(
    state: State<'_, AppState>,
    source_id: String,
    target_id: String,
) -> Result<ProjectView, UiError> {
    let source_id = parse_project_uuid(&state, &source_id)?;
    let target_id = parse_project_uuid(&state, &target_id)?;
    let host = state.host();
    let merged = host
        .merge_projects(source_id, target_id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    let default_project_id = host
        .default_project()
        .await
        .map_err(|error| ui_error(&state, &error))?
        .map(|project| project.project_id);
    Ok(project_view(merged, default_project_id))
}

fn terminal_snapshot_view(snapshot: TerminalSnapshot) -> TerminalSnapshotView {
    TerminalSnapshotView {
        terminal_id: snapshot.terminal_id,
        status: snapshot.status.as_str().to_owned(),
        exit_code: snapshot.exit_code,
        signal: snapshot.signal,
        data: snapshot.data,
        next_cursor: snapshot.next_cursor,
        truncated: snapshot.truncated,
        has_more: snapshot.has_more,
        cols: snapshot.cols,
        rows: snapshot.rows,
    }
}

#[tauri::command]
pub async fn terminal_open(
    state: State<'_, AppState>,
    cols: Option<u16>,
    rows: Option<u16>,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<TerminalOpenedView, UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let opened = state
        .host()
        .open_terminal(&target.scope, Uuid::now_v7(), cols, rows)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(TerminalOpenedView {
        terminal_id: opened.terminal_id,
        cols: opened.cols,
        rows: opened.rows,
    })
}

#[tauri::command]
pub async fn terminal_read(
    state: State<'_, AppState>,
    terminal_id: String,
    cursor: u64,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<TerminalSnapshotView, UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let snapshot = state
        .host()
        .read_terminal(&target.scope, &terminal_id, cursor)
        .map_err(|error| ui_error(&state, &error))?;
    Ok(terminal_snapshot_view(snapshot))
}

#[tauri::command]
pub async fn terminal_input(
    state: State<'_, AppState>,
    terminal_id: String,
    data: String,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<(), UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    state
        .host()
        .input_terminal(&target.scope, Uuid::now_v7(), &terminal_id, &data)
        .await
        .map_err(|error| ui_error(&state, &error))
}

#[tauri::command]
pub async fn terminal_resize(
    state: State<'_, AppState>,
    terminal_id: String,
    cols: u16,
    rows: u16,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<(), UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    state
        .host()
        .resize_terminal(&target.scope, &terminal_id, cols, rows)
        .map_err(|error| ui_error(&state, &error))
}

#[tauri::command]
pub async fn terminal_close(
    state: State<'_, AppState>,
    terminal_id: String,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<(), UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    state
        .host()
        .close_terminal(&target.scope, Uuid::now_v7(), &terminal_id)
        .await
        .map_err(|error| ui_error(&state, &error))
}

/// 工作区目录项视图；仅暴露相对路径与大小元数据。
#[derive(Serialize)]
pub struct WorkspaceEntryView {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: Option<u64>,
}

/// 工作区只读文件视图；二进制文件 text 为 None。
#[derive(Serialize)]
pub struct WorkspaceFileView {
    pub path: String,
    pub bytes: usize,
    pub binary: bool,
    pub text: Option<String>,
}

#[tauri::command]
pub async fn workspace_list(
    state: State<'_, AppState>,
    path: Option<String>,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<Vec<WorkspaceEntryView>, UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    state
        .host()
        .workspace_list_for(&target.scope, path.as_deref())
        .await
        .map(|entries| {
            entries
                .into_iter()
                .map(|entry| WorkspaceEntryView {
                    name: entry.name,
                    path: entry.path,
                    is_dir: entry.is_dir,
                    size: entry.size,
                })
                .collect()
        })
        .map_err(|error| ui_error(&state, &error))
}

#[tauri::command]
pub async fn workspace_read(
    state: State<'_, AppState>,
    path: String,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<WorkspaceFileView, UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    state
        .host()
        .workspace_read_for(&target.scope, &path)
        .await
        .map(|file| WorkspaceFileView {
            path: file.path,
            bytes: file.bytes,
            binary: file.binary,
            text: file.text,
        })
        .map_err(|error| ui_error(&state, &error))
}

#[tauri::command]
pub async fn memory_search(
    state: State<'_, AppState>,
    query: String,
    limit: Option<usize>,
    scope_kind: Option<String>,
    scope_id: Option<String>,
) -> Result<Vec<MemoryView>, UiError> {
    let limit = limit.unwrap_or(5).clamp(1, 100);
    let mut query = MemoryQuery::new(query.trim().to_owned(), limit).map_err(|_| UiError {
        code: "invalid_input".to_owned(),
        message: state.translator.translate("error.invalid_input", &[]),
    })?;
    let (scope_kind, scope_id) = parse_memory_scope(&state, scope_kind, scope_id)?;
    if let Some(scope_kind) = scope_kind {
        query = query.with_scope(scope_kind, scope_id);
    }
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
pub async fn memory_scope_options(
    state: State<'_, AppState>,
) -> Result<Vec<MemoryScopeOptionView>, UiError> {
    let options = state
        .host()
        .memory_scope_options()
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(options
        .into_iter()
        .map(|option| MemoryScopeOptionView {
            scope_kind: option.scope_kind.map(|kind| kind.as_str().to_owned()),
            scope_id: option.scope_id,
            name: option.name,
        })
        .collect())
}

#[tauri::command]
pub async fn memory_capture(
    state: State<'_, AppState>,
    content: String,
    kind: Option<String>,
    scope_kind: Option<String>,
    scope_id: Option<String>,
    sensitivity: Option<String>,
    source_ref: Option<String>,
) -> Result<MemoryView, UiError> {
    let kind = match kind.as_deref() {
        None => MemoryKind::Fact,
        Some(value) => MemoryKind::parse(value.trim()).ok_or_else(|| invalid_input(&state))?,
    };
    let sensitivity = match sensitivity.as_deref() {
        None => MemorySensitivity::Normal,
        Some(value) => {
            MemorySensitivity::parse(value.trim()).ok_or_else(|| invalid_input(&state))?
        }
    };
    let (scope_kind, scope_id) = parse_memory_scope(&state, scope_kind, scope_id)?;
    let scope_kind = scope_kind.unwrap_or(MemoryScopeKind::Global);
    let source_ref = source_ref
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let now = state
        .host()
        .current_time()
        .map_err(|error| ui_error(&state, &error))?;
    let draft = MemoryDraft::new(
        state.host().agent_did().clone(),
        kind,
        content.trim().to_owned(),
        MemoryProvenance::UserAuthored,
        now,
    )
    .with_scope(scope_kind, scope_id)
    .with_sensitivity(sensitivity)
    .with_source_ref(source_ref);
    let item = state
        .host()
        .capture_memory(draft)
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
pub async fn memory_update(
    state: State<'_, AppState>,
    memory_id: String,
    content: String,
    sensitivity: Option<String>,
) -> Result<MemoryView, UiError> {
    let id = parse_memory_id(&state, &memory_id)?;
    let sensitivity = match sensitivity.as_deref() {
        None | Some("normal") => MemorySensitivity::Normal,
        Some("sensitive") => MemorySensitivity::Sensitive,
        Some(_) => return Err(invalid_input(&state)),
    };
    let item = state
        .host()
        .update_memory(id, content.trim().to_owned(), sensitivity)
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
pub async fn memory_candidates(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<Vec<MemoryView>, UiError> {
    let limit = limit.unwrap_or(20).clamp(1, 100);
    let items = state
        .host()
        .list_memory_candidates(limit)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(items.into_iter().map(memory_view).collect())
}

#[tauri::command]
pub async fn memory_confirm(
    state: State<'_, AppState>,
    memory_id: String,
) -> Result<MemoryView, UiError> {
    let id = parse_memory_id(&state, &memory_id)?;
    let item = state
        .host()
        .confirm_memory(id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(memory_view(item))
}

#[tauri::command]
pub async fn memory_dismiss(
    state: State<'_, AppState>,
    memory_id: String,
) -> Result<MemoryView, UiError> {
    let id = parse_memory_id(&state, &memory_id)?;
    let item = state
        .host()
        .dismiss_memory(id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(memory_view(item))
}

#[tauri::command]
pub async fn trip_contract() -> TripContract {
    agent_host::trip_contract()
}

#[tauri::command]
pub async fn trips_list(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<Vec<Trip>, UiError> {
    let limit = limit
        .unwrap_or(DEFAULT_TRIP_QUERY_LIMIT)
        .clamp(1, MAX_TRIP_QUERY_LIMIT);
    state
        .host()
        .list_trips(limit)
        .await
        .map_err(|error| ui_error(&state, &error))
}

#[tauri::command]
pub async fn trip_dossier(
    state: State<'_, AppState>,
    trip_id: String,
    limit: Option<usize>,
) -> Result<TripDossier, UiError> {
    let trip_id = parse_trip_id(&state, &trip_id)?;
    let limit = limit
        .unwrap_or(DEFAULT_TRIP_QUERY_LIMIT)
        .clamp(1, MAX_TRIP_QUERY_LIMIT);
    state
        .host()
        .trip_dossier(trip_id, limit)
        .await
        .map_err(|error| ui_error(&state, &error))
}

#[tauri::command]
pub async fn trip_update(
    state: State<'_, AppState>,
    input: TripOperation,
) -> Result<serde_json::Value, UiError> {
    state
        .host()
        .apply_trip_operation(input)
        .await
        .map(agent_app::trip::TripOperationResult::into_value)
        .map_err(|error| ui_error(&state, &error))
}

#[tauri::command]
pub async fn memory_export(
    state: State<'_, AppState>,
    scope_kind: Option<String>,
    scope_id: Option<String>,
) -> Result<Vec<MemoryView>, UiError> {
    let (scope_kind, scope_id) = parse_memory_scope(&state, scope_kind, scope_id)?;
    let items = state
        .host()
        .export_memory(scope_kind, scope_id, 100)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(items.into_iter().map(memory_view).collect())
}

#[tauri::command]
pub async fn memory_forget(
    state: State<'_, AppState>,
    scope_kind: Option<String>,
    scope_id: Option<String>,
) -> Result<usize, UiError> {
    let (scope_kind, scope_id) = parse_memory_scope(&state, scope_kind, scope_id)?;
    state
        .host()
        .forget_memory(scope_kind, scope_id)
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

/// 启动时 `mcp.json` 未通过校验时返回 true；界面只展示通用错误，不暴露文件内容或路径。
#[tauri::command]
pub fn mcp_config_error(state: State<'_, AppState>) -> bool {
    state.mcp_config_error()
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

#[tauri::command]
pub async fn mcp_enable(
    state: State<'_, AppState>,
    server_id: String,
) -> Result<Vec<McpServerView>, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    crate::mcp_config::set_enabled(state.data_directory(), &id, true)
        .map_err(|_| mcp_command_error(&state))?;
    let host = state.host();
    host.mcp_enable(&id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_views(&host))
}

#[tauri::command]
pub async fn mcp_disable(
    state: State<'_, AppState>,
    server_id: String,
) -> Result<Vec<McpServerView>, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    crate::mcp_config::set_enabled(state.data_directory(), &id, false)
        .map_err(|_| mcp_command_error(&state))?;
    let host = state.host();
    host.mcp_disable(&id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_views(&host))
}

#[tauri::command]
pub async fn mcp_remove(
    state: State<'_, AppState>,
    server_id: String,
) -> Result<Vec<McpServerView>, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    crate::mcp_config::remove_server(state.data_directory(), &id)
        .map_err(|_| mcp_command_error(&state))?;
    let host = state.host();
    host.mcp_remove(&id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_views(&host))
}

/// 经 `mcp.read` 授权读取一个已声明的 MCP 资源。
#[tauri::command]
pub async fn mcp_read_resource(
    state: State<'_, AppState>,
    server_id: String,
    uri: String,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<McpResourceView, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let host = state.host();
    let content = host
        .mcp_read_resource(&target.scope, Uuid::now_v7(), &id, &uri)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_resource_view(content))
}

/// 经 `mcp.read` 授权取得一个已声明的 MCP prompt。
#[tauri::command]
pub async fn mcp_get_prompt(
    state: State<'_, AppState>,
    server_id: String,
    name: String,
    arguments: Option<serde_json::Value>,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<McpPromptView, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    let arguments = arguments.unwrap_or_else(|| serde_json::json!({}));
    if !arguments.is_object() {
        return Err(invalid_input(&state));
    }
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let host = state.host();
    let prompt = host
        .mcp_get_prompt(&target.scope, Uuid::now_v7(), &id, &name, arguments)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_prompt_view(prompt))
}

/// 经 `mcp.read` 授权按需加载一个已声明的远端 Skill。
#[tauri::command]
pub async fn mcp_load_remote_skill(
    state: State<'_, AppState>,
    server_id: String,
    name: String,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<McpLoadedSkillView, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let host = state.host();
    let skill = host
        .mcp_load_remote_skill(&target.scope, Uuid::now_v7(), &id, &name)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_loaded_skill_view(skill))
}

/// 经 `mcp.read` 授权读取远端 Skill 清单中列出的文件。
#[tauri::command]
pub async fn mcp_read_remote_skill_file(
    state: State<'_, AppState>,
    server_id: String,
    name: String,
    path: String,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<McpSkillFileView, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let host = state.host();
    let file = host
        .mcp_read_remote_skill_file(&target.scope, Uuid::now_v7(), &id, &name, &path)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_skill_file_view(file))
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

fn parse_trip_id(state: &AppState, value: &str) -> Result<TripId, UiError> {
    Uuid::parse_str(value.trim())
        .map(TripId::from)
        .map_err(|_| invalid_input(state))
}

fn parse_memory_scope(
    state: &AppState,
    scope_kind: Option<String>,
    scope_id: Option<String>,
) -> Result<(Option<MemoryScopeKind>, Option<String>), UiError> {
    match (scope_kind, scope_id) {
        (None, None) => Ok((None, None)),
        (None, Some(_)) => Err(invalid_input(state)),
        (Some(kind), scope_id) => {
            let kind = MemoryScopeKind::parse(kind.trim())
                .filter(|kind| kind.is_addressable())
                .ok_or_else(|| invalid_input(state))?;
            let scope_id = scope_id
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty());
            match (kind, scope_id) {
                (MemoryScopeKind::Global, None) => Ok((Some(kind), None)),
                (MemoryScopeKind::Global, Some(_)) => Err(invalid_input(state)),
                (_, Some(id)) => Ok((Some(kind), Some(id))),
                (_, None) => Err(invalid_input(state)),
            }
        }
    }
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

fn mcp_resource_view(content: McpResourceContent) -> McpResourceView {
    McpResourceView {
        server_id: content.server_id.to_string(),
        uri: content.uri,
        truncated: content.truncated,
        items: content
            .items
            .into_iter()
            .map(|item| match item {
                McpResourceItem::Text {
                    uri,
                    mime_type,
                    text,
                } => McpResourceItemView {
                    kind: "text".to_owned(),
                    uri: Some(uri),
                    mime_type,
                    text: Some(text),
                    bytes: None,
                },
                McpResourceItem::Binary {
                    uri,
                    mime_type,
                    bytes,
                } => McpResourceItemView {
                    kind: "binary".to_owned(),
                    uri: Some(uri),
                    mime_type,
                    text: None,
                    bytes: Some(bytes),
                },
                McpResourceItem::Unsupported => McpResourceItemView {
                    kind: "unsupported".to_owned(),
                    uri: None,
                    mime_type: None,
                    text: None,
                    bytes: None,
                },
            })
            .collect(),
    }
}

fn mcp_prompt_view(prompt: McpPromptResult) -> McpPromptView {
    McpPromptView {
        server_id: prompt.server_id.to_string(),
        name: prompt.name,
        truncated: prompt.truncated,
        messages: prompt
            .messages
            .into_iter()
            .map(|message| McpPromptMessageView {
                role: message.role,
                text: message.text,
            })
            .collect(),
    }
}

fn mcp_remote_skill_view(skill: &McpRemoteSkill) -> McpRemoteSkillView {
    McpRemoteSkillView {
        server_id: skill.server_id.to_string(),
        name: skill.name.clone(),
        description: skill.description.clone(),
        version: skill.version.clone(),
        digest: skill.digest.clone(),
        files: skill
            .files
            .iter()
            .map(|file| McpRemoteSkillFileView {
                path: file.path.clone(),
                digest: file.digest.clone(),
            })
            .collect(),
    }
}

fn mcp_loaded_skill_view(skill: McpLoadedRemoteSkill) -> McpLoadedSkillView {
    McpLoadedSkillView {
        skill: mcp_remote_skill_view(&skill.skill),
        instructions: skill.instructions,
        truncated: skill.truncated,
    }
}

fn mcp_skill_file_view(file: McpRemoteSkillFileContent) -> McpSkillFileView {
    McpSkillFileView {
        server_id: file.server_id.to_string(),
        skill: file.skill,
        path: file.path,
        digest: file.digest,
        text: file.text,
        truncated: file.truncated,
    }
}

fn mcp_command_error(state: &AppState) -> UiError {
    UiError {
        code: "mcp_error".to_owned(),
        message: state.translator.translate("ui.mcp.error", &[]),
    }
}

fn mcp_server_id(state: &AppState, value: &str) -> Result<McpServerId, UiError> {
    McpServerId::try_from(value).map_err(|_| mcp_command_error(state))
}

fn memory_view(item: MemoryItem) -> MemoryView {
    MemoryView {
        memory_id: Uuid::from(item.memory_id).to_string(),
        kind: item.kind.as_str().to_owned(),
        content: item.content,
        source_ref: item.source_ref,
        status: item.status.as_str().to_owned(),
        scope_kind: item.scope_kind.as_str().to_owned(),
        scope_id: item.scope_id,
        confidence: item.confidence,
        pinned: item.pinned,
        valid_from: item.valid_from.map(|value| value.to_rfc3339()),
        valid_to: item.valid_to.map(|value| value.to_rfc3339()),
        supersedes_id: item.supersedes_id.map(|id| Uuid::from(id).to_string()),
        sensitivity: item.sensitivity.as_str().to_owned(),
        redacted: item.redacted,
        last_used_at: item.last_used_at.map(|value| value.to_rfc3339()),
        use_count: item.use_count,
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

fn bounded_text(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_owned(), false);
    }
    let suffix = '…';
    if max_bytes < suffix.len_utf8() {
        return (String::new(), true);
    }
    let mut end = max_bytes - suffix.len_utf8();
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut clipped = String::with_capacity(end + suffix.len_utf8());
    clipped.push_str(&text[..end]);
    clipped.push(suffix);
    (clipped, true)
}

fn bounded_summary(summary: &str) -> (String, bool) {
    bounded_text(summary, MAX_CONTEXT_SUMMARY_BYTES)
}

fn context_checkpoint_view(checkpoint: CompactionCheckpoint) -> ContextCheckpointView {
    let (summary, summary_truncated) = bounded_summary(&checkpoint.summary);
    ContextCheckpointView {
        checkpoint_id: checkpoint.checkpoint_id.to_string(),
        shadowed_from_message_id: checkpoint.shadowed_from_message_id,
        shadowed_to_message_id: checkpoint.shadowed_to_message_id,
        summary,
        summary_truncated,
        model: checkpoint.model,
        prompt_version: checkpoint.prompt_version,
        input_tokens: checkpoint.input_tokens,
        output_tokens: checkpoint.output_tokens,
        created_at: checkpoint.created_at.to_rfc3339(),
    }
}

fn message_view(message: &ConversationMessage, translator: &Translator) -> MessageView {
    let user_view = |interaction_id, text| MessageView {
        message_id: message.message_id,
        interaction_id,
        role: "user".to_owned(),
        text,
        tool_calls: Vec::new(),
        blocks: Vec::new(),
        created_at: message.created_at.to_rfc3339(),
    };
    let skipped = || translator.translate("ui.question.status.declined", &[]);
    let format_answer = |labels: &[String], custom: Option<&str>| {
        labels
            .iter()
            .map(String::as_str)
            .chain(custom)
            .collect::<Vec<_>>()
            .join(" · ")
    };
    match &message.body {
        MessageBody::User(text) => user_view(None, text.clone()),
        MessageBody::QuestionReply(reply) => {
            let text = match &reply.outcome {
                QuestionReplyOutcome::Answered {
                    answer,
                    option_label,
                } => format_answer(option_label.as_slice(), answer.text.as_deref()),
                QuestionReplyOutcome::Skipped => skipped(),
            };
            user_view(Some(reply.question_id.into()), text)
        }
        MessageBody::QuestionBatchReply(reply) => {
            let text = reply
                .items
                .iter()
                .map(|item| {
                    let answer = match &item.answer {
                        BatchAnswer::Answered { custom, .. } => {
                            format_answer(&item.option_labels, custom.as_deref())
                        }
                        BatchAnswer::Skipped => skipped(),
                    };
                    format!("{} — {answer}", item.prompt)
                })
                .collect::<Vec<_>>()
                .join("\n");
            user_view(Some(reply.batch_id.into()), text)
        }
        MessageBody::Assistant {
            text,
            tool_calls,
            blocks,
        } => {
            let blocks = if blocks.is_empty() {
                assistant_blocks(None, text.as_deref(), tool_calls)
            } else {
                blocks.clone()
            };
            MessageView {
                message_id: message.message_id,
                interaction_id: None,
                role: "assistant".to_owned(),
                text: text.clone().unwrap_or_default(),
                tool_calls: tool_calls
                    .iter()
                    .map(|record| tool_view(record, translator))
                    .collect(),
                blocks,
                created_at: message.created_at.to_rfc3339(),
            }
        }
    }
}

fn tool_state(name: &str, outcome: &ToolOutcome) -> &'static str {
    match outcome {
        // 脚本进程正常跑完但退出码非零（或被信号终止）时按失败展示；结构化结果不变，模型仍看到 exit_code。
        ToolOutcome::Result { value } if script_failed(name, value) => "error",
        ToolOutcome::Result { .. } => "ok",
        ToolOutcome::Error { code } if matches!(code.as_str(), "cancelled" | "not_executed") => {
            "stopped"
        }
        ToolOutcome::Error { .. } => "error",
    }
}

fn script_failed(name: &str, value: &serde_json::Value) -> bool {
    name == "run_script"
        && value
            .get("exit_code")
            .and_then(serde_json::Value::as_i64)
            .is_none_or(|code| code != 0)
}

fn tool_view(record: &ToolCallRecord, translator: &Translator) -> ToolView {
    let summary = tool_summary(translator, &record.name, &record.outcome);
    let (outcome, body) = match &record.outcome {
        ToolOutcome::Result { value } => {
            let encoded = serde_json::to_string(value).unwrap_or_default();
            ("result", Some(bounded_text(&encoded, 4000).0))
        }
        ToolOutcome::Error { code } => ("error", Some(code.clone())),
    };
    let interaction_id = match &record.outcome {
        ToolOutcome::Result { value } if record.name == "ask_question" => value
            .get("batch_id")
            .or_else(|| value.get("question_id"))
            .and_then(serde_json::Value::as_str)
            .and_then(|id| Uuid::parse_str(id).ok()),
        _ => None,
    };
    let (path, exit_code) = tool_artifact_fields(record);
    ToolView {
        interaction_id,
        call_id: record.call_id.clone(),
        name: record.name.clone(),
        outcome: outcome.to_owned(),
        summary,
        body,
        duration_ms: record.duration_ms,
        path,
        exit_code,
    }
}

/// 产物归属只认结构化结果：write_file / run_script 成功后的规范化路径与退出码。
/// 其他工具即使 body 里出现 `path` 也不暴露，避免 MCP 载荷被误当作产物。
fn tool_artifact_fields(record: &ToolCallRecord) -> (Option<String>, Option<i32>) {
    let ToolOutcome::Result { value } = &record.outcome else {
        return (None, None);
    };
    match record.name.as_str() {
        "write_file" | "run_script" => {
            let path = value
                .get("path")
                .and_then(serde_json::Value::as_str)
                .and_then(agent_core::workspace::normalize_relative_path);
            let exit_code = if record.name == "run_script" {
                value
                    .get("exit_code")
                    .and_then(serde_json::Value::as_i64)
                    .and_then(|code| i32::try_from(code).ok())
            } else {
                None
            };
            (path, exit_code)
        }
        _ => (None, None),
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
            "memory_propose" => translator.translate("tool.memory_proposed", &[]),
            "memory_write" => translator.translate("tool.memory_written", &[]),
            "memory_get" => translator.translate("tool.memory_loaded", &[]),
            "trip_list" => {
                let count = value
                    .get("trips")
                    .and_then(serde_json::Value::as_array)
                    .map_or(0, Vec::len);
                translator.translate("tool.trips_listed", &[("count", &count.to_string())])
            }
            "trip_get" => translator.translate("tool.trip_loaded", &[]),
            "trip_update" => translator.translate("tool.trip_updated", &[]),
            "session_search" => {
                let count = value
                    .get("matches")
                    .and_then(serde_json::Value::as_array)
                    .map_or(0, Vec::len);
                translator.translate("tool.session_matches", &[("count", &count.to_string())])
            }
            "session_get" => translator.translate("tool.session_loaded", &[]),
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
            "workspace_list" => {
                let count = value
                    .get("entries")
                    .and_then(serde_json::Value::as_array)
                    .map_or(0, Vec::len);
                translator.translate("tool.workspace_listed", &[("count", &count.to_string())])
            }
            "workspace_read" => {
                let path = value
                    .get("path")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                translator.translate("tool.file_read", &[("path", path)])
            }
            "run_script" => match value.get("exit_code").and_then(serde_json::Value::as_i64) {
                Some(0) => translator.translate("tool.script_completed", &[]),
                Some(code) => {
                    translator.translate("tool.script_exited", &[("code", &code.to_string())])
                }
                None => translator.translate("tool.script_terminated", &[]),
            },
            "workspace_glob" => {
                let count = value
                    .get("matches")
                    .and_then(serde_json::Value::as_array)
                    .map_or(0, Vec::len);
                translator.translate("tool.workspace_matched", &[("count", &count.to_string())])
            }
            "workspace_grep" => {
                let count = value
                    .get("matches")
                    .and_then(serde_json::Value::as_array)
                    .map_or(0, Vec::len);
                translator.translate(
                    "tool.workspace_grep_matches",
                    &[("count", &count.to_string())],
                )
            }
            "list_scripts" => {
                let count = value
                    .get("scripts")
                    .and_then(serde_json::Value::as_array)
                    .map_or(0, Vec::len);
                translator.translate("tool.scripts_found", &[("count", &count.to_string())])
            }
            "ask_question" => translator.translate("tool.question_asked", &[]),
            _ => translator.translate("tool.result", &[]),
        },
        ToolOutcome::Error { code } if code == agent_app::DUPLICATE_TOOL_CALL => {
            translator.translate("tool.duplicate_call", &[])
        }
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
            ModelProviderError::ContextOverflow => ("context_overflow", "error.context_overflow"),
            ModelProviderError::ResponseTooLarge => ("response_limit", "error.response_limit"),
        },
        HostError::Loop(AgentLoopError::ExecutionInProgress)
        | HostError::Loop(AgentLoopError::Store(ConversationStoreError::ActiveExecution)) => {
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
        HostError::Loop(AgentLoopError::HookDenied { code, .. }) => (*code, "error.hook_denied"),
        HostError::Denied => ("policy_denied", "error.policy_denied"),
        HostError::Terminal(error) => match error {
            TerminalError::PermissionDenied => ("permission_denied", "error.permission_denied"),
            TerminalError::NotFound => ("terminal_not_found", "error.terminal_not_found"),
            TerminalError::InvalidInput => ("invalid_input", "error.invalid_input"),
            TerminalError::LimitReached => {
                ("terminal_limit_reached", "error.terminal_limit_reached")
            }
            TerminalError::Closed => ("terminal_closed", "error.terminal_closed"),
            TerminalError::Unavailable => ("terminal_unavailable", "error.terminal_unavailable"),
        },
        HostError::Audit(_) => ("audit_unavailable", "error.audit_unavailable"),
        HostError::Mcp(_) => ("mcp_error", "ui.mcp.error"),
        HostError::Workspace(agent_host::WorkspaceError::InvalidPath) => {
            ("workspace_invalid_path", "error.workspace_invalid_path")
        }
        HostError::Workspace(agent_host::WorkspaceError::Overlap) => {
            ("workspace_overlap", "error.workspace_overlap")
        }
        HostError::Workspace(agent_host::WorkspaceError::NotFound) => {
            ("workspace_not_found", "error.workspace_not_found")
        }
        HostError::Workspace(agent_host::WorkspaceError::TooLarge) => {
            ("workspace_too_large", "error.workspace_too_large")
        }
        HostError::Workspace(agent_host::WorkspaceError::Unavailable) => {
            ("workspace_unavailable", "error.workspace_unavailable")
        }
        HostError::Workspace(agent_host::WorkspaceError::Changed) => {
            ("workspace_changed", "error.workspace_changed")
        }
        HostError::Question(QuestionStoreError::NotFound) => {
            ("question_not_found", "error.question_not_found")
        }
        HostError::Question(QuestionStoreError::NotPending) => {
            ("question_not_pending", "error.question_not_pending")
        }
        HostError::Question(QuestionStoreError::Expired) => {
            ("question_expired", "error.question_expired")
        }
        HostError::Question(QuestionStoreError::InvalidInput) => {
            ("invalid_input", "error.invalid_input")
        }
        HostError::Question(QuestionStoreError::Conflict) => {
            ("question_conflict", "error.question_conflict")
        }
        HostError::Question(QuestionStoreError::MissingRequired) => (
            "question_missing_required",
            "error.question_missing_required",
        ),
        HostError::Question(QuestionStoreError::Unavailable) => {
            ("storage_unavailable", "error.storage_unavailable")
        }
        HostError::Project(ProjectStoreError::NotFound) => {
            ("project_not_found", "error.project_not_found")
        }
        HostError::Project(ProjectStoreError::InvalidInput) => {
            ("project_invalid", "error.project_invalid")
        }
        HostError::Project(ProjectStoreError::Archived) => {
            ("project_archived", "error.project_archived")
        }
        HostError::Project(ProjectStoreError::Unavailable) => {
            ("project_unavailable", "error.project_unavailable")
        }
        HostError::Memory(MemoryServiceError::Store(MemoryStoreError::NotFound)) => {
            ("memory_not_found", "error.memory_not_found")
        }
        HostError::Memory(
            MemoryServiceError::InvalidTransition | MemoryServiceError::InvalidSupersession,
        ) => (
            "memory_invalid_transition",
            "error.memory_invalid_transition",
        ),
        HostError::Memory(MemoryServiceError::Item(_) | MemoryServiceError::Query(_)) => {
            ("invalid_input", "error.invalid_input")
        }
        HostError::Trip(error) => trip_error_ipc(error),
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
    fn bootstrap_messages_preserve_placeholder_templates() {
        let messages = bootstrap_messages(&Translator::default());
        assert_eq!(
            messages["ui.turn.stats"],
            "Rounds: {rounds} · Tool calls: {tools} · Time: {seconds}s"
        );
        assert_eq!(
            messages["ui.mcp.binary_item"],
            "Binary content ({bytes} bytes)"
        );
        assert_eq!(messages["ui.turn.stopped"], "Stopped. Nothing was sent.");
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
        assert_eq!(
            tool_summary(
                &translator,
                "workspace_list",
                &result(serde_json::json!({
                    "path": "",
                    "depth": 1,
                    "entries": [{"name": "notes"}, {"name": "root.txt"}],
                    "truncated": false
                }))
            ),
            "2 workspace entries"
        );
        assert_eq!(
            tool_summary(
                &translator,
                "workspace_read",
                &result(serde_json::json!({"path": "notes/todo.txt", "content": "hi"}))
            ),
            "Read notes/todo.txt"
        );
        assert_eq!(
            tool_summary(
                &translator,
                "workspace_glob",
                &result(serde_json::json!({
                    "pattern": "**/*.py",
                    "path": "",
                    "matches": ["scripts/a.py", "scripts/b.py"],
                    "truncated": false
                }))
            ),
            "2 file matches"
        );
        assert_eq!(
            tool_summary(
                &translator,
                "workspace_grep",
                &result(serde_json::json!({
                    "pattern": "needle",
                    "matches": [{"path": "notes/todo.txt", "line": 1, "text": "needle"}],
                    "truncated": false
                }))
            ),
            "1 matches"
        );
        assert_eq!(
            tool_summary(
                &translator,
                "list_scripts",
                &result(serde_json::json!({"scripts": [{"path": "a.py"}, {"path": "b.sh"}]}))
            ),
            "2 scripts found"
        );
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
        assert_eq!(
            tool_summary(
                &translator,
                "memory_search",
                &ToolOutcome::Error {
                    code: agent_app::DUPLICATE_TOOL_CALL.to_owned(),
                }
            ),
            "Duplicate request skipped."
        );
    }

    #[test]
    fn summarizes_and_classifies_script_exit_codes() {
        let translator = Translator::default();
        let completed = result(serde_json::json!({"path": "scripts/a.py", "exit_code": 0}));
        let failed = result(serde_json::json!({"path": "scripts/a.py", "exit_code": 1}));
        let terminated = result(serde_json::json!({"path": "scripts/a.py", "exit_code": null}));
        assert_eq!(
            tool_summary(&translator, "run_script", &completed),
            "Script completed."
        );
        assert_eq!(
            tool_summary(&translator, "run_script", &failed),
            "Script exited with code 1"
        );
        assert_eq!(
            tool_summary(&translator, "run_script", &terminated),
            "Script ended without an exit code."
        );
        assert_eq!(tool_state("run_script", &completed), "ok");
        assert_eq!(tool_state("run_script", &failed), "error");
        assert_eq!(tool_state("run_script", &terminated), "error");
        // 其他工具的结果即使带 exit_code 字段也保持原有 ok 语义。
        assert_eq!(
            tool_state(
                "write_file",
                &result(serde_json::json!({"path": "a", "exit_code": 1}))
            ),
            "ok"
        );
        assert_eq!(
            tool_state("memory_search", &result(serde_json::json!({"matches": []}))),
            "ok"
        );
        assert_eq!(
            tool_state(
                "run_script",
                &ToolOutcome::Error {
                    code: "timeout".to_owned()
                }
            ),
            "error"
        );
        assert_eq!(
            tool_state(
                "run_script",
                &ToolOutcome::Error {
                    code: "cancelled".to_owned()
                }
            ),
            "stopped"
        );
    }

    fn conversation_message(message_id: i64, body: MessageBody) -> ConversationMessage {
        ConversationMessage {
            message_id,
            execution_id: ExecutionId::from(Uuid::from_u128(1)),
            body,
            created_at: chrono::DateTime::parse_from_rfc3339("2026-12-28T09:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
        }
    }

    #[test]
    fn maps_blocks_tool_state_and_duration_in_history_views() {
        let translator = Translator::default();
        let record = ToolCallRecord {
            call_id: "call_1".to_owned(),
            name: "write_file".to_owned(),
            arguments: serde_json::json!({"path": "notes/todo.txt", "content": "hi"}),
            outcome: result(serde_json::json!({"path": "notes/todo.txt", "bytes": 2})),
            duration_ms: Some(42),
        };
        let message = conversation_message(
            2,
            MessageBody::Assistant {
                text: Some("Narration.".to_owned()),
                tool_calls: vec![record],
                blocks: vec![
                    AssistantBlock::Reasoning {
                        text: "Think first.".to_owned(),
                    },
                    AssistantBlock::Text {
                        text: "Narration.".to_owned(),
                    },
                    AssistantBlock::ToolCall {
                        call_id: "call_1".to_owned(),
                    },
                ],
            },
        );
        let view = serde_json::to_value(message_view(&message, &translator)).unwrap();
        assert_eq!(
            view["blocks"],
            serde_json::json!([
                {"kind": "reasoning", "text": "Think first."},
                {"kind": "text", "text": "Narration."},
                {"kind": "tool_call", "call_id": "call_1"}
            ])
        );
        assert!(view["tool_calls"][0].get("state").is_none());
        assert_eq!(view["tool_calls"][0]["duration_ms"], 42);
        assert_eq!(view["tool_calls"][0]["outcome"], "result");
        assert!(view["tool_calls"][0].get("arguments").is_none());

        let stopped = ToolCallRecord {
            call_id: "call_2".to_owned(),
            name: "run_script".to_owned(),
            arguments: serde_json::json!({}),
            outcome: ToolOutcome::Error {
                code: "cancelled".to_owned(),
            },
            duration_ms: None,
        };
        let view = serde_json::to_value(tool_view(&stopped, &translator)).unwrap();
        assert!(view.get("state").is_none());
        assert_eq!(view["outcome"], "error");
        assert!(view.get("duration_ms").is_none());

        let failed = ToolCallRecord {
            call_id: "call_3".to_owned(),
            name: "run_script".to_owned(),
            arguments: serde_json::json!({}),
            outcome: ToolOutcome::Error {
                code: "timeout".to_owned(),
            },
            duration_ms: Some(5),
        };
        let view = serde_json::to_value(tool_view(&failed, &translator)).unwrap();
        assert!(view.get("state").is_none());
        assert_eq!(view["duration_ms"], 5);
    }

    #[test]
    fn tool_view_exposes_normalized_artifact_path_and_exit_code() {
        let translator = Translator::default();
        let write = ToolCallRecord {
            call_id: "w1".to_owned(),
            name: "write_file".to_owned(),
            arguments: serde_json::json!({"path": "notes/./todo.txt", "content": "x"}),
            outcome: result(serde_json::json!({"path": "notes/./todo.txt", "bytes": 1})),
            duration_ms: None,
        };
        let view = serde_json::to_value(tool_view(&write, &translator)).unwrap();
        assert_eq!(view["path"], "notes/todo.txt");
        assert!(view.get("exit_code").is_none());

        let run = ToolCallRecord {
            call_id: "r1".to_owned(),
            name: "run_script".to_owned(),
            arguments: serde_json::json!({"path": "scripts/demo.py"}),
            outcome: result(
                serde_json::json!({"path": "scripts/demo.py", "exit_code": 2, "stdout": "", "stderr": ""}),
            ),
            duration_ms: Some(12),
        };
        let view = serde_json::to_value(tool_view(&run, &translator)).unwrap();
        assert_eq!(view["path"], "scripts/demo.py");
        assert_eq!(view["exit_code"], 2);

        for record in [
            ToolCallRecord {
                call_id: "read".to_owned(),
                name: "workspace_read".to_owned(),
                arguments: serde_json::json!({"path": "a.txt"}),
                outcome: result(serde_json::json!({"path": "a.txt", "content": "x"})),
                duration_ms: None,
            },
            ToolCallRecord {
                call_id: "ask".to_owned(),
                name: "ask_question".to_owned(),
                arguments: serde_json::json!({"question": "Which?"}),
                outcome: result(serde_json::json!({"batch_id": "batch"})),
                duration_ms: None,
            },
            ToolCallRecord {
                call_id: "mcp".to_owned(),
                name: "mcp/tavily/tavily_search".to_owned(),
                arguments: serde_json::json!({"query": "x"}),
                outcome: result(serde_json::json!({"path": "nested.txt", "results": []})),
                duration_ms: None,
            },
            ToolCallRecord {
                call_id: "denied".to_owned(),
                name: "write_file".to_owned(),
                arguments: serde_json::json!({"path": "notes/blocked.txt", "content": "x"}),
                outcome: ToolOutcome::Error {
                    code: "permission_denied".to_owned(),
                },
                duration_ms: None,
            },
        ] {
            let view = serde_json::to_value(tool_view(&record, &translator)).unwrap();
            assert!(
                view.get("path").is_none(),
                "{} must not expose an artifact path",
                record.name
            );
            assert!(
                view.get("exit_code").is_none(),
                "{} must not expose a script exit code",
                record.name
            );
        }
    }

    #[test]
    fn legacy_messages_synthesize_blocks_when_history_has_none() {
        let translator = Translator::default();
        let message = conversation_message(
            3,
            MessageBody::Assistant {
                text: Some("Legacy reply.".to_owned()),
                tool_calls: vec![ToolCallRecord {
                    call_id: "call_legacy".to_owned(),
                    name: "memory_search".to_owned(),
                    arguments: serde_json::json!({"query": "tea"}),
                    outcome: result(serde_json::json!({"matches": []})),
                    duration_ms: None,
                }],
                blocks: Vec::new(),
            },
        );
        let view = serde_json::to_value(message_view(&message, &translator)).unwrap();
        assert_eq!(
            view["blocks"],
            serde_json::json!([
                {"kind": "text", "text": "Legacy reply."},
                {"kind": "tool_call", "call_id": "call_legacy"}
            ])
        );
        assert!(view["tool_calls"][0].get("state").is_none());
        let user = conversation_message(4, MessageBody::User("Question".to_owned()));
        let user_view = serde_json::to_value(message_view(&user, &translator)).unwrap();
        assert!(user_view.get("blocks").is_none());
    }

    fn correlation(project: Option<&str>) -> StreamCorrelation {
        StreamCorrelation {
            request_id: "req-1".to_owned(),
            session_id: "session-1".to_owned(),
            project_id: project.map(str::to_owned),
        }
    }

    #[test]
    fn bounds_live_tool_events_and_large_result_bodies_safely() {
        assert_eq!(bounded_text("hello", 10), ("hello".to_owned(), false));
        assert_eq!(bounded_text("a你b", 4), ("a…".to_owned(), true));
        let translator = Translator::default();
        let with_project = correlation(Some("project-1"));
        let reset = serde_json::to_value(ModelStreamEvent::reset(&with_project)).unwrap();
        assert_eq!(
            reset,
            serde_json::json!({
                "request_id": "req-1",
                "session_id": "session-1",
                "project_id": "project-1",
                "kind": "reset"
            })
        );
        let inbox = serde_json::to_value(ModelStreamEvent::reset(&correlation(None))).unwrap();
        assert!(inbox.get("project_id").is_some());
        assert!(inbox["project_id"].is_null());
        let started = serde_json::to_value(ModelStreamEvent::tool_started(
            &with_project,
            "call_1",
            "run_script",
        ))
        .unwrap();
        assert_eq!(
            started,
            serde_json::json!({
                "request_id": "req-1",
                "session_id": "session-1",
                "project_id": "project-1",
                "kind": "tool_started",
                "call_id": "call_1",
                "name": "run_script",
                "state": "running"
            })
        );
        assert!(started.get("text").is_none());
        assert!(started.get("arguments").is_none());

        let finished = serde_json::to_value(ModelStreamEvent::tool_finished(
            &with_project,
            &translator,
            "call_1",
            "write_file",
            &result(serde_json::json!({"path": "notes/todo.txt", "bytes": 2})),
            Some(42),
        ))
        .unwrap();
        assert_eq!(
            finished,
            serde_json::json!({
                "request_id": "req-1",
                "session_id": "session-1",
                "project_id": "project-1",
                "kind": "tool_finished",
                "call_id": "call_1",
                "name": "write_file",
                "state": "ok",
                "summary": "File written: notes/todo.txt",
                "outcome": "result",
                "duration_ms": 42
            })
        );
        assert!(finished.get("body").is_none());
        assert!(finished.get("value").is_none());

        let failed_script = serde_json::to_value(ModelStreamEvent::tool_finished(
            &with_project,
            &translator,
            "call_3",
            "run_script",
            &result(serde_json::json!({"path": "scripts/probe.py", "exit_code": 1})),
            Some(12),
        ))
        .unwrap();
        assert_eq!(failed_script["state"], "error");
        assert_eq!(failed_script["summary"], "Script exited with code 1");
        assert_eq!(failed_script["outcome"], "result");

        let cancelled = serde_json::to_value(ModelStreamEvent::tool_finished(
            &with_project,
            &translator,
            "call_2",
            "run_script",
            &ToolOutcome::Error {
                code: "cancelled".to_owned(),
            },
            None,
        ))
        .unwrap();
        assert_eq!(cancelled["state"], "stopped");
        assert_eq!(cancelled["outcome"], "error");
        assert!(cancelled.get("duration_ms").is_none());

        let large = ToolCallRecord {
            call_id: "call_big".to_owned(),
            name: "memory_search".to_owned(),
            arguments: serde_json::json!({}),
            outcome: result(serde_json::json!({"value": "你".repeat(4000)})),
            duration_ms: None,
        };
        let body = tool_view(&large, &translator).body.unwrap();
        assert!(body.len() <= 4000);
        assert!(body.ends_with('…'));
        assert!(std::str::from_utf8(body.as_bytes()).is_ok());
    }

    #[test]
    fn active_turn_guard_releases_only_its_own_session_and_request() {
        let session_a = ConversationId::from(Uuid::from_u128(10));
        let session_b = ConversationId::from(Uuid::from_u128(11));
        let first_request = Uuid::from_u128(1);
        let active = Mutex::new(HashMap::from([
            (
                session_a,
                ActiveTurn {
                    request_id: first_request,
                    cancellation: Cancellation::new(),
                },
            ),
            (
                session_b,
                ActiveTurn {
                    request_id: Uuid::from_u128(2),
                    cancellation: Cancellation::new(),
                },
            ),
        ]));
        {
            let _guard = ActiveTurnGuard {
                active: &active,
                session_id: session_a,
                request_id: Uuid::from_u128(9),
            };
        }
        assert_eq!(active.lock().unwrap().len(), 2);
        {
            let _guard = ActiveTurnGuard {
                active: &active,
                session_id: session_a,
                request_id: first_request,
            };
        }
        let active = active.lock().unwrap();
        assert_eq!(active.len(), 1);
        assert!(active.contains_key(&session_b));
    }

    #[test]
    fn targeted_cancel_only_cancels_the_selected_session() {
        let session_a = ConversationId::from(Uuid::from_u128(10));
        let session_b = ConversationId::from(Uuid::from_u128(11));
        let cancel_a = Cancellation::new();
        let cancel_b = Cancellation::new();
        let active = Mutex::new(HashMap::from([
            (
                session_a,
                ActiveTurn {
                    request_id: Uuid::from_u128(1),
                    cancellation: cancel_a.clone(),
                },
            ),
            (
                session_b,
                ActiveTurn {
                    request_id: Uuid::from_u128(2),
                    cancellation: cancel_b.clone(),
                },
            ),
        ]));
        assert!(cancel_active_turn(&active, session_a));
        assert!(cancel_a.is_cancelled());
        assert!(!cancel_b.is_cancelled());
        assert!(!cancel_active_turn(
            &active,
            ConversationId::from(Uuid::from_u128(12))
        ));
    }

    #[test]
    fn parses_explicit_session_and_project_targets() {
        let default = ConversationId::from(Uuid::from_u128(10));
        assert_eq!(parse_session_id(default, None), Ok(default));
        assert_eq!(parse_session_id(default, Some("  ")), Ok(default));
        let session_id = Uuid::from_u128(20);
        assert_eq!(
            parse_session_id(default, Some(&session_id.to_string())),
            Ok(ConversationId::from(session_id))
        );
        assert!(parse_session_id(default, Some("not-a-uuid")).is_err());

        let project_id = Uuid::from_u128(30);
        assert_eq!(parse_project_id(None), Ok(None));
        assert_eq!(
            parse_project_id(Some(&project_id.to_string())),
            Ok(Some(ProjectId::from(project_id)))
        );
        assert!(parse_project_id(Some("bad")).is_err());
        assert!(project_matches(
            None,
            None,
            Some(ProjectId::from(project_id))
        ));
        assert!(project_matches(
            Some(ProjectId::from(project_id)),
            None,
            Some(ProjectId::from(project_id))
        ));
        assert!(!project_matches(
            Some(ProjectId::from(project_id)),
            None,
            None
        ));
        assert!(!project_matches(
            Some(ProjectId::from(project_id)),
            None,
            Some(ProjectId::from(Uuid::from_u128(31)))
        ));
        // 显式 Inbox 必须仍是 Inbox，且不能同时携带项目。
        assert!(project_matches(None, Some(true), None));
        assert!(!project_matches(
            None,
            Some(true),
            Some(ProjectId::from(project_id))
        ));
        assert!(!project_matches(
            Some(ProjectId::from(project_id)),
            Some(true),
            None
        ));
        // 显式非 Inbox 要求会话确有项目。
        assert!(!project_matches(None, Some(false), None));
        assert!(project_matches(
            None,
            Some(false),
            Some(ProjectId::from(project_id))
        ));
        assert!(project_matches(
            Some(ProjectId::from(project_id)),
            Some(false),
            Some(ProjectId::from(project_id))
        ));
        assert!(!project_matches(
            Some(ProjectId::from(project_id)),
            Some(false),
            Some(ProjectId::from(Uuid::from_u128(31)))
        ));
    }

    #[test]
    fn turn_view_carries_target_correlation() {
        let view = TurnView {
            request_id: "req-1".to_owned(),
            session_id: "session-1".to_owned(),
            project_id: Some("project-1".to_owned()),
            status: "completed".to_owned(),
            reply: Some("Done.".to_owned()),
            error: None,
            messages: Vec::new(),
            stats: None,
            hook_runs: Vec::new(),
        };
        let json = serde_json::to_value(view).unwrap();
        assert_eq!(json["request_id"], "req-1");
        assert_eq!(json["session_id"], "session-1");
        assert_eq!(json["project_id"], "project-1");
        let inbox = TurnView {
            request_id: "req-2".to_owned(),
            session_id: "session-2".to_owned(),
            project_id: None,
            status: "failed".to_owned(),
            reply: None,
            error: None,
            messages: Vec::new(),
            stats: None,
            hook_runs: Vec::new(),
        };
        let json = serde_json::to_value(inbox).unwrap();
        assert!(json.get("project_id").is_some());
        assert!(json["project_id"].is_null());
    }

    #[test]
    fn turn_view_serializes_hook_runs_with_stable_fields() {
        use agent_core::hook::{HookOutcome, HookPoint, HookRunRecord, HookSource};

        let view = TurnView {
            request_id: "req-hooks".to_owned(),
            session_id: "session-hooks".to_owned(),
            project_id: None,
            status: "completed".to_owned(),
            reply: Some("Done.".to_owned()),
            error: None,
            messages: Vec::new(),
            stats: None,
            hook_runs: vec![
                HookRunRecord {
                    point: HookPoint::PreToolUse,
                    name: "guard".to_owned(),
                    source: HookSource::User,
                    duration_ms: 12,
                    outcome: HookOutcome::Denied,
                    decision_code: Some("hook_denied".to_owned()),
                },
                HookRunRecord {
                    point: HookPoint::PostToolUse,
                    name: "memory-context".to_owned(),
                    source: HookSource::Builtin,
                    duration_ms: 0,
                    outcome: HookOutcome::Ok,
                    decision_code: None,
                },
            ],
        };
        let json = serde_json::to_value(view).unwrap();
        assert_eq!(
            json["hook_runs"],
            serde_json::json!([
                {
                    "point": "pre_tool_use",
                    "name": "guard",
                    "source": "user",
                    "duration_ms": 12,
                    "outcome": "denied",
                    "decision_code": "hook_denied"
                },
                {
                    "point": "post_tool_use",
                    "name": "memory-context",
                    "source": "builtin",
                    "duration_ms": 0,
                    "outcome": "ok"
                }
            ])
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
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<Vec<DispatchView>, UiError> {
    let execution = parse_execution_id(&state, &execution_id)?;
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let records = state
        .host()
        .dispatches(&target.scope, execution)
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
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<Vec<DispatchView>, UiError> {
    let execution = parse_execution_id(&state, &execution_id)?;
    if call_id.trim().is_empty() {
        return Err(invalid_input(&state));
    }
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    state
        .host()
        .resolve_dispatch(
            &target.scope,
            execution,
            &call_id,
            resolution_outcome(resolution),
        )
        .await
        .map_err(|error| ui_error(&state, &error))?;
    let records = state
        .host()
        .dispatches(&target.scope, execution)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(records.into_iter().map(dispatch_view).collect())
}

#[cfg(test)]
mod dispatch_ipc_tests {
    use super::*;
    use agent_infra::mcp::{McpPromptMessage, McpRemoteSkillFile};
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

    #[test]
    fn maps_mcp_capability_read_views() {
        let server_id = McpServerId::try_from("echo").unwrap();
        let resource = mcp_resource_view(McpResourceContent {
            server_id: server_id.clone(),
            uri: "doc://guide".to_owned(),
            items: vec![
                McpResourceItem::Text {
                    uri: "doc://guide".to_owned(),
                    mime_type: Some("text/plain".to_owned()),
                    text: "hello".to_owned(),
                },
                McpResourceItem::Binary {
                    uri: "doc://blob".to_owned(),
                    mime_type: None,
                    bytes: 8,
                },
                McpResourceItem::Unsupported,
            ],
            truncated: true,
        });
        assert_eq!(resource.server_id, "echo");
        assert!(resource.truncated);
        assert_eq!(resource.items.len(), 3);
        assert_eq!(resource.items[0].kind, "text");
        assert_eq!(resource.items[0].text.as_deref(), Some("hello"));
        assert_eq!(resource.items[1].kind, "binary");
        assert_eq!(resource.items[1].bytes, Some(8));
        assert_eq!(resource.items[2].kind, "unsupported");

        let prompt = mcp_prompt_view(McpPromptResult {
            server_id: server_id.clone(),
            name: "summarize".to_owned(),
            messages: vec![McpPromptMessage {
                role: "user".to_owned(),
                text: "topic".to_owned(),
            }],
            truncated: false,
        });
        assert_eq!(prompt.name, "summarize");
        assert_eq!(prompt.messages[0].role, "user");
        assert_eq!(prompt.messages[0].text, "topic");

        let manifest = McpRemoteSkill {
            server_id: server_id.clone(),
            name: "notes".to_owned(),
            description: "Remote notes".to_owned(),
            version: "1.0.0".to_owned(),
            digest: "deadbeef".to_owned(),
            files: vec![McpRemoteSkillFile {
                path: "guide.md".to_owned(),
                digest: Some("cafebabe".to_owned()),
            }],
        };
        let loaded = mcp_loaded_skill_view(McpLoadedRemoteSkill {
            skill: manifest,
            instructions: "read me".to_owned(),
            truncated: false,
        });
        assert_eq!(loaded.skill.name, "notes");
        assert_eq!(loaded.instructions, "read me");
        assert_eq!(loaded.skill.files.len(), 1);

        let file = mcp_skill_file_view(McpRemoteSkillFileContent {
            server_id,
            skill: "notes".to_owned(),
            path: "guide.md".to_owned(),
            digest: Some("cafebabe".to_owned()),
            text: "content".to_owned(),
            truncated: true,
        });
        assert_eq!(file.skill, "notes");
        assert!(file.truncated);
    }

    fn temporary_open_directory(label: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("soma-open-{label}-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn validates_open_with_application_bundles_and_launch_arguments() {
        let directory = temporary_open_directory("bundle");
        let app = directory.join("Preview.app");
        std::fs::create_dir_all(&app).unwrap();
        let fake_app = directory.join("Fake.app");
        std::fs::write(&fake_app, b"not a bundle").unwrap();
        let plain_directory = directory.join("Documents");
        std::fs::create_dir_all(&plain_directory).unwrap();

        assert_eq!(
            validate_application_bundle(&app).unwrap(),
            std::fs::canonicalize(&app).unwrap()
        );
        assert!(validate_application_bundle(&fake_app).is_err());
        assert!(validate_application_bundle(&plain_directory).is_err());
        assert!(validate_application_bundle(&directory.join("Missing.app")).is_err());
        assert!(validate_application_bundle(Path::new("Preview.app")).is_err());
        assert!(validate_application_bundle(Path::new("")).is_err());

        let target = Path::new("/Users/example/workspace/a b.pdf");
        assert_eq!(
            open_launch_args(target, None),
            vec![OsString::from("/Users/example/workspace/a b.pdf")]
        );
        assert_eq!(
            open_launch_args(target, Some(&app)),
            vec![
                OsString::from("-a"),
                app.as_os_str().to_os_string(),
                target.as_os_str().to_os_string(),
            ]
        );
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn maps_context_checkpoint_with_bounded_summary() {
        let created_at = chrono::Utc.timestamp_opt(1_800_000_000, 0).unwrap();
        let checkpoint = |summary: String| agent_core::conversation::CompactionCheckpoint {
            checkpoint_id: Uuid::from_u128(7),
            previous_checkpoint_id: None,
            execution_id: None,
            shadowed_from_message_id: 2,
            shadowed_to_message_id: 9,
            summary_bytes: summary.len() as u32,
            summary,
            model: "deepseek-chat".to_owned(),
            prompt_version: 3,
            input_tokens: Some(1200),
            output_tokens: Some(180),
            created_at,
        };

        let short = context_checkpoint_view(checkpoint("Summary text".to_owned()));
        assert_eq!(short.checkpoint_id, Uuid::from_u128(7).to_string());
        assert_eq!(short.shadowed_from_message_id, 2);
        assert_eq!(short.shadowed_to_message_id, 9);
        assert_eq!(short.summary, "Summary text");
        assert!(!short.summary_truncated);
        assert_eq!(short.model, "deepseek-chat");
        assert_eq!(short.prompt_version, 3);
        assert_eq!(short.input_tokens, Some(1200));
        assert_eq!(short.output_tokens, Some(180));
        assert_eq!(short.created_at, created_at.to_rfc3339());

        let long = "é".repeat(MAX_CONTEXT_SUMMARY_BYTES);
        let truncated = context_checkpoint_view(checkpoint(long));
        assert!(truncated.summary_truncated);
        assert!(truncated.summary.len() <= MAX_CONTEXT_SUMMARY_BYTES);
        assert!(truncated.summary.ends_with('…'));
        assert!(truncated.summary.chars().all(|ch| ch == 'é' || ch == '…'));
        assert!(truncated.summary.is_char_boundary(truncated.summary.len()));
    }

    #[test]
    fn maps_terminal_snapshot_status_and_metadata() {
        let snapshot = TerminalSnapshot {
            terminal_id: "019fb000-0000-7000-8000-000000000001".to_owned(),
            status: agent_host::TerminalStatus::Exited,
            exit_code: Some(0),
            signal: None,
            data: "hello\r\n".to_owned(),
            next_cursor: 7,
            truncated: true,
            has_more: false,
            cols: 100,
            rows: 30,
        };
        let view = terminal_snapshot_view(snapshot);
        assert_eq!(view.status, "exited");
        assert_eq!(view.exit_code, Some(0));
        assert_eq!(view.next_cursor, 7);
        assert!(view.truncated);
        assert_eq!((view.cols, view.rows), (100, 30));
    }

    #[test]
    fn lists_installed_applications_sorted_and_bounded() {
        let directory = temporary_open_directory("apps");
        std::fs::create_dir_all(directory.join("Beta.app")).unwrap();
        std::fs::create_dir_all(directory.join("alpha.app")).unwrap();
        std::fs::create_dir_all(directory.join("Containing/Inner.app")).unwrap();
        std::fs::write(directory.join("Fake.app"), b"file").unwrap();
        std::fs::write(directory.join("notes.txt"), b"text").unwrap();

        let apps = collect_open_with_applications(&[directory.clone(), directory.clone()]);
        assert_eq!(
            apps.iter().map(|app| app.name.as_str()).collect::<Vec<_>>(),
            vec!["alpha", "Beta"]
        );
        assert!(apps.iter().all(|app| app.path.ends_with(".app")));
        let _ = std::fs::remove_dir_all(&directory);
    }
}
