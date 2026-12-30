//! 应用层 hook 注册表与生命周期点载荷。
//!
//! 每个 hook 点持有按 `(priority, 注册顺序)` 在注册期排序一次的列表；执行期不再重排。
//! 载荷是结构体而不是 map，字段增删会强制所有消费方一并更新。

use std::sync::Arc;

use agent_core::conversation::ToolOutcome;
use agent_core::hook::{
    order_interceptors, order_observers, run_interceptors, run_observers, HookContext, HookDenial,
    HookPoint, HookRunLog, Interceptor, Observer,
};
use agent_core::identity::ExecutionId;
use agent_core::model::{ModelStopReason, ModelUsage};
use serde_json::Value;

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

/// 挂载到 `AgentLoop` 的 hook 集合；`Default` 为空，即恒等行为。
#[derive(Default, Clone)]
pub struct Hooks {
    pre_prompt: Vec<Arc<dyn Interceptor<PromptSubmit>>>,
    pre_model: Vec<Arc<dyn Interceptor<ModelCallEvent>>>,
    post_model: Vec<Arc<dyn Observer<ModelCallEvent>>>,
    pre_tool: Vec<Arc<dyn Interceptor<ToolUseEvent>>>,
    post_tool: Vec<Arc<dyn Observer<ToolResultEvent>>>,
}

impl Hooks {
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册一个 `UserPromptSubmit` 拦截器。
    pub fn with_pre_prompt(mut self, hook: Arc<dyn Interceptor<PromptSubmit>>) -> Self {
        self.pre_prompt.push(hook);
        self.pre_prompt = order_interceptors(std::mem::take(&mut self.pre_prompt));
        self
    }

    /// 注册一个 `PreModelCall` 拦截器；对回合调用与压缩调用同样生效。
    pub fn with_pre_model(mut self, hook: Arc<dyn Interceptor<ModelCallEvent>>) -> Self {
        self.pre_model.push(hook);
        self.pre_model = order_interceptors(std::mem::take(&mut self.pre_model));
        self
    }

    /// 注册一个 `PostModelCall` 观察器。
    pub fn with_post_model(mut self, hook: Arc<dyn Observer<ModelCallEvent>>) -> Self {
        self.post_model.push(hook);
        self.post_model = order_observers(std::mem::take(&mut self.post_model));
        self
    }

    /// 注册一个 `PreToolUse` 拦截器；重排一次以维持 `(priority, 注册顺序)`。
    pub fn with_pre_tool(mut self, hook: Arc<dyn Interceptor<ToolUseEvent>>) -> Self {
        self.pre_tool.push(hook);
        self.pre_tool = order_interceptors(std::mem::take(&mut self.pre_tool));
        self
    }

    /// 注册一个 `PostToolUse` 观察器；重排规则与 `with_pre_tool` 相同。
    pub fn with_post_tool(mut self, hook: Arc<dyn Observer<ToolResultEvent>>) -> Self {
        self.post_tool.push(hook);
        self.post_tool = order_observers(std::mem::take(&mut self.post_tool));
        self
    }

    pub fn pre_prompt(&self) -> &[Arc<dyn Interceptor<PromptSubmit>>] {
        &self.pre_prompt
    }

    pub fn pre_model(&self) -> &[Arc<dyn Interceptor<ModelCallEvent>>] {
        &self.pre_model
    }

    pub fn post_model(&self) -> &[Arc<dyn Observer<ModelCallEvent>>] {
        &self.post_model
    }

    pub fn pre_tool(&self) -> &[Arc<dyn Interceptor<ToolUseEvent>>] {
        &self.pre_tool
    }

    pub fn post_tool(&self) -> &[Arc<dyn Observer<ToolResultEvent>>] {
        &self.post_tool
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_core::hook::{HookError, HookSource};
    use async_trait::async_trait;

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
        assert!(hooks.pre_prompt().is_empty());
        assert!(hooks.pre_model().is_empty());
        assert!(hooks.post_model().is_empty());
        assert!(hooks.pre_tool().is_empty());
        assert!(hooks.post_tool().is_empty());
    }
}
