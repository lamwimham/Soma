//! 无头 Agent 循环：有界的模型/工具轮次，提交后才继续下一步。
//!
//! 循环只通过端口访问模型、存储、记忆、技能和授权；供应商协议、SQLite 与策略实现都在
//! 适配器边界。上下文按确定性字节预算裁剪，工具结果先提交再进入下一轮模型请求。

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use agent_core::conversation::{
    Admission, CompactionDraft, ConversationScope, ConversationStore, ConversationStoreError,
    DispatchJournal, Execution, ExecutionState, ExecutionStop, MessageBody, ToolAttempt,
    ToolCallRecord, ToolOutcome, TurnInput, TurnUpdate, MAX_HISTORY_PAGE,
};
use agent_core::hook::{
    HookCancel, HookContext, HookDenial, HookPoint, HookRunLog, HookRunRecord, HOOK_DENIED,
    HOOK_FAILED, HOOK_INVALID_OUTPUT, HOOK_TIMEOUT, HOOK_UNAVAILABLE,
};
use agent_core::identity::DeviceId;
use agent_core::memory::{
    MemoryEmbedder, MemoryMaintenanceRequest, MemoryMaintenanceStore, MemoryStore,
    MAX_MEMORY_QUERY_LIMIT,
};
use agent_core::model::{
    ModelContext, ModelProvider, ModelProviderError, ModelResponse, ModelStreamObserver,
    ModelToolCall,
};
use agent_core::security::{DataScope, PermissionModeHandle};
use agent_core::skill::SkillMetadata;
use agent_core::trip::TripStore;
use chrono::{DateTime, Utc};
use thiserror::Error;
use tokio::sync::Notify;
use uuid::Uuid;

use crate::authorization::{
    AgentAuthorizer, AuthorizationError, ModelRequestAuthorization, ToolCallAuthorization,
};
use crate::compaction::{self, PROMPT_VERSION};
use crate::context::{ContextConfig, ContextError, ContextManager, ContextPlan};
use crate::hooks::{
    CompactionEvent, CompactionOutcome, Hooks, ModelCallEvent, ModelPurpose, PromptSubmit,
    StopEvent, ToolResultEvent, ToolUseEvent,
};
use crate::memory::{MemoryExtractor, MemoryService};
use crate::memory_hook::MemoryContextHook;
use crate::model::{generate_reply, generate_reply_streaming};
use crate::skill::{resolve_skill, SkillResolveError, SkillSource};
use crate::tokens::estimate_text_tokens;
use crate::tools::{self, Invocation, ToolContext, ToolEffect, ToolRegistry};

/// 循环的所有命名上限。默认值是有界且偏保守的本地运行预算。
#[derive(Debug, Clone)]
pub struct AgentLoopConfig {
    pub max_model_rounds: u32,
    pub max_tool_calls: u32,
    /// 同一工具+参数失败后允许的重试次数；成功后不再允许同一调用。
    pub max_duplicate_tool_retries: u32,
    pub max_request_bytes: usize,
    pub max_response_bytes: usize,
    pub max_tool_output_bytes: usize,
    pub max_history_messages: u32,
    pub max_skill_bytes: usize,
    pub max_memory_results: usize,
    pub model_call_timeout: Duration,
    pub tool_call_timeout: Duration,
    /// 写入 checkpoint 元数据的模型名；仅作追溯标识。
    pub model_name: String,
    /// 模型上下文窗口；未知（None）时关闭主动压缩。
    pub context_window_tokens: Option<usize>,
    pub reserved_output_tokens: usize,
    pub safety_margin_tokens: usize,
    pub compaction_trigger_percent: u8,
    pub compaction_keep_tail_percent: u8,
    pub max_summary_bytes: usize,
    pub max_compactions_per_turn: u32,
    /// 当前桌面权限模式；每轮组装模型上下文时读取实时值并写入系统提示。
    pub permission_mode: PermissionModeHandle,
    /// 是否在模型中注入当前时间与已确认的稳定画像记忆；桌面宿主开启，默认关闭以保持测试确定性。
    pub memory_profile_enabled: bool,
    /// 是否按当前用户消息执行记忆检索 hook；与画像注入独立配置。
    pub memory_recall_enabled: bool,
    /// 是否在模型中注入按时间确定性选择的 `<active-trip>` 背景段；桌面宿主开启。
    pub trip_context_enabled: bool,
    /// 可选的本地混合检索 embedding 端口；默认 None 表示仅 FTS/字面检索。
    pub memory_embedder: Option<Arc<dyn MemoryEmbedder>>,
    /// 是否在 compaction checkpoint 提交后自动抽取候选记忆并执行有界 consolidation；桌面开启。
    pub memory_extraction_enabled: bool,
    pub max_extracted_memory_candidates: usize,
    /// 可选的外部抽取器；未配置或失败时回退到确定性离线抽取。
    pub memory_extractor: Option<Arc<dyn MemoryExtractor>>,
}

impl Default for AgentLoopConfig {
    fn default() -> Self {
        Self {
            max_model_rounds: 4,
            max_tool_calls: 8,
            max_duplicate_tool_retries: 3,
            max_request_bytes: 64 * 1024,
            max_response_bytes: 32 * 1024,
            max_tool_output_bytes: 16 * 1024,
            max_history_messages: 32,
            max_skill_bytes: 64 * 1024,
            max_memory_results: 5,
            model_call_timeout: Duration::from_secs(30),
            tool_call_timeout: Duration::from_secs(10),
            model_name: "unknown".to_owned(),
            context_window_tokens: None,
            reserved_output_tokens: 4 * 1024,
            safety_margin_tokens: 2 * 1024,
            compaction_trigger_percent: 80,
            compaction_keep_tail_percent: 15,
            max_summary_bytes: 16 * 1024,
            max_compactions_per_turn: 2,
            permission_mode: PermissionModeHandle::default(),
            memory_profile_enabled: false,
            memory_recall_enabled: false,
            trip_context_enabled: false,
            memory_embedder: None,
            memory_extraction_enabled: false,
            max_extracted_memory_candidates: 5,
            memory_extractor: None,
        }
    }
}

impl AgentLoopConfig {
    pub fn validate(&self) -> Result<(), AgentLoopError> {
        let valid = self.max_model_rounds >= 1
            && self.max_tool_calls >= 1
            && self.max_request_bytes >= 1
            && self.max_response_bytes >= 1
            && self.max_tool_output_bytes >= 1
            && (1..=MAX_HISTORY_PAGE).contains(&self.max_history_messages)
            && self.max_skill_bytes >= 1
            && (1..=MAX_MEMORY_QUERY_LIMIT).contains(&self.max_memory_results)
            && !self.model_call_timeout.is_zero()
            && !self.tool_call_timeout.is_zero()
            && !self.model_name.trim().is_empty()
            && self.reserved_output_tokens >= 1
            && self.safety_margin_tokens >= 1
            && (1..=100).contains(&self.compaction_trigger_percent)
            && (1..=100).contains(&self.compaction_keep_tail_percent)
            && self.compaction_keep_tail_percent < self.compaction_trigger_percent
            && self.max_summary_bytes >= 1
            && self.max_compactions_per_turn >= 1
            && (1..=10).contains(&self.max_extracted_memory_candidates)
            && self.context_window_tokens.is_none_or(|window| {
                window
                    > self
                        .reserved_output_tokens
                        .saturating_add(self.safety_margin_tokens)
            });
        if valid {
            Ok(())
        } else {
            Err(AgentLoopError::InvalidConfig)
        }
    }
}

/// 一次回合的输入。`now` 由宿主提供，循环本身不读取系统时钟。
pub struct TurnRequest<'a> {
    pub scope: &'a ConversationScope,
    pub device_id: DeviceId,
    pub request_id: Uuid,
    pub input: TurnInput,
    pub instructions: &'a str,
    pub now: DateTime<Utc>,
}

#[derive(Debug)]
pub struct TurnOutcome {
    pub execution: Execution,
    pub reply: Option<String>,
    pub tool_calls: Vec<ToolCallRecord>,
    pub dropped_segments: u32,
    pub stats: TurnStats,
    /// 本轮各 hook 点的运行记录；零 hook 时为空。
    pub hook_runs: Vec<HookRunRecord>,
}

