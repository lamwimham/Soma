use super::*;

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

pub(crate) fn question_view(question: UserQuestion) -> QuestionView {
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

pub(crate) fn project_view(project: Project, default_project_id: Option<ProjectId>) -> ProjectView {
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

pub(crate) fn terminal_snapshot_view(snapshot: TerminalSnapshot) -> TerminalSnapshotView {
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

pub(crate) fn skill_scope_label(scope: SkillScope) -> &'static str {
    match scope {
        SkillScope::User => "user",
        SkillScope::Project => "project",
    }
}

pub(crate) fn skill_views(state: &AppState) -> Vec<SkillView> {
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

pub(crate) fn mcp_state_label(state: McpConnectionState) -> &'static str {
    match state {
        McpConnectionState::Configured => "configured",
        McpConnectionState::Connecting => "connecting",
        McpConnectionState::Ready => "ready",
        McpConnectionState::NeedsAuth => "needs_auth",
        McpConnectionState::Failed => "failed",
        McpConnectionState::Disabled => "disabled",
    }
}

pub(crate) fn mcp_catalog_view(catalog: &McpServerCatalog) -> McpCatalogView {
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

pub(crate) fn mcp_views(host: &DesktopHost) -> Vec<McpServerView> {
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

pub(crate) fn mcp_resource_view(content: McpResourceContent) -> McpResourceView {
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

pub(crate) fn mcp_prompt_view(prompt: McpPromptResult) -> McpPromptView {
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

pub(crate) fn mcp_remote_skill_view(skill: &McpRemoteSkill) -> McpRemoteSkillView {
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

pub(crate) fn mcp_loaded_skill_view(skill: McpLoadedRemoteSkill) -> McpLoadedSkillView {
    McpLoadedSkillView {
        skill: mcp_remote_skill_view(&skill.skill),
        instructions: skill.instructions,
        truncated: skill.truncated,
    }
}

pub(crate) fn mcp_skill_file_view(file: McpRemoteSkillFileContent) -> McpSkillFileView {
    McpSkillFileView {
        server_id: file.server_id.to_string(),
        skill: file.skill,
        path: file.path,
        digest: file.digest,
        text: file.text,
        truncated: file.truncated,
    }
}

pub(crate) fn memory_view(item: MemoryItem) -> MemoryView {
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

pub(crate) async fn history_views(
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

pub(crate) fn bounded_text(text: &str, max_bytes: usize) -> (String, bool) {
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

pub(crate) fn bounded_summary(summary: &str) -> (String, bool) {
    bounded_text(summary, MAX_CONTEXT_SUMMARY_BYTES)
}

pub(crate) fn context_checkpoint_view(checkpoint: CompactionCheckpoint) -> ContextCheckpointView {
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

pub(crate) fn message_view(message: &ConversationMessage, translator: &Translator) -> MessageView {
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

pub(crate) fn tool_state(name: &str, outcome: &ToolOutcome) -> &'static str {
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

pub(crate) fn script_failed(name: &str, value: &serde_json::Value) -> bool {
    name == "run_script"
        && value
            .get("exit_code")
            .and_then(serde_json::Value::as_i64)
            .is_none_or(|code| code != 0)
}

pub(crate) fn tool_view(record: &ToolCallRecord, translator: &Translator) -> ToolView {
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
pub(crate) fn tool_artifact_fields(record: &ToolCallRecord) -> (Option<String>, Option<i32>) {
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
pub(crate) fn tool_summary(translator: &Translator, name: &str, outcome: &ToolOutcome) -> String {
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

pub(crate) fn execution_status(state: ExecutionState) -> String {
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

#[derive(Debug, Serialize, PartialEq)]
pub struct DispatchView {
    pub call_id: String,
    pub tool_name: String,
    pub started_at: String,
    pub outcome: Option<serde_json::Value>,
}

pub(crate) fn dispatch_view(record: DispatchRecord) -> DispatchView {
    DispatchView {
        call_id: record.attempt.call_id,
        tool_name: record.attempt.tool_name,
        started_at: record.attempt.started_at.to_rfc3339(),
        outcome: record
            .outcome
            .and_then(|outcome| serde_json::to_value(outcome).ok()),
    }
}
