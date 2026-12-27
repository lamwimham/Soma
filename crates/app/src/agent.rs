//! 无头 Agent 循环：有界的模型/工具轮次，提交后才继续下一步。
//!
//! 循环只通过端口访问模型、存储、记忆、技能和授权；供应商协议、SQLite 与策略实现都在
//! 适配器边界。上下文按确定性字节预算裁剪，工具结果先提交再进入下一轮模型请求。

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use agent_core::conversation::{
    Admission, ConversationScope, ConversationStore, ConversationStoreError, DispatchJournal,
    Execution, ExecutionState, ExecutionStop, MessageBody, ToolAttempt, ToolCallRecord,
    ToolOutcome, TurnInput, TurnUpdate, MAX_HISTORY_PAGE,
};
use agent_core::identity::DeviceId;
use agent_core::memory::{MemoryStore, MAX_MEMORY_QUERY_LIMIT};
use agent_core::model::{
    ModelContext, ModelProvider, ModelProviderError, ModelResponse, ModelStreamObserver,
    ModelToolCall,
};
use agent_core::security::DataScope;
use agent_core::skill::SkillMetadata;
use chrono::{DateTime, Utc};
use thiserror::Error;
use tokio::sync::Notify;
use uuid::Uuid;

use crate::authorization::{
    AgentAuthorizer, AuthorizationError, ModelRequestAuthorization, ToolCallAuthorization,
};
use crate::context::{ContextConfig, ContextError, ContextManager, ContextPlan};
use crate::model::{generate_reply, generate_reply_streaming};
use crate::skill::{resolve_skill, SkillResolveError, SkillSource};
use crate::tools::{self, Invocation, ToolContext, ToolEffect, ToolRegistry};

/// 循环的所有命名上限。默认值是有界且偏保守的本地运行预算。
#[derive(Debug, Clone)]
pub struct AgentLoopConfig {
    pub max_model_rounds: u32,
    pub max_tool_calls: u32,
    pub max_request_bytes: usize,
    pub max_response_bytes: usize,
    pub max_tool_output_bytes: usize,
    pub max_history_messages: u32,
    pub max_skill_bytes: usize,
    pub max_memory_results: usize,
    pub model_call_timeout: Duration,
    pub tool_call_timeout: Duration,
}

