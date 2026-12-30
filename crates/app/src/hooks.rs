//! 应用层 hook 注册表与生命周期点载荷。
//!
//! 每个 hook 点持有按 `(priority, 注册顺序)` 在注册期排序一次的列表；执行期不再重排。
//! 载荷是结构体而不是 map，字段增删会强制所有消费方一并更新。

use std::sync::Arc;

use agent_core::conversation::{ExecutionStop, ToolOutcome};
use agent_core::hook::{
    order_interceptors, order_observers, run_interceptors, run_interceptors_fail_open,
    run_observers, HookContext, HookDenial, HookPoint, HookRunLog, Interceptor, Observer,
    HOOK_INVALID_OUTPUT,
};
use agent_core::identity::ExecutionId;
use agent_core::model::{ModelStopReason, ModelUsage};
use serde_json::Value;

use crate::context::{validate_context_append, ContextPlan};
use crate::tools::ToolEffect;

/// `PreToolUse` 载荷：已通过参数校验与授权、尚未派发的工具调用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolUseEvent {
    pub execution_id: ExecutionId,
    pub call_id: String,
    pub tool_name: String,
    pub arguments: Value,
    pub effect: ToolEffect,
}

/// `PostToolUse` 载荷：已提交最终结果（含审计失败后的替换结果）的工具调用。
///
/// `call` 与 `PreToolUse` 看到的事件一致：hook 不能据此改动已准备并执行的参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResultEvent {
    pub call: ToolUseEvent,
    pub outcome: ToolOutcome,
    pub duration_ms: Option<u64>,
}

/// `UserPromptSubmit` 载荷：已接纳的新执行。重放同一请求（`Admission::Existing`）不会触发。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptSubmit {
    pub execution_id: ExecutionId,
    pub input_message_id: i64,
    /// 用户提交的纯文本；问题回复、重试等非文本输入为 `None`。
    pub prompt: Option<String>,
}

/// 触发模型调用的阶段：主循环回合或上下文压缩。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelPurpose {
    Turn,
    Compaction,
}

/// `PreModelCall` / `PostModelCall` 载荷。
///
/// 调用前 `usage` 与 `stop_reason` 为 `None`；响应被接受后记录供应商报告的用量与停止原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelCallEvent {
    pub purpose: ModelPurpose,
    pub round: u32,
    pub usage: Option<ModelUsage>,
    pub stop_reason: Option<ModelStopReason>,
}

/// 压缩观察器看到的结果分类；`Started` 只出现在 `PreCompact`，其余对应压缩步骤最终结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionOutcome {
    Started,
    Compacted,
    Skipped,
    Failed,
    Denied,
    Cancelled,
    TimedOut,
}

/// `PreCompact` / `PostCompact` 载荷：触发压缩的模型轮次与后置结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactionEvent {
    pub trigger_round: u32,
    pub outcome: CompactionOutcome,
}

/// `Stop` 载荷：`stop_outcome` 提交终态之前观察到的最终事实，观察器不可修改。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopEvent {
    pub reason: ExecutionStop,
    pub model_rounds: u32,
    pub tool_calls: u32,
    pub duration_ms: u64,
}

/// 挂载到 `AgentLoop` 的 hook 集合；`Default` 为空，即恒等行为。
///
/// 生命周期 `'a` 允许内置 hook 借用循环持有的端口（例如 memory hook 借用 `MemoryStore`）；
/// 编译期内置 hook 与用户/插件 hook 共用同一个注册表。
#[derive(Default, Clone)]
pub struct Hooks<'a> {
    context: Vec<Arc<dyn Interceptor<ContextPlan> + 'a>>,
    pre_prompt: Vec<Arc<dyn Interceptor<PromptSubmit> + 'a>>,
    pre_model: Vec<Arc<dyn Interceptor<ModelCallEvent> + 'a>>,
    post_model: Vec<Arc<dyn Observer<ModelCallEvent> + 'a>>,
    pre_tool: Vec<Arc<dyn Interceptor<ToolUseEvent> + 'a>>,
    post_tool: Vec<Arc<dyn Observer<ToolResultEvent> + 'a>>,
    pre_compact: Vec<Arc<dyn Observer<CompactionEvent> + 'a>>,
    post_compact: Vec<Arc<dyn Observer<CompactionEvent> + 'a>>,
    stop: Vec<Arc<dyn Observer<StopEvent> + 'a>>,
}

