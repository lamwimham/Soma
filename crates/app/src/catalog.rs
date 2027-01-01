//! 桌面呈现层的消息目录、语言选择与伪本地化。
//!
//! 应用对外只传稳定错误码与结构化数据；文案在展示边界按 key + 命名参数渲染。首选语言
//! 按用户显式偏好、平台语言、英语回退；缺少 key 时回退英语，再退回 key 本身，绝不
//! 拼接未翻译的句子。伪本地化用于验证覆盖面与占位符完整性，不作为发布语言。

use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

pub const FALLBACK_LOCALE: &str = "en";
const MAX_SUBTAGS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CatalogError {
    #[error("locale is not a valid BCP 47 tag")]
    InvalidLocale,
    #[error("message template is malformed")]
    MalformedTemplate,
    #[error("message template is missing a required argument")]
    MissingArgument,
    #[error("message key is not defined in the fallback catalog")]
    UnknownKey,
}

/// 只校验结构与安全性；不解析区域、文字系统或语言协商细节。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Locale(String);

impl Locale {
    pub fn parse(value: &str) -> Result<Self, CatalogError> {
        let mut parts = value.split('-');
        let language = parts.next().ok_or(CatalogError::InvalidLocale)?;
        if !(2..=3).contains(&language.len())
            || !language.bytes().all(|byte| byte.is_ascii_lowercase())
        {
            return Err(CatalogError::InvalidLocale);
        }
        let mut subtags = 0;
        for part in parts {
            if part.is_empty()
                || part.len() > 8
                || !part.bytes().all(|byte| byte.is_ascii_alphanumeric())
            {
                return Err(CatalogError::InvalidLocale);
            }
            subtags += 1;
            if subtags > MAX_SUBTAGS {
                return Err(CatalogError::InvalidLocale);
            }
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 显式用户偏好优先，其次是平台语言，最后是英语。
pub fn resolve_locale(explicit: Option<&Locale>, platform: Option<&Locale>) -> Locale {
    explicit
        .or(platform)
        .cloned()
        .unwrap_or_else(|| Locale(FALLBACK_LOCALE.to_owned()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TemplatePart {
    Literal(String),
    Placeholder(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageTemplate {
    parts: Vec<TemplatePart>,
}

impl MessageTemplate {
    pub fn parse(template: &str) -> Result<Self, CatalogError> {
        let mut parts = Vec::new();
        let mut rest = template;
        while let Some(open) = rest.find('{') {
            let literal = &rest[..open];
            if !literal.is_empty() {
                parts.push(TemplatePart::Literal(literal.to_owned()));
            }
            let after_open = &rest[open + 1..];
            let close = after_open
                .find('}')
                .ok_or(CatalogError::MalformedTemplate)?;
            let name = &after_open[..close];
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
            {
                return Err(CatalogError::MalformedTemplate);
            }
            parts.push(TemplatePart::Placeholder(name.to_owned()));
            rest = &after_open[close + 1..];
        }
        if rest.contains('}') {
            return Err(CatalogError::MalformedTemplate);
        }
        if !rest.is_empty() {
            parts.push(TemplatePart::Literal(rest.to_owned()));
        }
        if parts.is_empty() {
            return Err(CatalogError::MalformedTemplate);
        }
        Ok(Self { parts })
    }

    pub fn placeholders(&self) -> BTreeSet<&str> {
        self.parts
            .iter()
            .filter_map(|part| match part {
                TemplatePart::Placeholder(name) => Some(name.as_str()),
                TemplatePart::Literal(_) => None,
            })
            .collect()
    }

    /// 返回保留占位符的模板文本，供前端在收到目录后用运行时参数格式化。
    pub fn template_text(&self) -> String {
        let mut rendered = String::new();
        for part in &self.parts {
            match part {
                TemplatePart::Literal(text) => rendered.push_str(text),
                TemplatePart::Placeholder(name) => {
                    rendered.push('{');
                    rendered.push_str(name);
                    rendered.push('}');
                }
            }
        }
        rendered
    }

    pub fn render(&self, arguments: &[(&str, &str)]) -> Result<String, CatalogError> {
        let provided: BTreeMap<&str, &str> = arguments.iter().copied().collect();
        let mut rendered = String::new();
        for part in &self.parts {
            match part {
                TemplatePart::Literal(text) => rendered.push_str(text),
                TemplatePart::Placeholder(name) => {
                    let value = provided
                        .get(name.as_str())
                        .ok_or(CatalogError::MissingArgument)?;
                    rendered.push_str(value);
                }
            }
        }
        Ok(rendered)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalog {
    locale: Locale,
    messages: BTreeMap<&'static str, MessageTemplate>,
}

impl Catalog {
    pub fn locale(&self) -> &Locale {
        &self.locale
    }

    pub fn template(&self, key: &str) -> Option<&MessageTemplate> {
        self.messages.get(key)
    }

    pub fn keys(&self) -> impl Iterator<Item = &&'static str> {
        self.messages.keys()
    }

    /// 英语是维护源语言，也是缺失 key 的回退目录。
    pub fn english() -> Self {
        let mut messages = BTreeMap::new();
        for (key, template) in ENGLISH_MESSAGES {
            messages.insert(
                *key,
                MessageTemplate::parse(template).expect("valid catalog"),
            );
        }
        Self {
            locale: Locale(FALLBACK_LOCALE.to_owned()),
            messages,
        }
    }

    /// 伪本地化：保留占位符，只给文字加标记，用于验证覆盖面和渲染。
    pub fn pseudo_localized() -> Self {
        let mut messages = BTreeMap::new();
        for (key, template) in ENGLISH_MESSAGES {
            let pseudo = format!("⟦{template}⟧");
            messages.insert(
                *key,
                MessageTemplate::parse(&pseudo).expect("valid catalog"),
            );
        }
        Self {
            locale: Locale::parse("en-XA").expect("valid pseudo locale"),
            messages,
        }
    }
}

/// 展示边界使用的翻译器：激活语言缺失时回退英语，再回退 key。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Translator {
    active: Catalog,
    fallback: Catalog,
}

impl Default for Translator {
    fn default() -> Self {
        Self::new(Catalog::english())
    }
}

impl Translator {
    pub fn new(active: Catalog) -> Self {
        Self {
            active,
            fallback: Catalog::english(),
        }
    }

    pub fn for_preference(explicit: Option<&Locale>, platform: Option<&Locale>) -> Self {
        let locale = resolve_locale(explicit, platform);
        if locale.as_str() == FALLBACK_LOCALE {
            Self::default()
        } else {
            // 当前只发布英语；非英语偏好先按英语目录运行，后续语言以独立目录接入。
            let mut catalog = Catalog::english();
            catalog.locale = locale;
            Self::new(catalog)
        }
    }

    pub fn active_locale(&self) -> &Locale {
        self.active.locale()
    }

    /// 当前目录中保留占位符的模板文本；用于交给前端做运行时格式化。
    pub fn template_text(&self, key: &str) -> Option<String> {
        self.active
            .template(key)
            .or_else(|| self.fallback.template(key))
            .map(MessageTemplate::template_text)
    }

    /// 渲染失败时返回稳定 key 或缺失参数提示，绝不返回未翻译的内部文本。
    pub fn translate(&self, key: &str, arguments: &[(&str, &str)]) -> String {
        self.translate_strict(key, arguments)
            .unwrap_or_else(|error| match error {
                CatalogError::MissingArgument => format!("{key}.missing_argument"),
                CatalogError::MalformedTemplate => format!("{key}.malformed"),
                CatalogError::UnknownKey | CatalogError::InvalidLocale => key.to_owned(),
            })
    }

    pub fn translate_strict(
        &self,
        key: &str,
        arguments: &[(&str, &str)],
    ) -> Result<String, CatalogError> {
        if let Some(template) = self.active.template(key) {
            return template.render(arguments);
        }
        if let Some(template) = self.fallback.template(key) {
            return template.render(arguments);
        }
        Err(CatalogError::UnknownKey)
    }
}

const ENGLISH_MESSAGES: &[(&str, &str)] = &[
    ("app.title", "Soma"),
    (
        "app.offline_notice",
        "The model provider is unavailable. Your input was saved for retry.",
    ),
    ("action.send", "Send"),
    ("action.retry", "Retry"),
    ("action.cancel", "Cancel"),
    ("action.search", "Search"),
    ("action.save", "Save"),
    ("action.approve", "Approve"),
    ("action.reject", "Reject"),
    ("action.inspect", "Inspect"),
    ("action.delete", "Delete"),
    ("action.hide", "Hide"),
    ("conversation.empty", "Start a conversation."),
    (
        "conversation.restore_failed",
        "The saved conversation could not be restored.",
    ),
    ("conversation.restarted", "Conversation restored."),
    ("timeline.model_response", "Model response"),
    ("tool.memory_matches", "{count} memory matches"),
    ("tool.memory_proposed", "Memory suggested for confirmation."),
    ("tool.memory_written", "Memory saved."),
    ("tool.memory_loaded", "Memory loaded."),
    ("tool.trips_listed", "{count} trips"),
    ("tool.trip_loaded", "Trip loaded."),
    ("tool.trip_updated", "Trip updated."),
    ("tool.session_matches", "{count} session matches"),
    ("tool.session_loaded", "Session entry loaded."),
    ("tool.scripts_found", "{count} scripts found"),
    ("tool.skill_loaded", "Skill loaded: {id}"),
    ("tool.file_written", "File written: {path}"),
    ("tool.workspace_listed", "{count} workspace entries"),
    ("tool.file_read", "Read {path}"),
    ("tool.script_completed", "Script completed."),
    ("tool.script_exited", "Script exited with code {code}"),
    ("tool.script_terminated", "Script ended without an exit code."),
    ("tool.workspace_matched", "{count} file matches"),
    ("tool.workspace_grep_matches", "{count} matches"),
    ("tool.result", "Tool completed."),
    ("tool.error", "Tool failed: {code}"),
    ("tool.duplicate_call", "Duplicate request skipped."),
    ("timeline.tool_call", "Tool call: {tool}"),
    ("timeline.tool_result", "Tool result: {outcome}"),
    ("timeline.status.cancelled", "Cancelled"),
    ("timeline.status.timed_out", "Timed out"),
    ("timeline.status.failed", "Failed"),
    ("timeline.status.completed", "Completed"),
    (
        "error.provider_unavailable",
        "The model provider is unavailable.",
    ),
    (
        "error.credential_unavailable",
        "The model credential is unavailable.",
    ),
    ("error.storage_unavailable", "Local storage is unavailable."),
    ("error.policy_denied", "The action was denied by policy."),
    (
        "error.changed_scope",
        "The action changed and must be approved again.",
    ),
    (
        "error.stale_policy",
        "The policy changed. Please try again.",
    ),
    ("error.timeout", "The operation timed out."),
    ("error.cancelled", "The operation was cancelled."),
    (
        "error.unknown_outcome",
        "The result is unknown. Check before retrying.",
    ),
    (
        "error.audit_unavailable",
        "Audit storage is unavailable. The action was not performed.",
    ),
    ("memory.saved", "Memory item saved."),
    ("memory.deleted", "Memory item deleted."),
    ("memory.updated", "Memory item updated."),
    ("memory.confirmed", "Memory confirmed."),
    ("memory.dismissed", "Memory suggestion dismissed."),
    ("memory.inspect_empty", "No retained memory matches."),
    ("memory.scope", "Agent-scoped memory"),
    ("skill.loaded", "Skill loaded: {id}"),
    ("skill.not_found", "No matching Skill was found."),
    (
        "skill.duplicate",
        "More than one Skill matches. Choose a scope.",
    ),
    (
        "skill.changed",
        "The Skill changed since it was discovered.",
    ),
    (
        "skill.invalid_path",
        "The Skill path is outside its source directory.",
    ),
    ("error.generic", "Something went wrong."),
    ("error.model_denied", "The model request was denied."),
    ("error.hook_denied", "A hook denied the turn."),
    (
        "error.execution_in_progress",
        "Another response is still running.",
    ),
    ("error.round_limit", "The model reached its round limit."),
    (
        "error.context_budget",
        "The conversation is too long to send.",
    ),
    ("error.response_limit", "The model response was too large."),
    ("error.empty_reply", "The model returned an empty reply."),
    ("error.invalid_input", "The input is not valid."),
    ("error.memory_not_found", "This memory item is no longer available."),
    (
        "error.memory_invalid_transition",
        "This memory item cannot take that action.",
    ),
    (
        "error.context_overflow",
        "The conversation exceeds the model's context window.",
    ),
    ("error.context_not_found", "No compacted context yet."),
    ("error.permission_denied", "This action is unavailable in Read Only mode."),
    ("error.terminal_not_found", "This terminal is no longer available."),
    ("error.terminal_limit_reached", "Too many terminals are open."),
    ("error.terminal_closed", "This terminal has closed."),
    ("error.terminal_unavailable", "The terminal is unavailable."),
    (
        "error.interrupted",
        "The last turn was interrupted before it finished.",
    ),
    ("status.ready", "Ready"),
    ("status.thinking", "Working..."),
    ("ui.timeline_empty", "No messages yet."),
    ("ui.memory_placeholder", "Search retained memory"),
    ("ui.memory_capture_placeholder", "Save a memory item"),
    ("ui.memory.title", "Memory"),
    ("ui.memory.eyebrow", "Retained context"),
    (
        "ui.memory.subtitle",
        "Review, search, inspect, and remove what Soma remembers for this agent.",
    ),
    ("ui.memory.initial", "Search or save a memory."),
    ("ui.memory_empty", "No retained memory matches."),
    ("ui.memory.scope_filter", "Scope"),
    ("ui.memory.scope.all", "All scopes"),
    ("ui.memory.scope.global", "Global"),
    ("ui.memory.scope.project", "Project"),
    ("ui.memory.scope.trip", "Trip"),
    ("ui.memory.kind", "Kind"),
    ("ui.memory.kind.fact", "Fact"),
    ("ui.memory.kind.preference", "Preference"),
    ("ui.memory.kind.knowledge", "Knowledge"),
    ("ui.memory.kind.profile", "Profile"),
    ("ui.memory.kind.constraint", "Constraint"),
    ("ui.memory.kind.relationship", "Relationship"),
    ("ui.memory.kind.past_trip_insight", "Past trip insight"),
    ("ui.memory.kind.note", "Note"),
    ("ui.memory.source_ref", "Secret reference"),
    ("ui.memory.source_ref_placeholder", "Opaque secret reference (required for secret refs)"),
    ("ui.memory.forget_scope", "Forget scope"),
    ("ui.memory.last_used", "Last used"),
    ("ui.memory.use_count", "Times used"),
    ("ui.memory.sensitivity", "Sensitivity"),
    ("ui.memory.sensitivity.normal", "Normal"),
    ("ui.memory.sensitivity.sensitive", "Sensitive"),
    ("ui.memory.sensitivity.secret_ref", "Secret reference"),
    ("ui.memory.redacted", "Redacted content"),
    ("ui.memory.export", "Export"),
    ("ui.memory.exported", "Memory exported."),
    ("ui.memory.forget_all", "Forget all"),
    ("ui.memory.confirm_forget", "Confirm forget all"),
    ("ui.memory.forgotten", "Retained memory cleared."),
    ("ui.memory.need_query", "Type something to search."),
    ("ui.memory.need_content", "Add some text to save."),
    ("ui.memory.candidates_title", "Needs your attention"),
    (
        "ui.memory.candidates_note",
        "Only uncertain or sensitive memories appear here.",
    ),
    ("ui.memory.confirm", "Confirm"),
    ("ui.memory.dismiss", "Dismiss"),
    ("ui.memory.hide", "Hide"),
    ("ui.memory.confirm_delete", "Confirm delete"),
    ("ui.memory.edit", "Edit"),
    ("ui.memory.save_edit", "Save edit"),
    ("ui.memory.cancel_edit", "Cancel"),
    ("ui.memory.updated", "Updated"),
    ("ui.memory.source", "Source"),
    ("ui.memory.id", "Memory ID"),
    ("ui.memory.status", "Status"),
    ("ui.memory.confidence", "Confidence"),
    ("ui.memory.valid_until", "Valid until"),
    ("ui.skill_empty", "No skills discovered."),
    ("ui.skills.title", "Skills"),
    ("ui.skills.eyebrow", "Local capabilities"),
    (
        "ui.skills.subtitle",
        "Skills loaded on demand from this agent's local folders.",
    ),
    ("ui.skills.refresh", "Refresh"),
    ("ui.skills.refreshed", "Skills refreshed."),
    (
        "ui.skills.refresh_failed",
        "The Skill catalog could not be refreshed.",
    ),
    ("ui.skills.load_failed", "The Skill could not be loaded."),
    ("ui.skills.version", "Version"),
    ("ui.skills.scope", "Scope"),
    ("ui.skills.digest", "Digest"),
    ("ui.skills.body", "Instructions"),
    ("ui.mcp.title", "MCP"),
    ("ui.mcp.eyebrow", "External capabilities"),
    (
        "ui.mcp.subtitle",
        "Configured MCP servers and the capabilities they advertise.",
    ),
    (
        "ui.mcp.config_hint",
        "Servers are read from mcp.json in Soma's app-data folder at launch.",
    ),
    (
        "ui.mcp.config_error",
        "MCP configuration could not be loaded. Check mcp.json and restart.",
    ),
    ("ui.mcp.refresh", "Refresh"),
    ("ui.mcp.empty", "No MCP servers configured."),
    ("ui.mcp.connect", "Connect"),
    ("ui.mcp.disconnect", "Disconnect"),
    ("ui.mcp.retry", "Retry"),
    ("ui.mcp.enable", "Enable"),
    ("ui.mcp.disable", "Disable"),
    ("ui.mcp.remove", "Remove"),
    ("ui.mcp.confirm_remove", "Confirm remove"),
    ("ui.mcp.cancel", "Cancel"),
    ("ui.mcp.error", "Could not complete the MCP request."),
    ("ui.mcp.server", "Server"),
    ("ui.mcp.version", "Version"),
    ("ui.mcp.transport", "Transport"),
    ("ui.mcp.capabilities", "Capabilities"),
    ("ui.mcp.no_capabilities", "No capabilities advertised."),
    ("ui.mcp.read", "Read"),
    ("ui.mcp.get_prompt", "Get prompt"),
    ("ui.mcp.load_skill", "Load skill"),
    ("ui.mcp.read_file", "Read file"),
    ("ui.mcp.arguments", "Arguments (JSON)"),
    (
        "ui.mcp.arguments_invalid",
        "Prompt arguments must be a JSON object.",
    ),
    ("ui.mcp.no_content", "No content returned."),
    ("ui.mcp.binary_item", "Binary content ({bytes} bytes)"),
    ("ui.mcp.unsupported_item", "Unsupported content."),
    ("ui.mcp.truncated", "Content was truncated."),
    ("ui.mcp.instructions", "Instructions"),
    ("ui.mcp.files", "Files"),
    ("ui.mcp.messages", "Messages"),
    ("ui.mcp.state.configured", "Configured"),
    ("ui.mcp.state.connecting", "Connecting…"),
    ("ui.mcp.state.ready", "Ready"),
    ("ui.mcp.state.needs_auth", "Needs authorization"),
    ("ui.mcp.state.failed", "Failed"),
    ("ui.mcp.state.disabled", "Disabled"),
    ("ui.mcp.kind.tool", "Tool"),
    ("ui.mcp.kind.resource", "Resource"),
    ("ui.mcp.kind.prompt", "Prompt"),
    ("ui.mcp.kind.skill", "Skill"),
    (
        "ui.memory_saved_hint",
        "Memory saved. It is scoped to this agent.",
    ),
    ("ui.retry_hint", "Retry the last failed turn."),
    (
        "error.setup_required",
        "Connect a model before sending messages.",
    ),
    ("ui.setup.aside_eyebrow", "First run"),
    ("ui.setup.aside_title", "One quiet place for the work."),
    (
        "ui.setup.aside_body",
        "Your conversation history stays on this device. Connect a model and Soma can begin.",
    ),
    ("ui.setup.eyebrow", "Step 1 of 1"),
    ("ui.setup.title", "Connect a model"),
    (
        "ui.setup.lede",
        "Soma stores your workspace on this device. Give it a model and it can start turning conversation into work.",
    ),
    ("ui.setup.provider", "Provider"),
    ("ui.setup.provider_value", "DeepSeek · Chat Completions"),
    ("ui.setup.endpoint", "Endpoint"),
    ("ui.setup.model", "Model"),
    ("ui.setup.api_key", "API key"),
    ("ui.setup.key_placeholder", "sk-…"),
    (
        "ui.setup.note",
        "Your key is stored locally in a restricted file. It never appears in chat, results, or audit.",
    ),
    ("ui.setup.connect", "Connect & continue"),
    ("ui.setup.connecting", "Connecting…"),
    ("ui.setup.echo", "Use local echo provider"),
    ("ui.setup.echo_hint", "development only"),
    (
        "ui.setup.error_key",
        "Add an API key to connect. You can also continue with the local echo provider for development.",
    ),
    (
        "ui.setup.error_connect",
        "The model could not be configured. Check the endpoint and API key.",
    ),
    (
        "ui.setup.foot",
        "Soma · local-first · your device holds the keys",
    ),
    ("ui.boot.failed", "Soma could not start. Restart the app."),
    ("ui.chat.room", "Chat"),
    ("ui.chat.empty_title", "What's on your mind?"),
    (
        "ui.chat.empty_body",
        "Type a request below. Soma stores your conversation history on this device.",
    ),
    ("ui.chat.placeholder", "Message Soma…"),
    ("ui.markdown.code", "Code"),
    ("ui.markdown.copy", "Copy"),
    ("ui.markdown.copied", "Copied"),
    ("ui.markdown.copy_failed", "Copy failed"),
    ("ui.markdown.image", "Image"),
    ("ui.markdown.image_alt", "Image: {alt}"),
    ("ui.conversation.worked", "Worked"),
    ("ui.conversation.worked_for", "Worked for {duration}"),
    ("ui.conversation.working", "Working…"),
    ("ui.conversation.status.thinking", "Thinking…"),
    ("ui.conversation.status.tool", "Running a tool…"),
    ("ui.conversation.status.answering", "Writing reply…"),
    ("ui.conversation.show_process", "Show work details"),
    ("ui.conversation.hide_process", "Hide work details"),
    ("ui.conversation.thinking", "Thinking"),
    ("ui.conversation.thought", "Thought"),
    ("ui.conversation.tool_preparing", "Preparing"),
    ("ui.conversation.tool_running", "Running"),
    ("ui.conversation.tool_ok", "Done"),
    ("ui.conversation.tool_stopped", "Stopped"),
    ("ui.conversation.tool_details", "Tool details"),
    ("ui.conversation.tool.write_file", "Write file"),
    ("ui.conversation.tool.run_script", "Run script"),
    ("ui.conversation.tool.list_scripts", "List scripts"),
    ("ui.conversation.tool.ask_question", "Ask a question"),
    ("ui.conversation.tool.memory_search", "Search memory"),
    ("ui.conversation.tool.memory_propose", "Propose memory"),
    ("ui.conversation.tool.memory_write", "Save memory"),
    ("ui.conversation.tool.memory_get", "Open memory"),
    ("ui.conversation.tool.trip_list", "List trips"),
    ("ui.conversation.tool.trip_get", "Open trip"),
    ("ui.conversation.tool.trip_update", "Update trip"),
    ("ui.conversation.tool.session_search", "Search sessions"),
    ("ui.conversation.tool.session_get", "Open session entry"),
    ("ui.conversation.tool.load_skill", "Load skill"),
    ("ui.conversation.tool.workspace_read", "Read file"),
    ("ui.conversation.tool.workspace_list", "List files"),
    ("ui.conversation.tool.workspace_glob", "Find files"),
    ("ui.conversation.tool.workspace_grep", "Search files"),
    ("ui.conversation.card_tool", "Tool"),
    ("ui.conversation.card_summary", "Summary"),
    ("ui.conversation.card_path", "Path"),
    ("ui.conversation.card_bytes", "Size"),
    ("ui.conversation.card_bytes_value", "{bytes} bytes"),
    ("ui.conversation.card_script", "Script"),
    ("ui.conversation.card_interpreter", "Interpreter"),
    ("ui.conversation.card_exit_code", "Exit code"),
    ("ui.conversation.card_exit_unknown", "Unknown"),
    ("ui.conversation.card_stdout", "Output"),
    ("ui.conversation.card_stderr", "Errors"),
    ("ui.conversation.card_matches", "Matches"),
    ("ui.conversation.card_match_count", "{count} matches"),
    ("ui.conversation.card_no_matches", "No matches."),
    ("ui.conversation.card_skill", "Skill"),
    ("ui.conversation.card_scope", "Scope"),
    ("ui.conversation.card_version", "Version"),
    ("ui.conversation.card_description", "Description"),
    ("ui.conversation.card_digest", "Digest"),
    ("ui.conversation.card_instructions", "Instructions"),
    ("ui.conversation.card_duration", "Duration"),
    ("ui.conversation.card_truncated", "Truncated"),
    ("ui.conversation.open_results", "View in Artifacts"),
    ("ui.conversation.copy_reply", "Copy reply"),
    ("ui.hooks.summary", "Hooks · {count}"),
    ("ui.hooks.attention", "{count} failed or denied"),
    ("ui.hooks.source.builtin", "built-in"),
    ("ui.hooks.source.user", "user"),
    ("ui.hooks.source.plugin", "plugin"),
    ("ui.hooks.outcome.ok", "ok"),
    ("ui.hooks.outcome.denied", "denied"),
    ("ui.hooks.outcome.failed", "failed"),
    ("ui.hooks.outcome.skipped", "skipped"),
    ("a11y.hook_runs", "Hook runs for this turn"),
    ("a11y.reasoning_details", "Reasoning details"),
    ("ui.permissions.label", "Permissions"),
    ("ui.permissions.read_only", "Read Only"),
    ("ui.permissions.workspace_write", "Workspace Write"),
    ("ui.permissions.full_access", "Full Access"),
    ("action.stop", "Stop"),
    ("ui.turn.stopped", "Stopped. Nothing was sent."),
    ("ui.turn.stopping", "Stopping…"),
    (
        "ui.turn.stats",
        "Rounds: {rounds} · Tool calls: {tools} · Time: {seconds}s",
    ),
    (
        "ui.error.retry_hint",
        "Your message is saved. Retry when you are ready.",
    ),
    ("ui.provider.configured", "{model} · ready"),
    ("ui.provider.development", "Local echo · dev"),
    ("ui.provider.unconfigured", "No model connected"),
    ("ui.results.eyebrow", "Collected work"),
    ("ui.results.title", "Artifacts"),
    (
        "ui.results.subtitle",
        "Files, script outputs, and other artifacts worth keeping from this conversation.",
    ),
    ("ui.results.section", "Artifacts"),
    (
        "ui.results.empty",
        "Nothing yet. Files, script outputs, and other retained outputs will collect here as Soma works.",
    ),
    ("ui.results.kind_file", "File"),
    ("ui.results.kind_script", "Script output"),
    ("ui.results.outcome_result", "Result"),
    ("ui.results.outcome_error", "Error"),
    ("ui.results.open_file", "Open file"),
    ("a11y.message_input", "Message input"),
    ("a11y.message_list", "Conversation"),
    ("a11y.markdown_copy", "Copy code block"),
    ("a11y.markdown_copy_link", "Copy link"),
    ("a11y.markdown_table", "Table"),
    ("a11y.markdown_task_done", "Completed task"),
    ("a11y.markdown_task_todo", "Incomplete task"),
    ("a11y.working", "Soma is working"),
    ("a11y.results", "Artifacts"),
    ("a11y.results_count", "{count} artifacts available"),
    ("a11y.provider", "Model provider"),
    ("a11y.permission_mode", "Permission mode"),
    ("a11y.close", "Close"),
    ("a11y.setup", "First-run model setup"),
    ("a11y.stop", "Stop the current turn"),
    ("a11y.send", "Send message"),
    ("a11y.timeline", "Activity timeline"),
    ("a11y.memory", "Memory management"),
    ("a11y.memory_list", "Retained memory list"),
    ("a11y.skills", "Skills management"),
    ("a11y.skill_list", "Available skills"),
    ("a11y.mcp", "MCP management"),
    ("a11y.mcp_list", "MCP servers"),
    ("ui.rail.workbench", "Workbench"),
    ("ui.rail.control_center", "Control Center"),
    ("ui.rail.workers", "Workers"),
    ("ui.rail.collapse", "Hide tools"),
    ("ui.rail.expand", "Show tools"),
    ("ui.workbench.guide", "Guide"),
    ("ui.workbench.guide_title", "Shelf for this conversation"),
    (
        "ui.workbench.guide_body",
        "Artifacts collects files and outputs; Activity traces every execution step beside the chat.",
    ),
    ("ui.workbench.open_results", "Open artifacts"),
    ("ui.workbench.close", "Close workbench"),
    ("ui.control.title", "Control Center"),
    ("ui.control.eyebrow", "Agent settings"),
    ("ui.control.back", "Back to chat"),
    ("ui.control.sections", "Control Center sections"),
    ("ui.control.nav.memory", "Memory"),
    ("ui.control.nav.trips", "Trips"),
    ("ui.trips.eyebrow", "Travel planning"),
    ("ui.trips.title", "Trips"),
    ("ui.trips.subtitle", "Open a trip dossier, update itinerary, bookings, and tasks."),
    ("ui.trips.new", "New trip"),
    ("ui.trips.select", "Trip"),
    ("ui.trips.none", "No trips yet. Create a trip to start planning."),
    ("ui.trips.create_title", "Create trip"),
    ("ui.trips.save", "Save"),
    ("ui.trips.saved", "Trip saved."),
    ("ui.trips.title_label", "Title"),
    ("ui.trips.destination", "Destination"),
    ("ui.trips.timezone", "Time zone"),
    ("ui.trips.starts_at", "Starts"),
    ("ui.trips.ends_at", "Ends"),
    ("ui.trips.status", "Status"),
    ("ui.trips.status.planning", "Planning"),
    ("ui.trips.status.active", "Active"),
    ("ui.trips.status.completed", "Completed"),
    ("ui.trips.status.archived", "Archived"),
    ("ui.trips.details", "Trip details"),
    ("ui.trips.travelers", "Travelers"),
    ("ui.trips.travelers_empty", "No travelers yet."),
    ("ui.trips.traveler_name", "Traveler name"),
    ("ui.trips.traveler_relationship", "Relationship"),
    ("ui.trips.add_traveler", "Add traveler"),
    ("ui.trips.itinerary", "Itinerary"),
    ("ui.trips.itinerary_empty", "No itinerary items yet."),
    ("ui.trips.item_title", "Item title"),
    ("ui.trips.location", "Location"),
    ("ui.trips.notes", "Notes"),
    ("ui.trips.position", "Order"),
    ("ui.trips.add_item", "Add item"),
    ("ui.trips.edit", "Edit"),
    ("ui.trips.item_status.planned", "Planned"),
    ("ui.trips.item_status.confirmed", "Confirmed"),
    ("ui.trips.item_status.cancelled", "Cancelled"),
    ("ui.trips.bookings", "Bookings"),
    ("ui.trips.bookings_empty", "No bookings yet."),
    ("ui.trips.booking_kind", "Type"),
    ("ui.trips.booking_title", "Booking title"),
    ("ui.trips.provider", "Provider"),
    ("ui.trips.confirmation_ref", "Confirmation reference"),
    ("ui.trips.currency", "Currency"),
    ("ui.trips.add_booking", "Add booking"),
    ("ui.trips.booking_kind.flight", "Flight"),
    ("ui.trips.booking_kind.lodging", "Lodging"),
    ("ui.trips.booking_kind.train", "Train"),
    ("ui.trips.booking_kind.car", "Car"),
    ("ui.trips.booking_kind.activity", "Activity"),
    ("ui.trips.booking_kind.other", "Other"),
    ("ui.trips.booking_status.planned", "Planned"),
    ("ui.trips.booking_status.confirmed", "Confirmed"),
    ("ui.trips.booking_status.cancelled", "Cancelled"),
    ("ui.trips.tasks", "Tasks"),
    ("ui.trips.tasks_empty", "No tasks yet."),
    ("ui.trips.task_title", "Task"),
    ("ui.trips.due_at", "Due"),
    ("ui.trips.add_task", "Add task"),
    ("ui.trips.complete", "Complete"),
    ("ui.trips.reopen", "Reopen"),
    ("ui.trips.task_status.open", "Open"),
    ("ui.trips.task_status.done", "Done"),
    ("ui.trips.task_status.cancelled", "Cancelled"),
    ("ui.trips.events", "Recent activity"),
    ("ui.trips.events_empty", "No trip activity yet."),
    ("ui.trips.unscheduled", "Unscheduled"),
    ("a11y.trip_select", "Trip selector"),
    ("a11y.trip_dossier", "Trip dossier"),
    ("error.trip_not_found", "This trip is no longer available."),
    ("error.trip_record_not_found", "This trip item is no longer available."),
    ("error.trip_archived", "This trip is archived and read-only."),
    ("ui.control.nav.skills", "Skills"),
    ("ui.control.nav.connections", "Connections"),
    ("ui.control.nav.model", "Model"),
    ("ui.control.nav.permissions", "Permissions & data"),
    ("ui.control.nav.diagnostics", "Diagnostics"),
    ("ui.control.connections.title", "Connections"),
    ("ui.control.connections.eyebrow", "External tools & data"),
    (
        "ui.control.connections.subtitle",
        "Connect external tools and data sources. Server details stay under Advanced.",
    ),
    ("ui.control.connections.advanced", "Advanced details"),
    ("ui.control.model.title", "Model"),
    ("ui.control.model.eyebrow", "Conversation engine"),
    (
        "ui.control.model.subtitle",
        "Connect or switch the model used by this agent.",
    ),
    ("ui.control.model.current", "Current model"),
    ("ui.control.model.key_hint", "Enter an API key to update the connection."),
    ("ui.control.model.updated", "Model updated."),
    ("ui.control.model.save", "Update model"),
    ("ui.control.permissions.title", "Permissions & data"),
    ("ui.control.permissions.eyebrow", "Local-first controls"),
    (
        "ui.control.permissions.subtitle",
        "Choose what Soma may change on this device. Conversation history stays local.",
    ),
    ("ui.control.diagnostics.title", "Diagnostics"),
    ("ui.control.diagnostics.eyebrow", "Local runtime"),
    (
        "ui.control.diagnostics.subtitle",
        "Local data location and connection status.",
    ),
    ("ui.control.diagnostics.version", "Everything stays on this device."),
    ("ui.control.diagnostics.ok", "Local storage and services are ready."),
    ("a11y.rail", "Workspace tools"),
    ("a11y.control_center", "Control Center"),
    ("a11y.workbench", "Workbench"),
    ("a11y.workbench_tabs", "Workbench tabs"),
    ("a11y.activity_timeline", "Activity timeline"),
    ("a11y.rail_expand", "Show tools"),
    ("a11y.rail_collapse", "Hide tools"),
    ("ui.workbench.files", "Files"),
    ("ui.workbench.activity", "Activity"),
    ("ui.workbench.preview", "Preview"),
    ("ui.workbench.files_refresh", "Reload"),
    ("ui.workbench.files_empty", "This folder is empty."),
    ("ui.workbench.preview_empty", "Choose a file to preview it here."),
    (
        "ui.workbench.preview_binary",
        "Binary file ({bytes} bytes). Preview is not available.",
    ),
    ("ui.workbench.preview_meta", "{bytes} bytes"),
    ("ui.workbench.preview_path", "Path"),
    ("ui.workbench.activity_empty", "No activity yet."),
    ("ui.workbench.activity_tool", "{name} · {outcome}"),
    ("ui.activity.eyebrow", "Execution trace"),
    ("ui.activity.title", "Activity"),
    (
        "ui.activity.subtitle",
        "Complete chronological tool trace grouped by turn, including failures and process steps. Background and worker activity joins this timeline later.",
    ),
    ("ui.activity.turn", "Turn {index}"),
    ("ui.activity.call_count_one", "{count} tool call"),
    ("ui.activity.call_count_other", "{count} tool calls"),
    ("ui.activity.call", "Call {call}"),
    ("ui.activity.detail", "Trace details"),
    ("ui.activity.no_detail", "No output recorded."),
    ("ui.activity.locate", "Show in conversation"),
    (
        "ui.activity.empty",
        "No tool activity yet. Execution steps will appear here in chronological order.",
    ),
    ("ui.activity.duration_ms", "{milliseconds} ms"),
    ("ui.activity.duration_seconds", "{seconds}s"),
    ("ui.workbench.split", "Split"),
    ("ui.workbench.split_unavailable", "Split is unavailable with two panes open"),
    ("ui.workbench.move_pane", "Move to other pane"),
    ("ui.workbench.close_tab", "Close tab"),
    ("a11y.workbench_split", "Split workbench pane"),
    ("a11y.workbench_panes", "Workbench panes"),
    ("ui.workspace.label", "Workspace"),
    ("ui.workspace.choose_title", "Choose a workspace folder"),
    ("ui.workspace.change", "Change folder"),
    ("ui.workspace.changed", "Workspace folder updated."),
    ("ui.workbench.expand", "Open Workbench"),
    ("ui.workbench.maximize_conversation", "Maximize conversation"),
    ("ui.workbench.restore_workbench", "Restore Workbench"),
    ("ui.workbench.open_native", "Open"),
    ("ui.workbench.open_with", "Open With…"),
    ("ui.open_with.eyebrow", "Open with"),
    ("ui.open_with.title", "Choose an application"),
    ("ui.open_with.empty", "No applications found."),
    ("ui.open_with.loading", "Loading applications…"),
    ("ui.open_with.close", "Close"),
    ("ui.workbench.collapse", "Collapse Workbench"),
    ("ui.workbench.fullscreen", "Fullscreen"),
    ("ui.workbench.exit_fullscreen", "Exit fullscreen"),
    ("ui.workbench.add_tab", "Open guide"),
    ("ui.workbench.split_narrow", "Not enough width to split, widen the Workbench"),
    ("ui.workbench.split_requires_tabs", "Open at least two tabs in this pane to split"),
    ("ui.workbench.drop_center", "Move here"),
    ("ui.workbench.drop_left", "Add left split"),
    ("ui.workbench.drop_right", "Add right split"),
    ("ui.workbench.dock_float", "Send back to the Workbench"),
    ("ui.context.eyebrow", "Conversation context"),
    ("ui.context.title", "Context"),
    (
        "ui.context.subtitle",
        "Latest compacted summary used as background for newer turns.",
    ),
    ("ui.context.summary", "Compaction summary"),
    ("ui.context.model", "Model"),
    ("ui.context.prompt_version", "Prompt version"),
    ("ui.context.prompt_version_value", "v{version}"),
    ("ui.context.shadowed_range", "Shadowed messages"),
    ("ui.context.shadowed_range_value", "Messages {from}–{to}"),
    ("ui.context.input_tokens", "Input tokens"),
    ("ui.context.output_tokens", "Output tokens"),
    ("ui.context.not_reported", "Not reported"),
    ("ui.context.created_at", "Created"),
    ("ui.context.checkpoint_id", "Checkpoint"),
    (
        "ui.context.summary_truncated",
        "The summary was shortened for display.",
    ),
    (
        "ui.context.empty",
        "No compacted context yet. Summary checkpoints appear after earlier messages are compacted.",
    ),
    ("ui.context.guide_title", "Context"),
    ("ui.context.guide_body", "Review the latest compaction summary"),
    ("ui.context.boundary", "Compacted history · {count}"),
    ("ui.context.boundary_show", "Show compacted history"),
    ("ui.context.boundary_hide", "Hide compacted history"),
    ("ui.context.boundary_open", "View summary"),
    ("ui.terminal.title", "Terminal"),
    ("ui.terminal.tab_title", "Terminal {index}"),
    ("ui.terminal.guide_title", "Terminal"),
    ("ui.terminal.guide_body", "Run commands in the workspace folder"),
    ("ui.terminal.guide_read_only", "Unavailable in Read Only mode"),
    ("ui.terminal.placeholder", "Type a command and press Enter"),
    ("ui.terminal.input_label", "Terminal input"),
    ("ui.terminal.interrupt", "Interrupt"),
    ("ui.terminal.status_running", "Running"),
    ("ui.terminal.status_exited", "Exited"),
    ("ui.terminal.status_closed", "Closed"),
    ("ui.terminal.exit_code", "Exit code {code}"),
    ("ui.terminal.signal", "Signal {signal}"),
    ("ui.terminal.truncated", "Older output was truncated."),
    ("ui.terminal.closed_note", "This terminal session has ended."),
    ("a11y.terminal_output", "Terminal output"),
    ("ui.workbench.guide_files_title", "Workspace files"),
    ("ui.workbench.guide_files_body", "Browse files in this folder"),
    ("ui.workbench.guide_results_title", "Artifacts"),
    ("ui.workbench.guide_results_body", "Open files, script outputs, and retained artifacts"),
    ("ui.workbench.guide_activity_title", "Activity"),
    ("ui.workbench.guide_activity_body", "Inspect every tool step and jump back to the conversation"),
    ("ui.workbench.files_root", "Workspace folder"),
    ("ui.workbench.files_loading", "Reading…"),
    ("a11y.workbench_expand", "Open Workbench"),
    ("a11y.workbench_maximize_conversation", "Maximize conversation"),
    ("a11y.workbench_restore", "Restore Workbench"),
    ("a11y.workbench_collapse", "Collapse Workbench"),
    ("a11y.workbench_fullscreen", "Toggle Workbench fullscreen"),
    ("a11y.workbench_add_tab", "Open guide tab"),
    ("a11y.workbench_close_tab", "Close {name}"),
    ("a11y.workbench_resize", "Resize Workbench"),
    ("a11y.workbench_drop", "Workbench drop area"),
    ("error.workspace_invalid_path", "That workspace path is not allowed."),
    ("error.workspace_overlap", "Workspace folders for different projects must not overlap."),
    ("error.workspace_not_found", "The file or folder was not found."),
    ("error.workspace_too_large", "The file is too large to preview."),
    ("error.workspace_unavailable", "The workspace is unavailable."),
    (
        "error.workspace_changed",
        "The project or workspace changed before the request started.",
    ),
    ("error.workspace_open_unavailable", "No application can open this file."),
    ("error.question_not_found", "That question is no longer available."),
    ("error.question_not_pending", "That question has already been resolved."),
    ("error.question_expired", "That question has expired."),
    ("ui.project.inbox", "Inbox"),
    ("ui.project.switch", "Switch project"),
    ("ui.project.switcher_title", "Projects"),
    ("ui.project.search_placeholder", "Search projects"),
    ("ui.project.new", "New project"),
    ("ui.project.new_name", "New Project"),
    ("ui.project.pinned", "Pinned"),
    ("ui.project.recent", "Recent"),
    ("ui.project.pin", "Pin project"),
    ("ui.project.unpin", "Unpin project"),
    ("ui.project.duplicate_name", "{name} copy"),
    ("ui.project.manage", "Manage projects"),
    ("ui.project.name", "Name"),
    ("ui.project.aliases", "Aliases"),
    ("ui.project.summary", "Summary"),
    ("ui.project.save", "Save"),
    ("ui.project.saved", "Saved."),
    ("ui.project.archive", "Archive"),
    ("ui.project.restore", "Restore"),
    ("ui.project.duplicate", "Duplicate"),
    ("ui.project.duplicated", "Project duplicated."),
    ("ui.project.delete", "Delete"),
    ("ui.project.deleted", "Project deleted."),
    ("ui.project.created", "Project created."),
    ("ui.project.archived", "Archived"),
    ("ui.project.default", "Default"),
    ("ui.project.confirm_delete", "Delete this project? Its conversations move to Inbox and workspace files stay on disk."),
    ("ui.project.merge", "Merge into…"),
    ("ui.project.merge_into", "Merge {name} into:"),
    ("ui.project.confirm_merge", "Merge sessions into {target} and archive {source}? Files stay in each workspace."),
    ("ui.project.merged", "Projects merged."),
    ("ui.project.empty", "No projects yet."),
    ("ui.project.aliases_placeholder", "Aliases, comma separated"),
    ("ui.project.name_placeholder", "Project name"),
    ("ui.project.summary_placeholder", "Summary (optional)"),
    ("ui.control.nav.projects", "Projects"),
    ("ui.control.projects.eyebrow", "Workspaces"),
    ("ui.control.projects.title", "Projects"),
    ("ui.control.projects.subtitle", "Manage project names, aliases, archive, duplicate, merge, or delete."),
    ("a11y.project_chip", "Switch project: {name}"),
    ("a11y.project_switcher", "Project switcher"),
    ("a11y.project_search", "Search projects"),
    ("a11y.project_list", "Projects and Inbox"),
    ("a11y.project_pin", "Pin or unpin project"),
    ("error.project_not_found", "That project is no longer available."),
    ("error.project_archived", "That project is archived."),
    ("error.project_invalid", "That project change is not allowed."),
    ("error.project_unavailable", "Project storage is unavailable."),
    ("ui.question.title", "Question from Soma"),
    ("ui.question.free_text_placeholder", "Type your answer…"),
    ("ui.question.submit", "Answer"),
    ("ui.question.skip", "Skip"),
    ("ui.question.later", "Later"),
    ("ui.question.required", "Choose an option or enter an answer."),
    ("ui.question.answer_value", "Your answer: {answer}"),
    ("ui.question.status.answered", "Answered"),
    ("ui.question.status.declined", "Skipped"),
    ("ui.question.status.expired", "Expired"),
    ("ui.question.status.cancelled", "Cancelled"),
    ("ui.question.status.pending", "Waiting for you"),
    ("ui.question.continuing", "Continuing…"),
    ("ui.question.unavailable", "Questions are unavailable right now."),
    ("ui.question.batch.title", "Questions from Soma"),
    ("ui.question.batch.progress", "{count} of {total} handled"),
    ("ui.question.batch.progress_saved", "Progress saved · {count} of {total} handled"),
    ("ui.question.batch.saving", "Saving progress…"),
    ("ui.question.batch.submitted", "Submitted"),
    ("ui.question.batch.expired", "Expired"),
    ("ui.question.batch.cancelled", "Cancelled"),
    ("ui.question.batch.optional", "Optional"),
    ("ui.question.batch.optional_hint", "Blank optional questions will be skipped."),
    ("ui.question.batch.recommended", "Recommended"),
    ("ui.question.batch.item_required", "Answer or explicitly skip this question to continue."),
    ("ui.question.batch.undo_skip", "Undo skip"),
    ("ui.question.batch.save", "Save progress"),
    ("ui.question.batch.continue", "Continue"),
    ("error.question_conflict", "Answers changed in another window. Review the saved progress and try again."),
    ("error.question_missing_required", "Answer or explicitly skip each required question to continue."),
    ("a11y.question_card", "Question: {prompt}"),
    ("a11y.question_answer_input", "Answer question"),
    ("tool.question_asked", "Asked a question."),
    ("ui.control.filter", "Filter settings"),
    ("ui.error.open_settings", "Open settings"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_locale_from_preference_then_platform_then_english() {
        let explicit = Locale::parse("fr-CA").unwrap();
        let platform = Locale::parse("de-DE").unwrap();
        assert_eq!(resolve_locale(Some(&explicit), Some(&platform)), explicit);
        assert_eq!(resolve_locale(None, Some(&platform)), platform);
        assert_eq!(resolve_locale(None, None).as_str(), FALLBACK_LOCALE);
        assert!(Locale::parse("").is_err());
        assert!(Locale::parse("e").is_err());
        assert!(Locale::parse("EN-us").is_err());
        assert!(Locale::parse("en-").is_err());
        assert!(Locale::parse("en-a-b-c-d-e").is_err());
        assert!(Locale::parse("en-XA").is_ok());
    }

    #[test]
    fn renders_named_arguments_and_rejects_missing_ones() {
        let template = MessageTemplate::parse("Tool call: {tool} ({count})").unwrap();
        assert_eq!(
            template
                .render(&[("tool", "memory_search"), ("count", "1")])
                .unwrap(),
            "Tool call: memory_search (1)"
        );
        assert_eq!(
            template.render(&[("tool", "memory_search")]),
            Err(CatalogError::MissingArgument)
        );
        assert_eq!(
            MessageTemplate::parse("broken {tool"),
            Err(CatalogError::MalformedTemplate)
        );
        assert_eq!(
            MessageTemplate::parse("broken tool}"),
            Err(CatalogError::MalformedTemplate)
        );
        assert_eq!(
            MessageTemplate::parse("bad {Tool}"),
            Err(CatalogError::MalformedTemplate)
        );
    }

    #[test]
    fn falls_back_to_english_then_to_the_key() {
        let mut catalog = Catalog::english();
        catalog.messages.remove("memory.saved");
        let translator = Translator::new(catalog);
        assert_eq!(
            translator.translate("memory.saved", &[]),
            "Memory item saved."
        );
        assert_eq!(
            translator.translate("does.not.exist", &[]),
            "does.not.exist"
        );
        assert_eq!(
            translator.translate_strict("does.not.exist", &[]),
            Err(CatalogError::UnknownKey)
        );
    }

    #[test]
    fn results_shelf_is_labelled_artifacts() {
        let translator = Translator::new(Catalog::english());
        for key in [
            "ui.results.title",
            "a11y.results",
            "ui.workbench.guide_results_title",
        ] {
            assert_eq!(translator.translate(key, &[]), "Artifacts", "{key}");
        }
        assert_eq!(
            translator.translate("ui.conversation.open_results", &[]),
            "View in Artifacts"
        );
        assert_eq!(
            translator.translate("ui.workbench.open_results", &[]),
            "Open artifacts"
        );
        assert_eq!(
            translator.translate("a11y.results_count", &[("count", "3")]),
            "3 artifacts available"
        );
    }

    #[test]
    fn pseudo_locale_covers_every_key_and_preserves_placeholders() {
        let english = Catalog::english();
        let pseudo = Catalog::pseudo_localized();
        assert_eq!(
            english.keys().collect::<Vec<_>>(),
            pseudo.keys().collect::<Vec<_>>()
        );
        for key in english.keys() {
            let english_template = english.template(key).unwrap();
            let pseudo_template = pseudo.template(key).unwrap();
            assert_eq!(
                english_template.placeholders(),
                pseudo_template.placeholders(),
                "{key}"
            );
            if english_template.placeholders().is_empty() {
                let english_message = english_template.render(&[]).unwrap();
                let pseudo_message = pseudo_template.render(&[]).unwrap();
                assert_ne!(english_message, pseudo_message, "{key}");
                assert!(pseudo_message.starts_with('⟦'), "{key}");
            } else {
                assert!(pseudo_template.render(&[]).is_err(), "{key}");
            }
        }
        assert_eq!(pseudo.locale().as_str(), "en-XA");
        assert_ne!(
            pseudo.template("app.title").unwrap().placeholders(),
            BTreeSet::from(["x"])
        );
    }

    #[test]
    fn unsupported_locale_keeps_english_messages_with_requested_tag() {
        let platform = Locale::parse("de-DE").unwrap();
        let translator = Translator::for_preference(None, Some(&platform));
        assert_eq!(translator.active_locale().as_str(), "de-DE");
        assert_eq!(translator.translate("app.title", &[]), "Soma");
    }

    #[test]
    fn every_catalog_key_renders_or_reports_its_missing_arguments() {
        let translator = Translator::default();
        let catalog = Catalog::english();
        for key in catalog.keys() {
            let placeholders = catalog.template(key).unwrap().placeholders();
            let arguments = placeholders
                .iter()
                .map(|name| (*name, "example"))
                .collect::<Vec<_>>();
            let rendered = translator.translate(key, &arguments);
            assert!(!rendered.is_empty(), "{key}");
            assert!(!rendered.starts_with("error."), "{key}");
        }
    }
}