/// 本轮执行的轨迹统计。取消与失败也按已开始/已记录的动作计数。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TurnStats {
    /// 实际启动的模型调用轮次数（含被取消的调用）。
    pub model_rounds: u32,
    /// 本轮记录的工具调用数（含取消和未执行的调用）。
    pub tool_calls: u32,
    /// 本轮成功提交的压缩次数。
    pub compactions: u32,
    /// 被 checkpoint 遮蔽的消息数。
    pub compacted_messages: u32,
    /// 已接受摘要的估算 token 数。
    pub summary_tokens: u32,
    /// 从执行开始到终态的墙钟耗时。
    pub duration_ms: u64,
}

#[derive(Debug, Error)]
pub enum AgentLoopError {
    #[error(transparent)]
    Store(#[from] ConversationStoreError),
    #[error(transparent)]
    Provider(#[from] ModelProviderError),
    #[error("model request was not authorized")]
    ModelDenied(#[source] AuthorizationError),
    #[error("an execution is already in progress")]
    ExecutionInProgress,
    #[error("model returned an empty reply")]
    EmptyReply,
    #[error("model round limit was reached")]
    RoundLimit,
    #[error("model response exceeded the configured byte budget")]
    ResponseLimit,
    #[error("context cannot fit the configured byte budget")]
    ContextBudget,
    #[error("agent loop configuration is invalid")]
    InvalidConfig,
    #[error("the previous execution has unresolved dispatches")]
    UnreconciledDispatch,
    /// 拦截器在 fail-closed 点拒绝本轮；`code` 保持稳定 hook 错误码。
    #[error("a {point} hook denied the turn")]
    HookDenied {
        point: HookPoint,
        code: &'static str,
        message: String,
        /// 到拒绝发生为止已记录的 hook 运行；UI 在失败回合仍可展示摘要。
        hook_runs: Vec<HookRunRecord>,
    },
}

impl From<ContextError> for AgentLoopError {
    fn from(error: ContextError) -> Self {
        match error {
            ContextError::Store(error) => Self::Store(error),
            ContextError::ContextBudget => Self::ContextBudget,
        }
    }
}

/// 协作式取消。宿主可跨任务共享该句柄；`cancel` 幂等且唤醒等待者。
#[derive(Clone, Default)]
pub struct Cancellation {
    cancelled: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl Cancellation {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.notify.notify_one();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub async fn cancelled(&self) {
        while !self.is_cancelled() {
            // 先创建等待器再复查标志，避免与 `cancel` 的通知竞争。
            let notified = self.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

#[async_trait::async_trait]
impl HookCancel for Cancellation {
    fn is_cancelled(&self) -> bool {
        Cancellation::is_cancelled(self)
    }

    async fn cancelled(&self) {
        Cancellation::cancelled(self).await;
    }
}

pub struct AgentLoop<'a> {
    provider: &'a dyn ModelProvider,
    store: &'a dyn ConversationStore,
    memory: &'a dyn MemoryStore,
    skills: &'a dyn SkillSource,
    authorizer: &'a dyn AgentAuthorizer,
    config: AgentLoopConfig,
    tools: ToolRegistry,
    journal: Option<&'a dyn DispatchJournal>,
    model_stream: Option<&'a dyn ModelStreamObserver>,
    hooks: Hooks<'a>,
    trips: Option<&'a dyn TripStore>,
    memory_maintenance: Option<&'a dyn MemoryMaintenanceStore>,
}

impl<'a> AgentLoop<'a> {
    pub fn new(
        provider: &'a dyn ModelProvider,
        store: &'a dyn ConversationStore,
        memory: &'a dyn MemoryStore,
        skills: &'a dyn SkillSource,
        authorizer: &'a dyn AgentAuthorizer,
        config: AgentLoopConfig,
    ) -> Self {
        let tools = ToolRegistry::builtin(&config);
        Self::with_tools(provider, store, memory, skills, authorizer, config, tools)
    }

    /// 注入已注册执行器的目录；宿主用它加入 Wasm/MCP 等外部工具。
    pub fn with_tools(
        provider: &'a dyn ModelProvider,
        store: &'a dyn ConversationStore,
        memory: &'a dyn MemoryStore,
        skills: &'a dyn SkillSource,
        authorizer: &'a dyn AgentAuthorizer,
        config: AgentLoopConfig,
        tools: ToolRegistry,
    ) -> Self {
        Self::with_dispatch(
            provider, store, memory, skills, authorizer, config, tools, None,
        )
    }

    /// 注入派发日志：有副作用的外部调用在派发前后写入 pending/confirmed。
    #[allow(clippy::too_many_arguments)]
    pub fn with_dispatch(
        provider: &'a dyn ModelProvider,
        store: &'a dyn ConversationStore,
        memory: &'a dyn MemoryStore,
        skills: &'a dyn SkillSource,
        authorizer: &'a dyn AgentAuthorizer,
        config: AgentLoopConfig,
        tools: ToolRegistry,
        journal: Option<&'a dyn DispatchJournal>,
    ) -> Self {
        let hooks = Self::builtin_hooks(Hooks::default(), memory, &config);
        Self {
            provider,
            store,
            memory,
            skills,
            authorizer,
            config,
            tools,
            journal,
            model_stream: None,
            hooks,
            trips: None,
            memory_maintenance: None,
        }
    }

    /// 按配置注册内置 hook；未开启任何内置能力时返回原集合（恒等）。
    fn builtin_hooks(
        hooks: Hooks<'a>,
        memory: &'a dyn MemoryStore,
        config: &AgentLoopConfig,
    ) -> Hooks<'a> {
        if config.memory_recall_enabled {
            hooks.with_context(Arc::new(MemoryContextHook::with_embedder(
                memory,
                config.memory_embedder.clone(),
                config.max_memory_results,
            )))
        } else {
            hooks
        }
    }

    /// 注入文本增量观察者；宿主用它把模型读取路径中的增量转发给界面。
    pub fn with_model_stream(mut self, observer: &'a dyn ModelStreamObserver) -> Self {
        self.model_stream = Some(observer);
        self
    }

    /// 挂载 hook 链；未调用时为空集合，保持零 hook 恒等行为。
    /// 已开启的内置 hook 会合并进调用方的链，不会被覆盖。
    pub fn with_hooks(mut self, hooks: Hooks<'a>) -> Self {
        self.hooks = Self::builtin_hooks(hooks, self.memory, &self.config);
        self
    }

    /// 注入行程存储端口：用于 `<active-trip>` 上下文和 trip 作用域记忆校验。
    pub fn with_trips(mut self, trips: &'a dyn TripStore) -> Self {
        self.trips = Some(trips);
        self
    }

    /// Enqueue long-term memory work after a committed checkpoint. Headless callers without a
    /// queue retain the synchronous fallback for deterministic tests and embedded use.
    pub fn with_memory_maintenance(mut self, queue: &'a dyn MemoryMaintenanceStore) -> Self {
        self.memory_maintenance = Some(queue);
        self
    }

    pub async fn run_turn(
        &self,
        turn: TurnRequest<'_>,
        cancellation: &Cancellation,
    ) -> Result<TurnOutcome, AgentLoopError> {
        self.config.validate()?;
        let started = Instant::now();
        let scope = turn.scope;
        if let (Some(journal), TurnInput::Retry(previous)) = (self.journal, &turn.input) {
            if journal
                .dispatches(scope, *previous)
                .await?
                .iter()
                .any(|record| record.outcome.is_none())
            {
                return Err(AgentLoopError::UnreconciledDispatch);
            }
        }
        let prompt = match &turn.input {
            TurnInput::UserMessage(text) => Some(text.clone()),
            _ => None,
        };
        let mut execution = match self
            .store
            .admit(scope, turn.request_id, turn.input, turn.now)
            .await?
        {
            Admission::Started(execution) => execution,
            Admission::Existing(execution) => {
                // 重放同一个请求 ID 不重复调用供应商；运行中的执行明确拒绝。
                if execution.state == ExecutionState::Running {
                    return Err(AgentLoopError::ExecutionInProgress);
                }
                return self.replay_outcome(scope, execution).await;
            }
        };

        let facts = TurnFacts {
            scope,
            device_id: turn.device_id,
            now: turn.now,
            instructions: turn.instructions,
        };
        let mut state = LoopState::default();

        let prompt_cx = HookContext {
            scope,
            execution_id: execution.execution_id,
            now: turn.now,
            cancel: cancellation,
        };
        if let Err(denial) = self
            .hooks
            .run_prompt_submit(
                &prompt_cx,
                PromptSubmit {
                    execution_id: execution.execution_id,
                    input_message_id: execution.input_message_id,
                    prompt,
                },
                &mut state.hook_log,
            )
            .await
        {
            self.commit_stop(&facts, &execution, ExecutionStop::Failed)
                .await?;
            return Err(AgentLoopError::HookDenied {
                point: HookPoint::UserPromptSubmit,
                code: denial.code,
                message: denial.message,
                hook_runs: state.hook_log.into_records(),
            });
        }

        let mut round = 0u32;

        loop {
            // 1. 取消优先于任何新的模型或工具动作。
            if cancellation.is_cancelled() {
                return self
                    .stop_outcome(
                        &facts,
                        execution,
                        ExecutionStop::Cancelled,
                        round,
                        started,
                        cancellation,
                        state,
                    )
                    .await;
            }
            // 2. 模型轮次预算在请求之前检查，保证循环有界。
            if round >= self.config.max_model_rounds {
                self.commit_stop(&facts, &execution, ExecutionStop::Failed)
                    .await?;
                return Err(AgentLoopError::RoundLimit);
            }
            round = round.saturating_add(1);

            let context = ModelContext {
                agent_did: scope.agent_did.clone(),
                device_id: facts.device_id,
                task_id: execution.task_id,
                max_response_bytes: self.config.max_response_bytes,
            };

            let response = 'attempts: loop {
                if cancellation.is_cancelled() {
                    return self
                        .stop_outcome(
                            &facts,
                            execution,
                            ExecutionStop::Cancelled,
                            round,
                            started,
                            cancellation,
                            state,
                        )
                        .await;
                }

                // 3. 组装受预算约束的请求；失败时停止运行中的执行，避免留下 Running 状态。
                // 若仅因上下文装不下，先尝试压缩；压缩成功后在同一个 round 内重建请求。
                let plan = match self
                    .plan_request(
                        &facts,
                        &execution,
                        state.tools_disabled,
                        cancellation,
                        &mut state.hook_log,
                    )
                    .await
                {
                    Ok(plan) => plan,
                    Err(AgentLoopError::ContextBudget)
                        if state.compactions < self.config.max_compactions_per_turn =>
                    {
                        match self
                            .compact_context(
                                &facts,
                                &execution,
                                cancellation,
                                round,
                                None,
                                &mut state.hook_log,
                            )
                            .await
                        {
                            CompactionStep::Compacted(applied) => {
                                apply_compaction(&mut state, applied);
                                continue 'attempts;
                            }
                            CompactionStep::Cancelled => {
                                return self
                                    .stop_outcome(
                                        &facts,
                                        execution,
                                        ExecutionStop::Cancelled,
                                        round,
                                        started,
                                        cancellation,
                                        state,
                                    )
                                    .await;
                            }
                            CompactionStep::TimedOut => {
                                return self
                                    .stop_outcome(
                                        &facts,
                                        execution,
                                        ExecutionStop::TimedOut,
                                        round,
                                        started,
                                        cancellation,
                                        state,
                                    )
                                    .await;
                            }
                            CompactionStep::Denied(denial) => {
                                self.commit_stop(&facts, &execution, ExecutionStop::Failed)
                                    .await?;
                                return Err(AgentLoopError::HookDenied {
                                    point: HookPoint::PreModelCall,
                                    code: denial.code,
                                    message: denial.message,
                                    hook_runs: state.hook_log.into_records(),
                                });
                            }
                            CompactionStep::Skipped | CompactionStep::Failed => {
                                self.commit_stop(&facts, &execution, ExecutionStop::Failed)
                                    .await?;
                                return Err(AgentLoopError::ContextBudget);
                            }
                        }
                    }
                    Err(error) => {
                        self.commit_stop(&facts, &execution, ExecutionStop::Failed)
                            .await?;
                        return Err(error);
                    }
                };
                state.dropped_segments =
                    state.dropped_segments.saturating_add(plan.dropped_segments);

                // 3b. 主动压缩：达到 token 阈值或确定性裁剪已发生且模型窗口已知。
                let config = self.context_config();
                let over_trigger = self.config.context_window_tokens.is_some()
                    && (config
                        .trigger_tokens()
                        .is_some_and(|limit| plan.estimated_tokens > limit)
                        || plan.dropped_segments > 0);
                if over_trigger && state.compactions < self.config.max_compactions_per_turn {
                    match self
                        .compact_context(
                            &facts,
                            &execution,
                            cancellation,
                            round,
                            None,
                            &mut state.hook_log,
                        )
                        .await
                    {
                        CompactionStep::Compacted(applied) => {
                            apply_compaction(&mut state, applied);
                            continue 'attempts;
                        }
                        CompactionStep::Cancelled => {
                            return self
                                .stop_outcome(
                                    &facts,
                                    execution,
                                    ExecutionStop::Cancelled,
                                    round,
                                    started,
                                    cancellation,
                                    state,
                                )
                                .await;
                        }
                        CompactionStep::TimedOut => {
                            return self
                                .stop_outcome(
                                    &facts,
                                    execution,
                                    ExecutionStop::TimedOut,
                                    round,
                                    started,
                                    cancellation,
                                    state,
                                )
                                .await;
                        }
                        CompactionStep::Denied(denial) => {
                            self.commit_stop(&facts, &execution, ExecutionStop::Failed)
                                .await?;
                            return Err(AgentLoopError::HookDenied {
                                point: HookPoint::PreModelCall,
                                code: denial.code,
                                message: denial.message,
                                hook_runs: state.hook_log.into_records(),
                            });
                        }
                        CompactionStep::Skipped | CompactionStep::Failed => {
                            // 主动压缩不可用时退回确定性裁剪结果，不中断本轮。
                            tracing::warn!(
                                "context compaction skipped or failed; using deterministic fallback"
                            );
                        }
                    }
                }

                // 4. 出站模型请求必须由授权端口放行。
                if let Err(error) = self
                    .authorizer
                    .authorize_model_request(ModelRequestAuthorization {
                        agent_did: &scope.agent_did,
                        device_id: facts.device_id,
                        task_id: execution.task_id,
                        conversation_id: scope.conversation_id,
                        execution_id: execution.execution_id,
                        data_scope: DataScope::AgentPrivate,
                        request: &plan.request,
                    })
                    .await
                {
                    self.commit_stop(&facts, &execution, ExecutionStop::Failed)
                        .await?;
                    return Err(AgentLoopError::ModelDenied(error));
                }

                // 5. PreModelCall 在授权之后、供应商调用之前必须放行；拒绝不触达供应商。
                let model_cx = HookContext {
                    scope,
                    execution_id: execution.execution_id,
                    now: facts.now,
                    cancel: cancellation,
                };
                if let Err(denial) = self
                    .hooks
                    .run_pre_model(
                        &model_cx,
                        ModelCallEvent {
                            purpose: ModelPurpose::Turn,
                            round,
                            usage: None,
                            stop_reason: None,
                        },
                        &mut state.hook_log,
                    )
                    .await
                {
                    self.commit_stop(&facts, &execution, ExecutionStop::Failed)
                        .await?;
                    return Err(AgentLoopError::HookDenied {
                        point: HookPoint::PreModelCall,
                        code: denial.code,
                        message: denial.message,
                        hook_runs: state.hook_log.into_records(),
                    });
                }

                // 6. 模型调用：取消与超时都在等待时生效。
                let model_stream = self.model_stream;
                let call = tokio::select! {
                    biased;
                    _ = cancellation.cancelled() => None,
                    result = tokio::time::timeout(
                        self.config.model_call_timeout,
                        async {
                            match model_stream {
                                Some(observer) => {
                                    observer.on_round_started();
                                    generate_reply_streaming(
                                        self.provider,
                                        &context,
                                        &plan.request,
                                        observer,
                                    )
                                    .await
                                }
                                None => generate_reply(self.provider, &context, &plan.request).await,
                            }
                        },
                    ) => Some(result),
                };
                match call {
                    None => {
                        return self
                            .stop_outcome(
                                &facts,
                                execution,
                                ExecutionStop::Cancelled,
                                round,
                                started,
                                cancellation,
                                state,
                            )
                            .await;
                    }
                    Some(Err(_elapsed)) => {
                        return self
                            .stop_outcome(
                                &facts,
                                execution,
                                ExecutionStop::TimedOut,
                                round,
                                started,
                                cancellation,
                                state,
                            )
                            .await;
                    }
                    Some(Ok(Err(error))) => {
                        if cancellation.is_cancelled() {
                            return self
                                .stop_outcome(
                                    &facts,
                                    execution,
                                    ExecutionStop::Cancelled,
                                    round,
                                    started,
                                    cancellation,
                                    state,
                                )
                                .await;
                        }
                        if matches!(error, ModelProviderError::ResponseTooLarge) {
                            self.commit_stop(&facts, &execution, ExecutionStop::Failed)
                                .await?;
                            return Err(AgentLoopError::ResponseLimit);
                        }
                        if matches!(error, ModelProviderError::ContextOverflow)
                            && !state.overflow_recovery_attempted
                            && state.compactions < self.config.max_compactions_per_turn
                        {
                            state.overflow_recovery_attempted = true;
                            // 供应商已拒绝请求：尽量只保留当前执行区间，确保压缩后能重试。
                            let keep_tail = Some(0);
                            match self
                                .compact_context(
                                    &facts,
                                    &execution,
                                    cancellation,
                                    round,
                                    keep_tail,
                                    &mut state.hook_log,
                                )
                                .await
                            {
                                CompactionStep::Compacted(applied) => {
                                    apply_compaction(&mut state, applied);
                                    continue 'attempts;
                                }
                                CompactionStep::Cancelled => {
                                    return self
                                        .stop_outcome(
                                            &facts,
                                            execution,
                                            ExecutionStop::Cancelled,
                                            round,
                                            started,
                                            cancellation,
                                            state,
                                        )
                                        .await;
                                }
                                CompactionStep::TimedOut => {
                                    return self
                                        .stop_outcome(
                                            &facts,
                                            execution,
                                            ExecutionStop::TimedOut,
                                            round,
                                            started,
                                            cancellation,
                                            state,
                                        )
                                        .await;
                                }
                                CompactionStep::Denied(denial) => {
                                    self.commit_stop(&facts, &execution, ExecutionStop::Failed)
                                        .await?;
                                    return Err(AgentLoopError::HookDenied {
                                        point: HookPoint::PreModelCall,
                                        code: denial.code,
                                        message: denial.message,
                                        hook_runs: state.hook_log.into_records(),
                                    });
                                }
                                CompactionStep::Skipped | CompactionStep::Failed => {
                                    self.commit_stop(&facts, &execution, ExecutionStop::Failed)
                                        .await?;
                                    return Err(AgentLoopError::Provider(error));
                                }
                            }
                        }
                        self.commit_stop(&facts, &execution, ExecutionStop::Failed)
                            .await?;
                        return Err(AgentLoopError::Provider(error));
                    }
                    Some(Ok(Ok(response))) => {
                        let post_event = ModelCallEvent {
                            purpose: ModelPurpose::Turn,
                            round,
                            usage: response.usage,
                            stop_reason: Some(response.stop_reason),
                        };
                        self.hooks
                            .run_post_model(&model_cx, &post_event, &mut state.hook_log)
                            .await;
                        break 'attempts response;
                    }
                }
            };
            // 模型响应可能与取消竞态；取消已发出时以取消为准，不进入后续解析或工具派发。
            if cancellation.is_cancelled() {
                return self
                    .stop_outcome(
                        &facts,
                        execution,
                        ExecutionStop::Cancelled,
                        round,
                        started,
                        cancellation,
                        state,
                    )
                    .await;
            }

            // 6. 响应字节预算在解析调用前检查。
            let response_bytes = serde_json::to_vec(&response)
                .map_err(|_| AgentLoopError::ResponseLimit)?
                .len();
            if response_bytes > self.config.max_response_bytes {
                self.commit_stop(&facts, &execution, ExecutionStop::Failed)
                    .await?;
                return Err(AgentLoopError::ResponseLimit);
            }

            // 7. 没有工具调用即为最终回复。
            if response.tool_calls.is_empty() {
                let reasoning = non_empty_reasoning(&response.reasoning);
                let reply = response.text;
                if reply.trim().is_empty() {
                    self.commit_stop(&facts, &execution, ExecutionStop::Failed)
                        .await?;
                    return Err(AgentLoopError::EmptyReply);
                }
                let committed = self
                    .store
                    .commit(
                        scope,
                        execution.execution_id,
                        execution.revision,
                        TurnUpdate::Complete {
                            reply: reply.clone(),
                            reasoning,
                        },
                        facts.now,
                    )
                    .await?;
                let stats = turn_stats(round, state.accumulated.len(), elapsed_ms(started), &state);
                return Ok(TurnOutcome {
                    execution: committed,
                    reply: Some(reply),
                    tool_calls: state.accumulated,
                    dropped_segments: state.dropped_segments,
                    stats,
                    hook_runs: state.hook_log.into_records(),
                });
            }

            // 8. 先算完整批结果，再一次性原子提交；任何调用都必须有配对结果。
            let batch = self
                .dispatch_batch(
                    &facts,
                    &execution,
                    &response,
                    cancellation,
                    &mut state,
                    turn.now,
                )
                .await?;
            if batch.duplicate {
                // 存储以执行内 call_id 唯一；重复 ID 的批次无法可靠持久化，安全失败。
                let stopped = self
                    .commit_stop(&facts, &execution, ExecutionStop::Failed)
                    .await?;
                let stats = turn_stats(round, state.accumulated.len(), elapsed_ms(started), &state);
                return Ok(TurnOutcome {
                    execution: stopped,
                    reply: None,
                    tool_calls: state.accumulated,
                    dropped_segments: state.dropped_segments,
                    stats,
                    hook_runs: state.hook_log.into_records(),
                });
            }
            let committed = self
                .store
                .commit(
                    scope,
                    execution.execution_id,
                    execution.revision,
                    TurnUpdate::ToolStep {
                        assistant_text: batch.assistant_text,
                        reasoning: batch.reasoning,
                        calls: batch.calls.clone(),
                        awaiting_input: batch.awaiting_input,
                    },
                    facts.now,
                )
                .await?;
            execution = committed;
            state.accumulated.extend(batch.calls);
            if batch.awaiting_input {
                let stats = turn_stats(round, state.accumulated.len(), elapsed_ms(started), &state);
                return Ok(TurnOutcome {
                    execution,
                    reply: None,
                    tool_calls: state.accumulated,
                    dropped_segments: state.dropped_segments,
                    stats,
                    hook_runs: state.hook_log.into_records(),
                });
            }
            if let Some(reason) = batch.stop {
                return self
                    .stop_outcome(
                        &facts,
                        execution,
                        reason,
                        round,
                        started,
                        cancellation,
                        state,
                    )
                    .await;
            }
            if batch.tools_disabled {
                state.tools_disabled = true;
            }
            if batch.tools_were_disabled {
                // 最后一轮已经要求 tools: []；模型仍返回调用说明响应不可执行，安全失败。
                return self
                    .stop_outcome(
                        &facts,
                        execution,
                        ExecutionStop::Failed,
                        round,
                        started,
                        cancellation,
                        state,
                    )
                    .await;
            }
        }
    }

    async fn replay_outcome(
        &self,
        scope: &ConversationScope,
        execution: Execution,
    ) -> Result<TurnOutcome, AgentLoopError> {
        let history = self
            .store
            .history(scope, None, self.config.max_history_messages)
            .await?;
        let mut tool_calls = Vec::new();
        let mut reply = None;
        let mut model_rounds = 0u32;
        for message in history
            .iter()
            .filter(|message| message.execution_id == execution.execution_id)
        {
            if let MessageBody::Assistant {
                text,
                tool_calls: calls,
                ..
            } = &message.body
            {
                model_rounds = model_rounds.saturating_add(1);
                tool_calls.extend(calls.iter().cloned());
                if calls.is_empty() {
                    if let Some(text) = text {
                        if !text.trim().is_empty() {
                            reply = Some(text.clone());
                        }
                    }
                }
            }
        }
        if matches!(execution.state, ExecutionState::Stopped(_)) {
            reply = None;
        }
        let stats = turn_stats(
            model_rounds,
            tool_calls.len(),
            recorded_duration_ms(&execution),
            &LoopState::default(),
        );
        Ok(TurnOutcome {
            execution,
            reply,
            tool_calls,
            dropped_segments: 0,
            stats,
            hook_runs: Vec::new(),
        })
    }

    async fn commit_stop(
        &self,
        facts: &TurnFacts<'_>,
        execution: &Execution,
        reason: ExecutionStop,
    ) -> Result<Execution, AgentLoopError> {
        Ok(self
            .store
            .commit(
                facts.scope,
                execution.execution_id,
                execution.revision,
                TurnUpdate::Stop(reason),
                facts.now,
            )
            .await?)
    }

    #[allow(clippy::too_many_arguments)]
    async fn stop_outcome(
        &self,
        facts: &TurnFacts<'_>,
        execution: Execution,
        reason: ExecutionStop,
        model_rounds: u32,
        started: Instant,
        cancellation: &Cancellation,
        mut state: LoopState,
    ) -> Result<TurnOutcome, AgentLoopError> {
        let stats = turn_stats(
            model_rounds,
            state.accumulated.len(),
            elapsed_ms(started),
            &state,
        );
        // Stop 观察器在终态提交前看到最终事实，不能修改即将提交的状态。
        let hook_cx = HookContext {
            scope: facts.scope,
            execution_id: execution.execution_id,
            now: facts.now,
            cancel: cancellation,
        };
        let event = StopEvent {
            reason,
            model_rounds: stats.model_rounds,
            tool_calls: stats.tool_calls,
            duration_ms: stats.duration_ms,
        };
        self.hooks
            .run_stop(&hook_cx, &event, &mut state.hook_log)
            .await;
        let committed = self
            .store
            .commit(
                facts.scope,
                execution.execution_id,
                execution.revision,
                TurnUpdate::Stop(reason),
                facts.now,
            )
            .await?;
        Ok(TurnOutcome {
            execution: committed,
            reply: None,
            tool_calls: state.accumulated,
            dropped_segments: state.dropped_segments,
            stats,
            hook_runs: state.hook_log.into_records(),
        })
    }

    fn context_config(&self) -> ContextConfig {
        ContextConfig {
            max_request_bytes: self.config.max_request_bytes,
            max_history_messages: self.config.max_history_messages,
            context_window_tokens: self.config.context_window_tokens,
            reserved_output_tokens: self.config.reserved_output_tokens,
            safety_margin_tokens: self.config.safety_margin_tokens,
            compaction_trigger_percent: self.config.compaction_trigger_percent,
            compaction_keep_tail_percent: self.config.compaction_keep_tail_percent,
            max_summary_bytes: self.config.max_summary_bytes,
            max_compactions_per_turn: self.config.max_compactions_per_turn,
        }
    }

    async fn plan_request(
        &self,
        facts: &TurnFacts<'_>,
        execution: &Execution,
        tools_disabled: bool,
        cancellation: &Cancellation,
        hook_log: &mut HookRunLog,
    ) -> Result<ContextPlan, AgentLoopError> {
        let mut context = ContextManager::new(
            self.store,
            self.skills,
            &self.tools,
            self.context_config(),
            facts.instructions,
            self.config.permission_mode.get(),
        );
        if self.config.memory_profile_enabled {
            context = context.with_memory_context(self.memory, &facts.scope.agent_did, facts.now);
        }
        if self.config.trip_context_enabled {
            if let Some(trips) = self.trips {
                context = context.with_trip_context(trips, facts.now);
            }
        }
        let plan = context
            .plan(facts.scope, execution.input_message_id, tools_disabled)
            .await
            .map_err(AgentLoopError::from)?;
        let hook_cx = HookContext {
            scope: facts.scope,
            execution_id: execution.execution_id,
            now: facts.now,
            cancel: cancellation,
        };
        Ok(self
            .hooks
            .run_context_assemble(&hook_cx, plan, self.config.max_request_bytes, hook_log)
            .await)
    }

    async fn compact_context(
        &self,
        facts: &TurnFacts<'_>,
        execution: &Execution,
        cancellation: &Cancellation,
        round: u32,
        keep_tail_override: Option<usize>,
        hook_log: &mut HookRunLog,
    ) -> CompactionStep {
        let hook_cx = HookContext {
            scope: facts.scope,
            execution_id: execution.execution_id,
            now: facts.now,
            cancel: cancellation,
        };
        self.hooks
            .run_pre_compact(
                &hook_cx,
                &CompactionEvent {
                    trigger_round: round,
                    outcome: CompactionOutcome::Started,
                },
                hook_log,
            )
            .await;
        let step = self
            .compact_context_inner(
                facts,
                execution,
                cancellation,
                round,
                keep_tail_override,
                hook_log,
            )
            .await;
        self.hooks
            .run_post_compact(
                &hook_cx,
                &CompactionEvent {
                    trigger_round: round,
                    outcome: compaction_outcome(&step),
                },
                hook_log,
            )
            .await;
        step
    }

    async fn compact_context_inner(
        &self,
        facts: &TurnFacts<'_>,
        execution: &Execution,
        cancellation: &Cancellation,
        round: u32,
        keep_tail_override: Option<usize>,
        hook_log: &mut HookRunLog,
    ) -> CompactionStep {
        let scope = facts.scope;
        let active = match self.store.active_history(scope, MAX_HISTORY_PAGE).await {
            Ok(active) => active,
            Err(_) => return CompactionStep::Failed,
        };
        let config = self.context_config();
        let prepared =
            match compaction::prepare(&active, &config, execution.execution_id, keep_tail_override)
            {
                Ok(Some(prepared)) => prepared,
                Ok(None) => return CompactionStep::Skipped,
                Err(_) => return CompactionStep::Failed,
            };
        let context = ModelContext {
            agent_did: scope.agent_did.clone(),
            device_id: facts.device_id,
            task_id: execution.task_id,
            max_response_bytes: self.config.max_response_bytes,
        };
        for attempt in 0..2u32 {
            if cancellation.is_cancelled() {
                return CompactionStep::Cancelled;
            }
            let request = if attempt == 0 {
                prepared.request.clone()
            } else {
                compaction::retry_request(&prepared)
            };
            if self
                .authorizer
                .authorize_model_request(ModelRequestAuthorization {
                    agent_did: &scope.agent_did,
                    device_id: facts.device_id,
                    task_id: execution.task_id,
                    conversation_id: scope.conversation_id,
                    execution_id: execution.execution_id,
                    data_scope: DataScope::AgentPrivate,
                    request: &request,
                })
                .await
                .is_err()
            {
                return CompactionStep::Failed;
            }
            let hook_cx = HookContext {
                scope,
                execution_id: execution.execution_id,
                now: facts.now,
                cancel: cancellation,
            };
            if let Err(denial) = self
                .hooks
                .run_pre_model(
                    &hook_cx,
                    ModelCallEvent {
                        purpose: ModelPurpose::Compaction,
                        round,
                        usage: None,
                        stop_reason: None,
                    },
                    hook_log,
                )
                .await
            {
                return CompactionStep::Denied(denial);
            }
            let call = tokio::select! {
                biased;
                _ = cancellation.cancelled() => None,
                result = tokio::time::timeout(
                    self.config.model_call_timeout,
                    self.provider.generate(&context, &request),
                ) => Some(result),
            };
            let response = match call {
                None => return CompactionStep::Cancelled,
                Some(Err(_elapsed)) => return CompactionStep::TimedOut,
                Some(Ok(Err(_error))) => return CompactionStep::Failed,
                Some(Ok(Ok(response))) => response,
            };
            let post_event = ModelCallEvent {
                purpose: ModelPurpose::Compaction,
                round,
                usage: response.usage,
                stop_reason: Some(response.stop_reason),
            };
            self.hooks
                .run_post_model(&hook_cx, &post_event, hook_log)
                .await;
            if cancellation.is_cancelled() {
                return CompactionStep::Cancelled;
            }
            match compaction::validate_summary(&response, &prepared, &config) {
                Ok(summary) => {
                    let summary_tokens = estimate_text_tokens(&summary);
                    let draft = CompactionDraft {
                        execution_id: Some(execution.execution_id),
                        shadowed_from_message_id: prepared.shadowed_from_message_id,
                        shadowed_to_message_id: prepared.shadowed_to_message_id,
                        summary,
                        model: self.config.model_name.clone(),
                        prompt_version: PROMPT_VERSION,
                        input_tokens: response.usage.map(|usage| usage.prompt_tokens),
                        output_tokens: response.usage.map(|usage| usage.completion_tokens),
                    };
                    let previous = active
                        .checkpoint
                        .as_ref()
                        .map(|checkpoint| checkpoint.checkpoint_id);
                    return match self
                        .store
                        .commit_compaction(scope, previous, draft, facts.now)
                        .await
                    {
                        Ok(checkpoint) => {
                            if self.config.memory_extraction_enabled {
                                if let Some(queue) = self.memory_maintenance {
                                    let _ = queue
                                        .enqueue_memory_maintenance(MemoryMaintenanceRequest {
                                            agent_did: facts.scope.agent_did.clone(),
                                            checkpoint_id: checkpoint.checkpoint_id,
                                            summary: checkpoint.summary.clone(),
                                            created_at: facts.now,
                                        })
                                        .await;
                                } else {
                                    let service = MemoryService::new(self.memory);
                                    let _ = service
                                        .extract_candidates_from_summary(
                                            &facts.scope.agent_did,
                                            checkpoint.checkpoint_id,
                                            &checkpoint.summary,
                                            facts.now,
                                            self.config.max_extracted_memory_candidates,
                                            self.config.memory_extractor.as_deref(),
                                        )
                                        .await;
                                    let _ = service
                                        .consolidate(&facts.scope.agent_did, facts.now, 100)
                                        .await;
                                }
                            }
                            CompactionStep::Compacted(CompactionApplied {
                                compacted_messages: prepared.shadowed_messages,
                                summary_tokens: u32::try_from(summary_tokens).unwrap_or(u32::MAX),
                            })
                        }
                        Err(_) => CompactionStep::Failed,
                    };
                }
                Err(_reason) if attempt == 0 => continue,
                Err(_reason) => return CompactionStep::Failed,
            }
        }
        CompactionStep::Failed
    }

    async fn record_tool_outcome(
        &self,
        facts: &TurnFacts<'_>,
        execution: &Execution,
        tool: &crate::tools::RegisteredTool,
        call: &ModelToolCall,
        skill: Option<&SkillMetadata>,
        outcome: ToolOutcome,
    ) -> ToolOutcome {
        let authorization = ToolCallAuthorization {
            agent_did: &facts.scope.agent_did,
            device_id: facts.device_id,
            task_id: execution.task_id,
            conversation_id: facts.scope.conversation_id,
            execution_id: execution.execution_id,
            call_id: &call.call_id,
            tool: &call.name,
            action: tool.action(),
            resource: tool.resource(),
            arguments: &call.arguments,
            skill,
        };
        match self
            .authorizer
            .record_tool_outcome(authorization, &outcome)
            .await
        {
            Ok(()) => outcome,
            // 结果审计失败时不得让结果看似“已确认可重试”：统一记录为授权服务不可用。
            Err(_) => crate::tools::error(tools::AUTHORIZATION_UNAVAILABLE),
        }
    }

    async fn finish_dispatch(
        &self,
        scope: &ConversationScope,
        attempt: Option<&ToolAttempt>,
        outcome: ToolOutcome,
    ) -> ToolOutcome {
        match (self.journal, attempt) {
            (Some(journal), Some(attempt)) => {
                if journal
                    .finish_dispatch(scope, attempt, &outcome)
                    .await
                    .is_err()
                {
                    return crate::tools::error(crate::tools::UNKNOWN_OUTCOME);
                }
                outcome
            }
            _ => outcome,
        }
    }

    async fn dispatch_batch(
        &self,
        facts: &TurnFacts<'_>,
        execution: &Execution,
        response: &ModelResponse,
        cancellation: &Cancellation,
        state: &mut LoopState,
        now: DateTime<Utc>,
    ) -> Result<BatchOutcome, AgentLoopError> {
        let tools_were_disabled = state.tools_disabled;
        let mut calls = Vec::with_capacity(response.tool_calls.len());
        let mut stop = None;
        let mut duplicate = false;
        let mut timed_out = false;
        let mut awaiting_input = false;

        for call in &response.tool_calls {
            // 已提交过的调用 ID 再次出现即无法可靠持久化（执行内唯一），安全停止并丢弃该批。
            if state.used_call_ids.contains(&call.call_id) {
                duplicate = true;
                break;
            }
            state.used_call_ids.insert(call.call_id.clone());
            let fingerprint = tool_call_fingerprint(&call.name, &call.arguments);
            let consecutive = state
                .tool_call_guard
                .as_ref()
                .is_some_and(|guard| guard.fingerprint == fingerprint);
            if consecutive
                && !state.tool_call_guard.as_ref().is_some_and(|guard| {
                    guard.history.allows(self.config.max_duplicate_tool_retries)
                })
            {
                self.finish_tool_call(
                    call,
                    crate::tools::error(tools::DUPLICATE_TOOL_CALL),
                    None,
                    &mut calls,
                    state,
                    None,
                );
                continue;
            }
            if !consecutive {
                state.tool_call_guard = Some(ToolCallGuard {
                    fingerprint: fingerprint.clone(),
                    history: ToolCallHistory::default(),
                });
            }
            if let Some(observer) = self.model_stream {
                observer.on_tool_started(&call.call_id, &call.name);
            }
            if stop.is_some() || tools_were_disabled || timed_out || awaiting_input {
                self.finish_tool_call(
                    call,
                    crate::tools::error(tools::NOT_EXECUTED),
                    None,
                    &mut calls,
                    state,
                    Some(&fingerprint),
                );
                continue;
            }
            if cancellation.is_cancelled() {
                self.finish_tool_call(
                    call,
                    crate::tools::error(tools::CANCELLED),
                    None,
                    &mut calls,
                    state,
                    Some(&fingerprint),
                );
                stop = Some(ExecutionStop::Cancelled);
                continue;
            }
            let Some(tool) = self.tools.find(&call.name) else {
                self.finish_tool_call(
                    call,
                    crate::tools::error(tools::UNKNOWN_TOOL),
                    None,
                    &mut calls,
                    state,
                    Some(&fingerprint),
                );
                continue;
            };
            if state.dispatched_calls >= self.config.max_tool_calls {
                self.finish_tool_call(
                    call,
                    crate::tools::error(tools::TOOL_CALL_LIMIT),
                    None,
                    &mut calls,
                    state,
                    Some(&fingerprint),
                );
                continue;
            }
            let invocation = match tool.prepare(&call.arguments, &self.config) {
                Ok(invocation) => invocation,
                Err(code) => {
                    self.finish_tool_call(
                        call,
                        crate::tools::error(code),
                        None,
                        &mut calls,
                        state,
                        Some(&fingerprint),
                    );
                    continue;
                }
            };
            state.dispatched_calls = state.dispatched_calls.saturating_add(1);

            // load_skill 在授权前解析目录元数据，授权事实可以携带确切的技能来源。
            let skill: Option<&SkillMetadata> = match &invocation {
                Invocation::LoadSkill { id, scope } => {
                    match resolve_skill(self.skills.summaries(), id, *scope) {
                        Ok(metadata) => Some(metadata),
                        Err(SkillResolveError::NotFound) => {
                            self.finish_tool_call(
                                call,
                                crate::tools::error(tools::SKILL_NOT_FOUND),
                                None,
                                &mut calls,
                                state,
                                Some(&fingerprint),
                            );
                            continue;
                        }
                        Err(SkillResolveError::Ambiguous) => {
                            self.finish_tool_call(
                                call,
                                crate::tools::error(tools::SKILL_AMBIGUOUS),
                                None,
                                &mut calls,
                                state,
                                Some(&fingerprint),
                            );
                            continue;
                        }
                    }
                }
                Invocation::MemorySearch { .. }
                | Invocation::MemoryPropose { .. }
                | Invocation::MemoryWrite { .. }
                | Invocation::MemoryGet { .. }
                | Invocation::Local(_)
                | Invocation::External { .. } => None,
            };

            if let Err(error) = self
                .authorizer
                .authorize_tool_call(ToolCallAuthorization {
                    agent_did: &facts.scope.agent_did,
                    device_id: facts.device_id,
                    task_id: execution.task_id,
                    conversation_id: facts.scope.conversation_id,
                    execution_id: execution.execution_id,
                    call_id: &call.call_id,
                    tool: &call.name,
                    action: tool.action(),
                    resource: tool.resource(),
                    arguments: &call.arguments,
                    skill,
                })
                .await
            {
                self.finish_tool_call(
                    call,
                    crate::tools::error(authorization_code(error)),
                    None,
                    &mut calls,
                    state,
                    Some(&fingerprint),
                );
                continue;
            }

            let effect = tool.effect();
            let hook_event = ToolUseEvent {
                execution_id: execution.execution_id,
                call_id: call.call_id.clone(),
                tool_name: call.name.clone(),
                arguments: call.arguments.clone(),
                effect,
            };
            let hook_cx = HookContext {
                scope: facts.scope,
                execution_id: execution.execution_id,
                now: facts.now,
                cancel: cancellation,
            };
            if let Err(denial) = self
                .hooks
                .run_pre_tool(&hook_cx, hook_event.clone(), &mut state.hook_log)
                .await
            {
                self.finish_tool_call(
                    call,
                    crate::tools::error(hook_denial_code(&denial)),
                    None,
                    &mut calls,
                    state,
                    Some(&fingerprint),
                );
                continue;
            }
            let context = ToolContext {
                memory: self.memory,
                memory_embedder: self.config.memory_embedder.clone(),
                trips: self.trips,
                skills: self.skills,
                agent_did: &facts.scope.agent_did,
                scope: facts.scope,
                task_id: execution.task_id,
                max_skill_bytes: self.config.max_skill_bytes,
                now,
            };
            let attempt = ToolAttempt {
                execution_id: execution.execution_id,
                call_id: call.call_id.clone(),
                tool_name: call.name.clone(),
                started_at: now,
            };
            if effect == ToolEffect::SideEffecting {
                if let Some(journal) = self.journal {
                    if journal.begin_dispatch(facts.scope, &attempt).await.is_err() {
                        self.finish_tool_call(
                            call,
                            crate::tools::error(crate::tools::JOURNAL_UNAVAILABLE),
                            None,
                            &mut calls,
                            state,
                            Some(&fingerprint),
                        );
                        continue;
                    }
                }
            }
            let attempt = (effect == ToolEffect::SideEffecting).then_some(&attempt);
            let tool_started = Instant::now();
            let mut cancelled_during_tool = false;
            let execute = tool.execute(&context, &invocation, skill);
            let outcome = tokio::select! {
                biased;
                _ = cancellation.cancelled() => {
                    cancelled_during_tool = true;
                    let code = if effect == ToolEffect::SideEffecting {
                        tools::UNKNOWN_OUTCOME
                    } else {
                        tools::CANCELLED
                    };
                    let outcome = crate::tools::error(code);
                    self.finish_dispatch(facts.scope, attempt, outcome).await
                }
                result = tokio::time::timeout(self.config.tool_call_timeout, execute) => {
                    let outcome = match result {
                        // 工具超时对模型可见；该批其余调用不执行，下一轮不再提供工具。
                        Err(_elapsed) => {
                            timed_out = true;
                            tools::error(if effect == ToolEffect::SideEffecting {
                                tools::UNKNOWN_OUTCOME
                            } else {
                                tools::TIMEOUT
                            })
                        }
                        // 取消可能发生在工具内部；结果已不可信，统一记为取消并停止派发。
                        Ok(_) if cancellation.is_cancelled() => {
                            cancelled_during_tool = true;
                            tools::error(if effect == ToolEffect::SideEffecting {
                                tools::UNKNOWN_OUTCOME
                            } else {
                                tools::CANCELLED
                            })
                        }
                        Ok(outcome) => crate::tools::enforce_output_limit(
                            outcome,
                            self.config.max_tool_output_bytes,
                        ),
                    };
                    self.finish_dispatch(facts.scope, attempt, outcome)
                        .await
                }
            };
            let duration_ms = Some(elapsed_ms(tool_started));
            let outcome = self
                .record_tool_outcome(facts, execution, tool, call, skill, outcome)
                .await;
            let result_event = ToolResultEvent {
                call: hook_event,
                outcome: outcome.clone(),
                duration_ms,
            };
            self.hooks
                .run_post_tool(&hook_cx, &result_event, &mut state.hook_log)
                .await;
            if cancelled_during_tool {
                stop = Some(ExecutionStop::Cancelled);
            }
            awaiting_input = tool.waits_for_user_input(&outcome);
            self.finish_tool_call(
                call,
                outcome,
                duration_ms,
                &mut calls,
                state,
                Some(&fingerprint),
            );
        }

        Ok(BatchOutcome {
            assistant_text: (!response.text.trim().is_empty()).then(|| response.text.clone()),
            reasoning: non_empty_reasoning(&response.reasoning),
            calls: if duplicate { Vec::new() } else { calls },
            stop,
            duplicate,
            tools_disabled: timed_out,
            tools_were_disabled,
            awaiting_input,
        })
    }

    fn finish_tool_call(
        &self,
        call: &ModelToolCall,
        outcome: ToolOutcome,
        duration_ms: Option<u64>,
        calls: &mut Vec<ToolCallRecord>,
        state: &mut LoopState,
        fingerprint: Option<&str>,
    ) {
        if let Some(fingerprint) = fingerprint {
            state.record_tool_call_outcome(fingerprint, &outcome);
        }
        if let Some(observer) = self.model_stream {
            observer.on_tool_finished(&call.call_id, &call.name, &outcome, duration_ms);
        }
        calls.push(record(call, outcome, duration_ms));
    }
}

struct TurnFacts<'a> {
    scope: &'a ConversationScope,
    device_id: DeviceId,
    now: DateTime<Utc>,
    instructions: &'a str,
}

fn tool_call_fingerprint(name: &str, arguments: &serde_json::Value) -> String {
    let mut canonical = String::new();
    canonical_json(arguments, &mut canonical);
    format!("{name}\u{0}{canonical}")
}

fn canonical_json(value: &serde_json::Value, out: &mut String) {
    match value {
        serde_json::Value::Null => out.push_str("null"),
        serde_json::Value::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
        serde_json::Value::Number(value) => out.push_str(&value.to_string()),
        serde_json::Value::String(value) => {
            if let Ok(encoded) = serde_json::to_string(value) {
                out.push_str(&encoded);
            }
        }
        serde_json::Value::Array(values) => {
            out.push('[');
            for (index, item) in values.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                canonical_json(item, out);
            }
            out.push(']');
        }
        serde_json::Value::Object(values) => {
            out.push('{');
            let mut keys = values.keys().collect::<Vec<_>>();
            keys.sort_unstable();
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                if let Ok(encoded) = serde_json::to_string(key) {
                    out.push_str(&encoded);
                }
                out.push(':');
                if let Some(item) = values.get(key) {
                    canonical_json(item, out);
                }
            }
            out.push('}');
        }
    }
}

#[derive(Default)]
struct ToolCallHistory {
    succeeded: bool,
    terminal_failure: bool,
    retryable_failures: u32,
}

impl ToolCallHistory {
    fn allows(&self, max_retries: u32) -> bool {
        !self.succeeded && !self.terminal_failure && self.retryable_failures <= max_retries
    }