impl<'a> Hooks<'a> {
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册一个 `ContextAssemble` 拦截器；重排规则与 `with_pre_tool` 相同。
    pub fn with_context(mut self, hook: Arc<dyn Interceptor<ContextPlan> + 'a>) -> Self {
        self.context.push(hook);
        self.context = order_interceptors(std::mem::take(&mut self.context));
        self
    }

    /// 注册一个 `UserPromptSubmit` 拦截器。
    pub fn with_pre_prompt(mut self, hook: Arc<dyn Interceptor<PromptSubmit> + 'a>) -> Self {
        self.pre_prompt.push(hook);
        self.pre_prompt = order_interceptors(std::mem::take(&mut self.pre_prompt));
        self
    }

    /// 注册一个 `PreModelCall` 拦截器；对回合调用与压缩调用同样生效。
    pub fn with_pre_model(mut self, hook: Arc<dyn Interceptor<ModelCallEvent> + 'a>) -> Self {
        self.pre_model.push(hook);
        self.pre_model = order_interceptors(std::mem::take(&mut self.pre_model));
        self
    }

    /// 注册一个 `PostModelCall` 观察器。
    pub fn with_post_model(mut self, hook: Arc<dyn Observer<ModelCallEvent> + 'a>) -> Self {
        self.post_model.push(hook);
        self.post_model = order_observers(std::mem::take(&mut self.post_model));
        self
    }

    /// 注册一个 `PreToolUse` 拦截器；重排一次以维持 `(priority, 注册顺序)`。
    pub fn with_pre_tool(mut self, hook: Arc<dyn Interceptor<ToolUseEvent> + 'a>) -> Self {
        self.pre_tool.push(hook);
        self.pre_tool = order_interceptors(std::mem::take(&mut self.pre_tool));
        self
    }

    /// 注册一个 `PostToolUse` 观察器；重排规则与 `with_pre_tool` 相同。
    pub fn with_post_tool(mut self, hook: Arc<dyn Observer<ToolResultEvent> + 'a>) -> Self {
        self.post_tool.push(hook);
        self.post_tool = order_observers(std::mem::take(&mut self.post_tool));
        self
    }

    /// 注册一个 `PreCompact` 观察器；重排规则与观察器构建器相同。
    pub fn with_pre_compact(mut self, hook: Arc<dyn Observer<CompactionEvent> + 'a>) -> Self {
        self.pre_compact.push(hook);
        self.pre_compact = order_observers(std::mem::take(&mut self.pre_compact));
        self
    }

    /// 注册一个 `PostCompact` 观察器。
    pub fn with_post_compact(mut self, hook: Arc<dyn Observer<CompactionEvent> + 'a>) -> Self {
        self.post_compact.push(hook);
        self.post_compact = order_observers(std::mem::take(&mut self.post_compact));
        self
    }

    /// 注册一个 `Stop` 观察器。
    pub fn with_stop(mut self, hook: Arc<dyn Observer<StopEvent> + 'a>) -> Self {
        self.stop.push(hook);
        self.stop = order_observers(std::mem::take(&mut self.stop));
        self
    }

    pub fn context(&self) -> &[Arc<dyn Interceptor<ContextPlan> + 'a>] {
        &self.context
    }

    pub fn pre_prompt(&self) -> &[Arc<dyn Interceptor<PromptSubmit> + 'a>] {
        &self.pre_prompt
    }

