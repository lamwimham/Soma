use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionBatchInput {
    batch_id: QuestionBatchId,
    revision: u32,
    answers: BatchAnswers,
}

pub(crate) fn parse_question_id(
    state: &AppState,
    question_id: &str,
) -> Result<QuestionId, UiError> {
    Uuid::parse_str(question_id.trim())
        .map(QuestionId::from)
        .map_err(|_| invalid_input(state))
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
    let host = state.host();
    let input = state
        .sessions
        .retry_input(host.as_ref(), &target.scope)
        .await
        .map_err(|error| retry_error(&state, error))?;
    run_input(state, window, input, target).await
}

#[tauri::command]
pub async fn cancel_turn(
    state: State<'_, AppState>,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<bool, UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    Ok(state.sessions.cancel(target.scope.conversation_id))
}

/// 把模型读取路径与工具生命周期的临时事件转发给当前窗口；它们只用于展示。
#[derive(Clone)]
pub(crate) struct StreamCorrelation {
    pub(crate) request_id: String,
    pub(crate) session_id: String,
    pub(crate) project_id: Option<String>,
}

impl StreamCorrelation {
    pub(crate) fn new(
        request_id: Uuid,
        scope: &ConversationScope,
        project_id: Option<ProjectId>,
    ) -> Self {
        Self {
            request_id: request_id.to_string(),
            session_id: Uuid::from(scope.conversation_id).to_string(),
            project_id: project_id.map(|id| Uuid::from(id).to_string()),
        }
    }
}

/// 把模型读取路径与工具生命周期的临时事件转发给当前窗口；它们只用于展示。
#[derive(Clone, Serialize)]
pub(crate) struct ModelStreamEvent {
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
    pub(crate) fn base(correlation: &StreamCorrelation, kind: &'static str, text: &str) -> Self {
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

    pub(crate) fn reset(correlation: &StreamCorrelation) -> Self {
        Self::base(correlation, "reset", "")
    }

    pub(crate) fn text(correlation: &StreamCorrelation, kind: &'static str, text: &str) -> Self {
        Self::base(correlation, kind, text)
    }

    pub(crate) fn tool_started(correlation: &StreamCorrelation, call_id: &str, name: &str) -> Self {
        let mut event = Self::base(correlation, "tool_started", "");
        event.call_id = Some(call_id.to_owned());
        event.name = Some(name.to_owned());
        event.state = Some("running");
        event
    }

    pub(crate) fn tool_finished(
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

pub(crate) struct TauriModelStream {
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

/// 解析显式目标 Session/Project；具体校验由会话应用服务完成。
pub(crate) async fn resolve_target(
    state: &AppState,
    session_id: Option<&str>,
    project_id: Option<&str>,
) -> Result<SessionTarget, UiError> {
    resolve_turn_target(state, session_id, project_id, None).await
}

/// 回合启动命令额外接受显式 Inbox 标记；`inbox=true` 时归属必须仍为 Inbox。
pub(crate) async fn resolve_turn_target(
    state: &AppState,
    session_id: Option<&str>,
    project_id: Option<&str>,
    inbox: Option<bool>,
) -> Result<SessionTarget, UiError> {
    let host = state.host();
    state
        .sessions
        .resolve_target(
            host.as_ref(),
            &state.conversation,
            session_id,
            project_id,
            inbox,
        )
        .await
        .map_err(|error| target_error(state, error))
}

pub(crate) async fn run_input(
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
    let request_id = SessionService::request_id_for(&input);
    let host = state.host();
    let correlation = StreamCorrelation::new(request_id, &target.scope, target.project_id);
    let stream = TauriModelStream {
        window,
        translator: state.translator.clone(),
        correlation: correlation.clone(),
    };
    let outcome = state
        .sessions
        .run_turn(host.as_ref(), &target, request_id, input, Some(&stream))
        .await;
    // 接纳前的归属漂移不是一轮失败：直接以稳定错误码拒绝，不改写上一轮或历史。
    if let Err(SessionError::Executor(error)) = &outcome {
        if matches!(
            error,
            HostError::Workspace(agent_host::WorkspaceError::Changed)
        ) {
            return Err(ui_error(&state, error));
        }
        if let HostError::Loop(AgentLoopError::Store(ConversationStoreError::Question(error))) =
            error
        {
            return Err(ui_error(&state, &HostError::Question(*error)));
        }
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
                SessionError::Executor(HostError::Loop(AgentLoopError::HookDenied {
                    hook_runs,
                    ..
                })) => hook_runs.clone(),
                _ => Vec::new(),
            };
            let view_error = session_error(&state, error);
            TurnView {
                request_id,
                session_id,
                project_id,
                status: "failed".to_owned(),
                reply: None,
                error: Some(view_error),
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