    fn record(&mut self, outcome: &ToolOutcome) {
        match classify_tool_outcome(outcome) {
            ToolCallDisposition::Success => self.succeeded = true,
            ToolCallDisposition::RetryableFailure => {
                self.retryable_failures = self.retryable_failures.saturating_add(1);
            }
            ToolCallDisposition::TerminalFailure => self.terminal_failure = true,
        }
    }
}

enum ToolCallDisposition {
    Success,
    RetryableFailure,
    TerminalFailure,
}

fn classify_tool_outcome(outcome: &ToolOutcome) -> ToolCallDisposition {
    match outcome {
        ToolOutcome::Result { value } => {
            let explicit_error =
                value.get("isError").and_then(serde_json::Value::as_bool) == Some(true);
            let script_error = value
                .get("exit_code")
                .is_some_and(|code| code.as_i64() != Some(0));
            if explicit_error || script_error {
                ToolCallDisposition::RetryableFailure
            } else {
                ToolCallDisposition::Success
            }
        }
        ToolOutcome::Error { code } if code == tools::UNKNOWN_OUTCOME => {
            ToolCallDisposition::TerminalFailure
        }
        ToolOutcome::Error { .. } => ToolCallDisposition::RetryableFailure,
    }
}

struct ToolCallGuard {
    fingerprint: String,
    history: ToolCallHistory,
}

#[derive(Default)]
struct LoopState {
    used_call_ids: HashSet<String>,
    /// 仅记录最近连续的工具调用；其他工具介入会重置防呆计数，因为状态可能已改变。
    tool_call_guard: Option<ToolCallGuard>,
    dispatched_calls: u32,
    accumulated: Vec<ToolCallRecord>,
    dropped_segments: u32,
    tools_disabled: bool,
    compactions: u32,
    compacted_messages: u32,
    summary_tokens: u32,
    overflow_recovery_attempted: bool,
    hook_log: HookRunLog,
}

impl LoopState {
    fn record_tool_call_outcome(&mut self, fingerprint: &str, outcome: &ToolOutcome) {
        if let Some(guard) = self.tool_call_guard.as_mut() {
            if guard.fingerprint == fingerprint {
                guard.history.record(outcome);
            }
        }
    }
}

struct CompactionApplied {
    compacted_messages: u32,
    summary_tokens: u32,
}

enum CompactionStep {
    Compacted(CompactionApplied),
    Skipped,
    Failed,
    Cancelled,
    TimedOut,
    Denied(HookDenial),
}

fn compaction_outcome(step: &CompactionStep) -> CompactionOutcome {
    match step {
        CompactionStep::Compacted(_) => CompactionOutcome::Compacted,
        CompactionStep::Skipped => CompactionOutcome::Skipped,
        CompactionStep::Failed => CompactionOutcome::Failed,
        CompactionStep::Cancelled => CompactionOutcome::Cancelled,
        CompactionStep::TimedOut => CompactionOutcome::TimedOut,
        CompactionStep::Denied(_) => CompactionOutcome::Denied,
    }
}

fn apply_compaction(state: &mut LoopState, applied: CompactionApplied) {
    state.compactions = state.compactions.saturating_add(1);
    state.compacted_messages = state
        .compacted_messages
        .saturating_add(applied.compacted_messages);
    state.summary_tokens = state.summary_tokens.saturating_add(applied.summary_tokens);
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn recorded_duration_ms(execution: &Execution) -> u64 {
    execution.ended_at.map_or(0, |ended| {
        u64::try_from((ended - execution.started_at).num_milliseconds().max(0)).unwrap_or(0)
    })
}

fn turn_stats(
    model_rounds: u32,
    tool_calls: usize,
    duration_ms: u64,
    state: &LoopState,
) -> TurnStats {
    TurnStats {
        model_rounds,
        tool_calls: u32::try_from(tool_calls).unwrap_or(u32::MAX),
        compactions: state.compactions,
        compacted_messages: state.compacted_messages,
        summary_tokens: state.summary_tokens,
        duration_ms,
    }
}

struct BatchOutcome {
    assistant_text: Option<String>,
    reasoning: Option<String>,
    calls: Vec<ToolCallRecord>,
    stop: Option<ExecutionStop>,
    duplicate: bool,
    tools_disabled: bool,
    tools_were_disabled: bool,
    awaiting_input: bool,
}

fn record(call: &ModelToolCall, outcome: ToolOutcome, duration_ms: Option<u64>) -> ToolCallRecord {
    ToolCallRecord {
        call_id: call.call_id.clone(),
        name: call.name.clone(),
        arguments: call.arguments.clone(),
        outcome,
        duration_ms,
    }
}

fn non_empty_reasoning(value: &str) -> Option<String> {
    (!value.trim().is_empty()).then(|| value.to_owned())
}

/// 把拦截器拒绝码映射为工具错误码：仅透传稳定 hook 错误码，其余一律按 `hook_denied` 拒绝。
fn hook_denial_code(denial: &HookDenial) -> &'static str {
    match denial.code {
        HOOK_DENIED | HOOK_TIMEOUT | HOOK_FAILED | HOOK_INVALID_OUTPUT | HOOK_UNAVAILABLE => {
            denial.code
        }
        _ => crate::tools::HOOK_DENIED,
    }
}

fn authorization_code(error: AuthorizationError) -> &'static str {
    match error {
        AuthorizationError::Denied | AuthorizationError::Expired | AuthorizationError::Revoked => {
            tools::PERMISSION_DENIED
        }
        AuthorizationError::Unavailable => tools::AUTHORIZATION_UNAVAILABLE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_history_classifies_retryable_and_terminal_outcomes() {
        let error = ToolOutcome::Error {
            code: tools::TOOL_FAILED.to_owned(),
        };
        let mut history = ToolCallHistory::default();
        history.record(&error);
        assert!(history.allows(2));
        history.record(&error);
        assert!(history.allows(2));
        history.record(&error);
        assert!(!history.allows(2));

        let mut success = ToolCallHistory::default();
        success.record(&ToolOutcome::Result {
            value: serde_json::json!({"ok": true}),
        });
        assert!(!success.allows(3));

        let mut script_failure = ToolCallHistory::default();
        script_failure.record(&ToolOutcome::Result {
            value: serde_json::json!({"exit_code": 1}),
        });
        assert!(script_failure.allows(3));

        let mut unknown = ToolCallHistory::default();
        unknown.record(&ToolOutcome::Error {
            code: tools::UNKNOWN_OUTCOME.to_owned(),
        });
        assert!(!unknown.allows(3));

        assert!(matches!(
            classify_tool_outcome(&ToolOutcome::Result {
                value: serde_json::json!({"isError": true}),
            }),
            ToolCallDisposition::RetryableFailure
        ));
        assert!(matches!(
            classify_tool_outcome(&ToolOutcome::Result {
                value: serde_json::json!({"exit_code": 0}),
            }),
            ToolCallDisposition::Success
        ));
    }

    #[test]
    fn config_rejects_zero_limits_and_out_of_range_history() {
        let valid = AgentLoopConfig::default();
        assert!(valid.validate().is_ok());

        let invalid = [
            AgentLoopConfig {
                max_model_rounds: 0,
                ..valid.clone()
            },
            AgentLoopConfig {
                max_tool_calls: 0,
                ..valid.clone()
            },
            AgentLoopConfig {
                max_request_bytes: 0,
                ..valid.clone()
            },
            AgentLoopConfig {
                max_response_bytes: 0,
                ..valid.clone()
            },
            AgentLoopConfig {
                max_tool_output_bytes: 0,
                ..valid.clone()
            },
            AgentLoopConfig {
                max_history_messages: 0,
                ..valid.clone()
            },
            AgentLoopConfig {
                max_history_messages: MAX_HISTORY_PAGE + 1,
                ..valid.clone()
            },
            AgentLoopConfig {
                max_skill_bytes: 0,
                ..valid.clone()
            },
            AgentLoopConfig {
                max_memory_results: 0,
                ..valid.clone()
            },
            AgentLoopConfig {
                max_memory_results: MAX_MEMORY_QUERY_LIMIT + 1,
                ..valid.clone()
            },
            AgentLoopConfig {
                model_call_timeout: Duration::ZERO,
                ..valid.clone()
            },
            AgentLoopConfig {
                tool_call_timeout: Duration::ZERO,
                ..valid.clone()
            },
            AgentLoopConfig {
                context_window_tokens: Some(
                    valid.reserved_output_tokens + valid.safety_margin_tokens,
                ),
                ..valid.clone()
            },
            AgentLoopConfig {
                reserved_output_tokens: 0,
                ..valid.clone()
            },
            AgentLoopConfig {
                safety_margin_tokens: 0,
                ..valid.clone()
            },
            AgentLoopConfig {
                compaction_trigger_percent: 0,
                ..valid.clone()
            },
            AgentLoopConfig {
                compaction_keep_tail_percent: 0,
                ..valid.clone()
            },
            AgentLoopConfig {
                compaction_keep_tail_percent: 80,
                compaction_trigger_percent: 80,
                ..valid.clone()
            },
            AgentLoopConfig {
                max_summary_bytes: 0,
                ..valid.clone()
            },
            AgentLoopConfig {
                max_compactions_per_turn: 0,
                ..valid.clone()
            },
        ];
        for config in invalid {
            assert!(matches!(
                config.validate(),
                Err(AgentLoopError::InvalidConfig)
            ));
        }
    }
}