    pub fn pre_model(&self) -> &[Arc<dyn Interceptor<ModelCallEvent> + 'a>] {
        &self.pre_model
    }

    pub fn post_model(&self) -> &[Arc<dyn Observer<ModelCallEvent> + 'a>] {
        &self.post_model
    }

    pub fn pre_tool(&self) -> &[Arc<dyn Interceptor<ToolUseEvent> + 'a>] {
        &self.pre_tool
    }

    pub fn post_tool(&self) -> &[Arc<dyn Observer<ToolResultEvent> + 'a>] {
        &self.post_tool
    }

    pub fn pre_compact(&self) -> &[Arc<dyn Observer<CompactionEvent> + 'a>] {
        &self.pre_compact
    }

    pub fn post_compact(&self) -> &[Arc<dyn Observer<CompactionEvent> + 'a>] {
        &self.post_compact
    }

    pub fn stop(&self) -> &[Arc<dyn Observer<StopEvent> + 'a>] {
        &self.stop
    }

    /// 运行 `UserPromptSubmit` 链；拒绝时调用方以失败停止结束本次执行。
    pub async fn run_prompt_submit(
        &self,
        cx: &HookContext<'_>,
        event: PromptSubmit,
        log: &mut HookRunLog,
    ) -> Result<(), HookDenial> {
        run_interceptors(
            HookPoint::UserPromptSubmit,
            &self.pre_prompt,
            cx,
            event,
            log,
        )
        .await
        .map(|_| ())
    }

    /// 运行 `PreModelCall` 链；拒绝时不得调用供应商。
    pub async fn run_pre_model(
        &self,
        cx: &HookContext<'_>,
        event: ModelCallEvent,
        log: &mut HookRunLog,
    ) -> Result<(), HookDenial> {
        run_interceptors(HookPoint::PreModelCall, &self.pre_model, cx, event, log)
            .await
            .map(|_| ())
    }

    /// 运行 `PostModelCall` 观察器；失败只记录，不改变模型响应。
    pub async fn run_post_model(
        &self,
        cx: &HookContext<'_>,
        event: &ModelCallEvent,
        log: &mut HookRunLog,
    ) {
        run_observers(HookPoint::PostModelCall, &self.post_model, cx, event, log).await;
    }

    /// 运行 `ContextAssemble` 链；失败（含违反 append-only 或超出字节预算）保留上一个计划，
    /// 记录 `Failed` 后继续下一个 hook，最终返回已接受的最佳计划。
    pub async fn run_context_assemble(
        &self,
        cx: &HookContext<'_>,
        plan: ContextPlan,
        max_request_bytes: usize,
        log: &mut HookRunLog,
    ) -> ContextPlan {
        let dropped_segments = plan.dropped_segments;
        let checkpoint_applied = plan.checkpoint_applied;
        let mut plan = run_interceptors_fail_open(
            HookPoint::ContextAssemble,
            &self.context,
            cx,
            plan,
            log,
            |previous, candidate| {
                validate_context_append(previous, candidate)
                    .map_err(|error| HookDenial::new(error.code, error.message))?;
                let bytes = serde_json::to_vec(&candidate.request).map_err(|_| {
                    HookDenial::new(HOOK_INVALID_OUTPUT, "hook context is not serializable")
                })?;
                if bytes.len() > max_request_bytes {
                    return Err(HookDenial::new(
                        HOOK_INVALID_OUTPUT,
                        "hook context exceeds request budget",
                    ));
                }
                Ok(())
            },
        )
        .await;
        // 元数据由上下文管理器持有，hook 只决定追加的不可信段。
        plan.dropped_segments = dropped_segments;
        plan.checkpoint_applied = checkpoint_applied;
        plan.estimated_tokens = crate::tokens::estimate_request_tokens(&plan.request);
        plan
    }