impl Default for AgentLoopConfig {
    fn default() -> Self {
        Self {
            max_model_rounds: 4,
            max_tool_calls: 8,
            max_request_bytes: 64 * 1024,
            max_response_bytes: 32 * 1024,
            max_tool_output_bytes: 16 * 1024,
            max_history_messages: 32,
            max_skill_bytes: 64 * 1024,
            max_memory_results: 5,
            model_call_timeout: Duration::from_secs(30),
            tool_call_timeout: Duration::from_secs(10),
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
            && !self.tool_call_timeout.is_zero();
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
}

/// 本轮执行的轨迹统计。取消与失败也按已开始/已记录的动作计数。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TurnStats {
    /// 实际启动的模型调用轮次数（含被取消的调用）。
    pub model_rounds: u32,
    /// 本轮记录的工具调用数（含取消和未执行的调用）。
    pub tool_calls: u32,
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
        }
    }

    /// 注入文本增量观察者；宿主用它把模型读取路径中的增量转发给界面。
    pub fn with_model_stream(mut self, observer: &'a dyn ModelStreamObserver) -> Self {
        self.model_stream = Some(observer);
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

            // 3. 组装受预算约束的请求；失败时停止运行中的执行，避免留下 Running 状态。
            let plan = match self
                .plan_request(&facts, &execution, state.tools_disabled)
                .await
            {
                Ok(plan) => plan,
                Err(error) => {
                    self.commit_stop(&facts, &execution, ExecutionStop::Failed)
                        .await?;
                    return Err(error);
                }
            };
            state.dropped_segments = state.dropped_segments.saturating_add(plan.dropped_segments);

            let context = ModelContext {
                agent_did: scope.agent_did.clone(),
                device_id: facts.device_id,
                task_id: execution.task_id,
            };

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

            // 5. 模型调用：取消与超时都在等待时生效。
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
            let response = match call {
                None => {
                    return self
                        .stop_outcome(
                            &facts,
                            execution,
                            ExecutionStop::Cancelled,
                            round,
                            started,
                            state,
                        )
                        .await
                }
                Some(Err(_elapsed)) => {
                    return self
                        .stop_outcome(
                            &facts,
                            execution,
                            ExecutionStop::TimedOut,
                            round,
                            started,
                            state,
                        )
                        .await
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
                                state,
                            )
                            .await;
                    }
                    self.commit_stop(&facts, &execution, ExecutionStop::Failed)
                        .await?;
                    return Err(AgentLoopError::Provider(error));
                }
                Some(Ok(Ok(response))) => response,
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
                        },
                        facts.now,
                    )
                    .await?;
                let stats = turn_stats(round, state.accumulated.len(), elapsed_ms(started));
                return Ok(TurnOutcome {
                    execution: committed,
                    reply: Some(reply),
                    tool_calls: state.accumulated,
                    dropped_segments: state.dropped_segments,
                    stats,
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
                let stats = turn_stats(round, state.accumulated.len(), elapsed_ms(started));
                return Ok(TurnOutcome {
                    execution: stopped,
                    reply: None,
                    tool_calls: state.accumulated,
                    dropped_segments: state.dropped_segments,
                    stats,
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
                        calls: batch.calls.clone(),
                    },
                    facts.now,
                )
                .await?;
            execution = committed;
            state.accumulated.extend(batch.calls);
            if let Some(reason) = batch.stop {
                return self
                    .stop_outcome(&facts, execution, reason, round, started, state)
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
        );
        Ok(TurnOutcome {
            execution,
            reply,
            tool_calls,
            dropped_segments: 0,
            stats,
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

    async fn stop_outcome(
        &self,
        facts: &TurnFacts<'_>,
        execution: Execution,
        reason: ExecutionStop,
        model_rounds: u32,
        started: Instant,
        state: LoopState,
    ) -> Result<TurnOutcome, AgentLoopError> {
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
        let stats = turn_stats(model_rounds, state.accumulated.len(), elapsed_ms(started));
        Ok(TurnOutcome {
            execution: committed,
            reply: None,
            tool_calls: state.accumulated,
            dropped_segments: state.dropped_segments,
            stats,
        })
    }

    async fn plan_request(
        &self,
        facts: &TurnFacts<'_>,
        execution: &Execution,
        tools_disabled: bool,
    ) -> Result<ContextPlan, AgentLoopError> {
        let context = ContextManager::new(
            self.store,
            self.skills,
            &self.tools,
            ContextConfig {
                max_request_bytes: self.config.max_request_bytes,
                max_history_messages: self.config.max_history_messages,
            },
            facts.instructions,
        );
        context
            .plan(facts.scope, execution.input_message_id, tools_disabled)
            .await
            .map_err(AgentLoopError::from)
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

        for call in &response.tool_calls {
            // 已提交过的调用 ID 再次出现即无法可靠持久化（执行内唯一），安全停止并丢弃该批。
            if state.used_call_ids.contains(&call.call_id) {
                duplicate = true;
                break;
            }
            state.used_call_ids.insert(call.call_id.clone());
            if stop.is_some() || tools_were_disabled || timed_out {
                calls.push(record(call, crate::tools::error(tools::NOT_EXECUTED)));
                continue;
            }
            if cancellation.is_cancelled() {
                calls.push(record(call, crate::tools::error(tools::CANCELLED)));
                stop = Some(ExecutionStop::Cancelled);
                continue;
            }
            let Some(tool) = self.tools.find(&call.name) else {
                calls.push(record(
                    call,
                    crate::tools::error(crate::tools::UNKNOWN_TOOL),
                ));
                continue;
            };
            if state.dispatched_calls >= self.config.max_tool_calls {
                calls.push(record(call, crate::tools::error(tools::TOOL_CALL_LIMIT)));
                continue;
            }
            let invocation = match tool.prepare(&call.arguments, &self.config) {
                Ok(invocation) => invocation,
                Err(code) => {
                    calls.push(record(call, crate::tools::error(code)));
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
                            calls.push(record(call, crate::tools::error(tools::SKILL_NOT_FOUND)));
                            continue;
                        }
                        Err(SkillResolveError::Ambiguous) => {
                            calls.push(record(call, crate::tools::error(tools::SKILL_AMBIGUOUS)));
                            continue;
                        }
                    }
                }
                Invocation::MemorySearch { .. } | Invocation::External { .. } => None,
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
                calls.push(record(call, crate::tools::error(authorization_code(error))));
                continue;
            }

            let context = ToolContext {
                memory: self.memory,
                skills: self.skills,
                agent_did: &facts.scope.agent_did,
                max_skill_bytes: self.config.max_skill_bytes,
            };
            let effect = tool.effect();
            let attempt = ToolAttempt {
                execution_id: execution.execution_id,
                call_id: call.call_id.clone(),
                tool_name: call.name.clone(),
                started_at: now,
            };
            if effect == ToolEffect::SideEffecting {
                if let Some(journal) = self.journal {
                    if journal.begin_dispatch(facts.scope, &attempt).await.is_err() {
                        calls.push(record(
                            call,
                            crate::tools::error(crate::tools::JOURNAL_UNAVAILABLE),
                        ));
                        continue;
                    }
                }
            }
            let attempt = (effect == ToolEffect::SideEffecting).then_some(&attempt);
            let execute = tool.execute(&context, &invocation, skill);
            let outcome = tokio::select! {
                biased;
                _ = cancellation.cancelled() => {
                    let code = if effect == ToolEffect::SideEffecting {
                        tools::UNKNOWN_OUTCOME
                    } else {
                        tools::CANCELLED
                    };
                    let outcome = crate::tools::error(code);
                    let outcome = self
                        .finish_dispatch(facts.scope, attempt, outcome)
                        .await;
                    let outcome = self
                        .record_tool_outcome(facts, execution, tool, call, skill, outcome)
                        .await;
                    calls.push(record(call, outcome));
                    stop = Some(ExecutionStop::Cancelled);
                    continue;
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
                            stop = Some(ExecutionStop::Cancelled);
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
            let outcome = self
                .record_tool_outcome(facts, execution, tool, call, skill, outcome)
                .await;
            calls.push(record(call, outcome));
        }

        Ok(BatchOutcome {
            assistant_text: (!response.text.trim().is_empty()).then(|| response.text.clone()),
            calls: if duplicate { Vec::new() } else { calls },
            stop,
            duplicate,
            tools_disabled: timed_out,
            tools_were_disabled,
        })
    }
}

struct TurnFacts<'a> {
    scope: &'a ConversationScope,
    device_id: DeviceId,
    now: DateTime<Utc>,
    instructions: &'a str,
}

#[derive(Default)]
struct LoopState {
    used_call_ids: HashSet<String>,
    dispatched_calls: u32,
    accumulated: Vec<ToolCallRecord>,
    dropped_segments: u32,
    tools_disabled: bool,
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn recorded_duration_ms(execution: &Execution) -> u64 {
    execution.ended_at.map_or(0, |ended| {
        u64::try_from((ended - execution.started_at).num_milliseconds().max(0)).unwrap_or(0)
    })
}

fn turn_stats(model_rounds: u32, tool_calls: usize, duration_ms: u64) -> TurnStats {
    TurnStats {
        model_rounds,
        tool_calls: u32::try_from(tool_calls).unwrap_or(u32::MAX),
        duration_ms,
    }
}

struct BatchOutcome {
    assistant_text: Option<String>,
    calls: Vec<ToolCallRecord>,
    stop: Option<ExecutionStop>,
    duplicate: bool,
    tools_disabled: bool,
    tools_were_disabled: bool,
}

fn record(call: &ModelToolCall, outcome: ToolOutcome) -> ToolCallRecord {
    ToolCallRecord {
        call_id: call.call_id.clone(),
        name: call.name.clone(),
        arguments: call.arguments.clone(),
        outcome,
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
                ..valid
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