    /// 运行 `PreToolUse` 链；拒绝时调用方把拒绝码映射为工具错误结果。
    pub async fn run_pre_tool(
        &self,
        cx: &HookContext<'_>,
        event: ToolUseEvent,
        log: &mut HookRunLog,
    ) -> Result<(), HookDenial> {
        run_interceptors(HookPoint::PreToolUse, &self.pre_tool, cx, event, log)
            .await
            .map(|_| ())
    }

    /// 运行 `PostToolUse` 观察器；任何失败只记录，不改变已提交结果。
    pub async fn run_post_tool(
        &self,
        cx: &HookContext<'_>,
        event: &ToolResultEvent,
        log: &mut HookRunLog,
    ) {
        run_observers(HookPoint::PostToolUse, &self.post_tool, cx, event, log).await;
    }

    /// 运行 `PreCompact` 观察器；失败只记录，不影响压缩流程。
    pub async fn run_pre_compact(
        &self,
        cx: &HookContext<'_>,
        event: &CompactionEvent,
        log: &mut HookRunLog,
    ) {
        run_observers(HookPoint::PreCompact, &self.pre_compact, cx, event, log).await;
    }

    /// 运行 `PostCompact` 观察器；失败只记录，不改变压缩结果。
    pub async fn run_post_compact(
        &self,
        cx: &HookContext<'_>,
        event: &CompactionEvent,
        log: &mut HookRunLog,
    ) {
        run_observers(HookPoint::PostCompact, &self.post_compact, cx, event, log).await;
    }

    /// 运行 `Stop` 观察器；在终态提交前读取最终事实，失败只记录，不改变停止结果。
    pub async fn run_stop(&self, cx: &HookContext<'_>, event: &StopEvent, log: &mut HookRunLog) {
        run_observers(HookPoint::Stop, &self.stop, cx, event, log).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_core::hook::{HookCancel, HookError, HookOutcome, HookSource};
    use agent_core::model::{ModelMessage, ModelRequest, ModelRole};
    use async_trait::async_trait;

    fn sample_plan() -> ContextPlan {
        ContextPlan {
            request: ModelRequest {
                messages: vec![
                    ModelMessage {
                        role: ModelRole::System,
                        text: "system".to_owned(),
                        tool_call_id: None,
                        tool_calls: Vec::new(),
                    },
                    ModelMessage {
                        role: ModelRole::User,
                        text: "hello".to_owned(),
                        tool_call_id: None,
                        tool_calls: Vec::new(),
                    },
                ],
                tools: Vec::new(),
                max_tokens: None,
            },
            dropped_segments: 2,
            estimated_tokens: 0,
            checkpoint_applied: true,
        }
    }

    struct TestCancel;

    #[async_trait]
    impl HookCancel for TestCancel {
        fn is_cancelled(&self) -> bool {
            false
        }

        async fn cancelled(&self) {
            std::future::pending::<()>().await;
        }
    }

    fn hook_cx<'a>(
        scope: &'a agent_core::conversation::ConversationScope,
        cancel: &'a TestCancel,
    ) -> HookContext<'a> {
        HookContext {
            scope,
            execution_id: ExecutionId::from(uuid::Uuid::from_u128(1)),
            now: chrono::DateTime::from_timestamp(1_800_000_000, 0).expect("valid time"),
            cancel,
        }
    }

    fn scope() -> agent_core::conversation::ConversationScope {
        agent_core::conversation::ConversationScope {
            agent_did: agent_core::identity::AgentDid::try_from("did:soma:agent:test".to_owned())
                .expect("valid did"),
            conversation_id: agent_core::identity::ConversationId::from(uuid::Uuid::from_u128(2)),
        }
    }

    enum ContextAction {
        Inject(String),
        MutateSystem,
        Fail,
    }

    struct ContextHook {
        name: &'static str,
        priority: i32,
        action: ContextAction,
    }

    #[async_trait]
    impl Interceptor<ContextPlan> for ContextHook {
        fn name(&self) -> &str {
            self.name
        }

        fn priority(&self) -> i32 {
            self.priority
        }

        async fn intercept(
            &self,
            _cx: &HookContext<'_>,
            mut input: ContextPlan,
        ) -> Result<ContextPlan, HookDenial> {
            match &self.action {
                ContextAction::Inject(text) => {
                    crate::context::insert_untrusted_context(&mut input, self.name, text)
                        .map_err(|error| HookDenial::new(error.code, error.message))?;
                    Ok(input)
                }
                ContextAction::MutateSystem => {
                    input.request.messages[0].text.push_str(" injected");
                    Ok(input)
                }
                ContextAction::Fail => Err(HookDenial::new("hook_failed", "injection failed")),
            }
        }
    }

    fn context_hook(
        name: &'static str,
        priority: i32,
        action: ContextAction,
    ) -> Arc<dyn Interceptor<ContextPlan>> {
        Arc::new(ContextHook {
            name,
            priority,
            action,
        })
    }

    struct NamedInterceptor {
        name: &'static str,
        priority: i32,
    }

    #[async_trait]
    impl Interceptor<ToolUseEvent> for NamedInterceptor {
        fn name(&self) -> &str {
            self.name
        }
        fn priority(&self) -> i32 {
            self.priority
        }
        async fn intercept(
            &self,
            _cx: &HookContext<'_>,
            input: ToolUseEvent,
        ) -> Result<ToolUseEvent, HookDenial> {
            Ok(input)
        }
    }

    struct NamedObserver {
        name: &'static str,
        priority: i32,
    }

    #[async_trait]
    impl Observer<ToolResultEvent> for NamedObserver {
        fn name(&self) -> &str {
            self.name
        }
        fn priority(&self) -> i32 {
            self.priority
        }
        fn source(&self) -> HookSource {
            HookSource::User
        }
        async fn observe(
            &self,
            _cx: &HookContext<'_>,
            _event: &ToolResultEvent,
        ) -> Result<(), HookError> {
            Ok(())
        }
    }

    #[test]
    fn builders_sort_by_priority_then_registration_order() {
        let hooks = Hooks::new()
            .with_pre_tool(Arc::new(NamedInterceptor {
                name: "default",
                priority: 0,
            }))
            .with_pre_tool(Arc::new(NamedInterceptor {
                name: "high",
                priority: -5,
            }))
            .with_pre_tool(Arc::new(NamedInterceptor {
                name: "same-priority",
                priority: 0,
            }))
            .with_post_tool(Arc::new(NamedObserver {
                name: "late",
                priority: 10,
            }))
            .with_post_tool(Arc::new(NamedObserver {
                name: "early",
                priority: -1,
            }));

        let pre: Vec<&str> = hooks.pre_tool().iter().map(|hook| hook.name()).collect();
        assert_eq!(pre, vec!["high", "default", "same-priority"]);
        let post: Vec<&str> = hooks.post_tool().iter().map(|hook| hook.name()).collect();
        assert_eq!(post, vec!["early", "late"]);
        assert_eq!(hooks.post_tool()[0].source(), HookSource::User);
    }

    #[test]
    fn default_hooks_register_no_chains() {
        let hooks = Hooks::default();
        assert!(hooks.context().is_empty());
        assert!(hooks.pre_prompt().is_empty());
        assert!(hooks.pre_model().is_empty());
        assert!(hooks.post_model().is_empty());
        assert!(hooks.pre_tool().is_empty());
        assert!(hooks.post_tool().is_empty());
        assert!(hooks.pre_compact().is_empty());
        assert!(hooks.post_compact().is_empty());
        assert!(hooks.stop().is_empty());
    }

    #[tokio::test]
    async fn context_assemble_orders_hooks_keeps_metadata_and_injects_before_conversation() {
        let hooks = Hooks::new()
            .with_context(context_hook(
                "late",
                5,
                ContextAction::Inject("late context".to_owned()),
            ))
            .with_context(context_hook(
                "early",
                -1,
                ContextAction::Inject("early context".to_owned()),
            ));
        let names: Vec<&str> = hooks.context().iter().map(|hook| hook.name()).collect();
        assert_eq!(names, vec!["early", "late"]);

        let scope = scope();
        let cancel = TestCancel;
        let cx = hook_cx(&scope, &cancel);
        let mut log = HookRunLog::default();
        let plan = hooks
            .run_context_assemble(&cx, sample_plan(), 64 * 1024, &mut log)
            .await;

        assert_eq!(plan.dropped_segments, 2);
        assert!(plan.checkpoint_applied);
        assert_eq!(plan.request.messages.len(), 4);
        assert_eq!(plan.request.messages[0].role, ModelRole::System);
        assert_eq!(plan.request.messages[0].text, "system");
        assert!(plan.request.messages[1]
            .text
            .starts_with("<hook-context source=\"early\">"));
        assert!(plan.request.messages[2]
            .text
            .starts_with("<hook-context source=\"late\">"));
        assert_eq!(plan.request.messages[3].text, "hello");
        assert_eq!(log.len(), 2);
        assert!(log
            .records()
            .iter()
            .all(|record| record.outcome == HookOutcome::Ok));
    }

    #[tokio::test]
    async fn context_assemble_is_fail_open_for_errors_mutation_and_budget() {
        let scope = scope();
        let cancel = TestCancel;
        let cx = hook_cx(&scope, &cancel);
        let original = sample_plan();
        let original_bytes = serde_json::to_vec(&original.request)
            .expect("serializable")
            .len();

        let hooks = Hooks::new()
            .with_context(context_hook("mutator", -2, ContextAction::MutateSystem))
            .with_context(context_hook("broken", -1, ContextAction::Fail))
            .with_context(context_hook(
                "healthy",
                0,
                ContextAction::Inject("kept context".to_owned()),
            ));
        let mut log = HookRunLog::default();
        let plan = hooks
            .run_context_assemble(&cx, original.clone(), original_bytes + 4096, &mut log)
            .await;
        assert_eq!(plan.request.messages.len(), 3);
        assert_eq!(plan.request.messages[0].text, "system");
        assert!(plan.request.messages[1]
            .text
            .starts_with("<hook-context source=\"healthy\">"));
        assert_eq!(plan.request.messages[2].text, "hello");
        let records = log.records();
        assert_eq!(records.len(), 3);
        assert_eq!(records[0].name, "mutator");
        assert_eq!(records[0].outcome, HookOutcome::Failed);
        assert_eq!(
            records[0].decision_code.as_deref(),
            Some(HOOK_INVALID_OUTPUT)
        );
        assert_eq!(records[1].name, "broken");
        assert_eq!(records[1].outcome, HookOutcome::Failed);
        assert_eq!(records[1].decision_code.as_deref(), Some("hook_failed"));
        assert_eq!(records[2].outcome, HookOutcome::Ok);

        let budget_hooks = Hooks::new().with_context(context_hook(
            "oversized",
            0,
            ContextAction::Inject("x".repeat(4096)),
        ));
        let mut log = HookRunLog::default();
        let plan = budget_hooks
            .run_context_assemble(&cx, original.clone(), original_bytes, &mut log)
            .await;
        assert_eq!(plan.request, original.request);
        assert_eq!(
            plan.estimated_tokens,
            crate::tokens::estimate_request_tokens(&original.request)
        );
        assert_eq!(log.len(), 1);
        assert_eq!(log.records()[0].outcome, HookOutcome::Failed);
        assert_eq!(
            log.records()[0].decision_code.as_deref(),
            Some(HOOK_INVALID_OUTPUT)
        );
    }
}
