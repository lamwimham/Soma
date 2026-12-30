//! Hook 契约与纯链执行器（Phase 1 内核）。
//!
//! 本模块只定义类型与纯函数，不包含注册表、适配器或 I/O；`agent-app` 负责在循环各阶段
//! 调用这里的有序执行器，`agent-host` 负责组装内置与用户 hook。
//!
//! 两类执行形状在类型系统上分离：
//! - [`Interceptor`] 可以改写值或拒绝（fail-closed），按 `(priority, 注册顺序)` 折叠。
//! - [`Observer`] 只读观察，失败被隔离为 `Failed` 记录，永不改变调用方结果。
//!
//! 零 hook 是恒等行为：空切片不产生任何 `HookRunRecord`，也不触碰传入的值。

use std::fmt;
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::conversation::ConversationScope;
use crate::identity::ExecutionId;

/// 稳定的 hook 错误码；跨 SDK、IPC 与审计边界作为结构化数据传递。
pub const HOOK_DENIED: &str = "hook_denied";
pub const HOOK_TIMEOUT: &str = "hook_timeout";
pub const HOOK_FAILED: &str = "hook_failed";
pub const HOOK_INVALID_OUTPUT: &str = "hook_invalid_output";
pub const HOOK_UNAVAILABLE: &str = "hook_unavailable";

/// 循环生命周期上的扩展点；名称作为兼容性契约的一部分，序列化为 `snake_case`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookPoint {
    UserPromptSubmit,
    ContextAssemble,
    PreModelCall,
    PostModelCall,
    PreToolUse,
    PostToolUse,
    PreCompact,
    PostCompact,
    Stop,
}

impl HookPoint {
    pub const ALL: [HookPoint; 9] = [
        HookPoint::UserPromptSubmit,
        HookPoint::ContextAssemble,
        HookPoint::PreModelCall,
        HookPoint::PostModelCall,
        HookPoint::PreToolUse,
        HookPoint::PostToolUse,
        HookPoint::PreCompact,
        HookPoint::PostCompact,
        HookPoint::Stop,
    ];

    /// 与 serde 序列化一致的稳定字符串，用于事件名、策略资源与审计字段。
    pub fn as_str(self) -> &'static str {
        match self {
            HookPoint::UserPromptSubmit => "user_prompt_submit",
            HookPoint::ContextAssemble => "context_assemble",
            HookPoint::PreModelCall => "pre_model_call",
            HookPoint::PostModelCall => "post_model_call",
            HookPoint::PreToolUse => "pre_tool_use",
            HookPoint::PostToolUse => "post_tool_use",
            HookPoint::PreCompact => "pre_compact",
            HookPoint::PostCompact => "post_compact",
            HookPoint::Stop => "stop",
        }
    }
}

impl fmt::Display for HookPoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// hook 来源；内置与用户/插件 hook 共用契约，只有信任与执行适配器不同。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookSource {
    Builtin,
    User,
    Plugin,
}

/// 一次 hook 运行的结果分类；`Skipped` 表示因取消未执行。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookOutcome {
    Ok,
    Denied,
    Failed,
    Skipped,
}

/// 取消端口；`Cancellation` 属于 `agent-app`，核心只依赖这个最小接口。
///
/// 执行器在每个 hook 前检查 [`HookCancel::is_cancelled`]；适配器等待子进程时使用
/// [`HookCancel::cancelled`] 与超时竞争。
#[async_trait]
pub trait HookCancel: Send + Sync {
    fn is_cancelled(&self) -> bool;
    async fn cancelled(&self);
}

/// 执行 hook 时的只读上下文。除作用域、执行 ID、时钟与取消端口外不暴露任何循环内部状态。
pub struct HookContext<'a> {
    pub scope: &'a ConversationScope,
    pub execution_id: ExecutionId,
    pub now: DateTime<Utc>,
    pub cancel: &'a dyn HookCancel,
}

/// 拦截器的拒绝结果：稳定错误码加仅用于工具错误/日志的文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookDenial {
    pub code: &'static str,
    pub message: String,
}

impl HookDenial {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// 观察器或上下文注入的错误结果；稳定错误码加诊断文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookError {
    pub code: &'static str,
    pub message: String,
}

impl HookError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for HookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for HookError {}

/// 可拦截并可改写/拒绝的 hook。`intercept` 按链顺序折叠 `input`。
#[async_trait]
pub trait Interceptor<T>: Send + Sync {
    fn name(&self) -> &str;
    fn priority(&self) -> i32 {
        0
    }
    /// 来源默认内置；用户与插件适配器在各自的包装器上覆盖。
    fn source(&self) -> HookSource {
        HookSource::Builtin
    }
    async fn intercept(&self, cx: &HookContext<'_>, input: T) -> Result<T, HookDenial>;
}

/// 只读观察者；错误被记录为 `Failed`，永不改变调用方结果。
#[async_trait]
pub trait Observer<T>: Send + Sync {
    fn name(&self) -> &str;
    fn priority(&self) -> i32 {
        0
    }
    fn source(&self) -> HookSource {
        HookSource::Builtin
    }
    async fn observe(&self, cx: &HookContext<'_>, event: &T) -> Result<(), HookError>;
}

/// 每次 hook 调用产生的一条可观察记录；`decision_code` 仅在拒绝或失败时存在。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookRunRecord {
    pub point: HookPoint,
    pub name: String,
    pub source: HookSource,
    #[serde(default)]
    pub duration_ms: u64,
    pub outcome: HookOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_code: Option<String>,
}

/// 一次执行（通常是单个 Turn）累计的 hook 运行记录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HookRunLog {
    records: Vec<HookRunRecord>,
}

impl HookRunLog {
    pub fn push(&mut self, record: HookRunRecord) {
        self.records.push(record);
    }

    pub fn records(&self) -> &[HookRunRecord] {
        &self.records
    }

    pub fn into_records(self) -> Vec<HookRunRecord> {
        self.records
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }
}

/// 按 `(priority, 注册顺序)` 在注册期排序一次；稳定排序保证同优先级保持注册顺序。
///
/// 返回的列表在执行期不再重排，顺序是确定性且可测试的。
/// 生命周期参数 `'a` 允许 `Hooks<'a>` 持有借用宿主端口的非 `'static` hook（如内置 memory hook）。
pub fn order_interceptors<'a, T>(
    hooks: impl IntoIterator<Item = Arc<dyn Interceptor<T> + 'a>>,
) -> Vec<Arc<dyn Interceptor<T> + 'a>> {
    let mut ordered: Vec<_> = hooks.into_iter().collect();
    ordered.sort_by_key(|hook| hook.priority());
    ordered
}

/// 观察器版本的注册期排序，语义与 [`order_interceptors`] 相同。
pub fn order_observers<'a, T>(
    hooks: impl IntoIterator<Item = Arc<dyn Observer<T> + 'a>>,
) -> Vec<Arc<dyn Observer<T> + 'a>> {
    let mut ordered: Vec<_> = hooks.into_iter().collect();
    ordered.sort_by_key(|hook| hook.priority());
    ordered
}

fn record_for(
    point: HookPoint,
    hook: (&str, HookSource),
    duration_ms: u64,
    outcome: HookOutcome,
    decision_code: Option<&str>,
) -> HookRunRecord {
    HookRunRecord {
        point,
        name: hook.0.to_owned(),
        source: hook.1,
        duration_ms,
        outcome,
        decision_code: decision_code.map(str::to_owned),
    }
}

/// 按链顺序折叠拦截器：每个 hook 的输出成为下一个的输入，首个 `Err` 立即短路。
///
/// 取消规则：每调用一个 hook 前检查 `cx.cancel.is_cancelled()`；一旦已取消，剩余 hook 全部
/// 记为 `Skipped` 并返回当前已折叠的值，不产生新错误码。
pub async fn run_interceptors<'a, T>(
    point: HookPoint,
    hooks: &[Arc<dyn Interceptor<T> + 'a>],
    cx: &HookContext<'_>,
    mut value: T,
    log: &mut HookRunLog,
) -> Result<T, HookDenial> {
    for (index, hook) in hooks.iter().enumerate() {
        if cx.cancel.is_cancelled() {
            for remaining in &hooks[index..] {
                log.push(record_for(
                    point,
                    (remaining.name(), remaining.source()),
                    0,
                    HookOutcome::Skipped,
                    None,
                ));
            }
            return Ok(value);
        }
        let started = Instant::now();
        match hook.intercept(cx, value).await {
            Ok(next) => {
                value = next;
                log.push(record_for(
                    point,
                    (hook.name(), hook.source()),
                    started.elapsed().as_millis() as u64,
                    HookOutcome::Ok,
                    None,
                ));
            }
            Err(denial) => {
                log.push(record_for(
                    point,
                    (hook.name(), hook.source()),
                    started.elapsed().as_millis() as u64,
                    HookOutcome::Denied,
                    Some(denial.code),
                ));
                return Err(denial);
            }
        }
    }
    Ok(value)
}

/// 依次调用全部观察器；任何失败都记录为 `Failed` 且不中断链，结果恒为 `()`。
pub async fn run_observers<'a, T>(
    point: HookPoint,
    hooks: &[Arc<dyn Observer<T> + 'a>],
    cx: &HookContext<'_>,
    event: &T,
    log: &mut HookRunLog,
) {
    for (index, hook) in hooks.iter().enumerate() {
        if cx.cancel.is_cancelled() {
            for remaining in &hooks[index..] {
                log.push(record_for(
                    point,
                    (remaining.name(), remaining.source()),
                    0,
                    HookOutcome::Skipped,
                    None,
                ));
            }
            return;
        }
        let started = Instant::now();
        match hook.observe(cx, event).await {
            Ok(()) => log.push(record_for(
                point,
                (hook.name(), hook.source()),
                started.elapsed().as_millis() as u64,
                HookOutcome::Ok,
                None,
            )),
            Err(error) => log.push(record_for(
                point,
                (hook.name(), hook.source()),
                started.elapsed().as_millis() as u64,
                HookOutcome::Failed,
                Some(error.code),
            )),
        }
    }
}

/// 按链顺序折叠拦截器，但任何失败都保留上一个已接受的值（fail-open），用于
/// `ContextAssemble` 这类 "注入失败不影响主流程" 的点。
///
/// - `T: Clone`：拦截器按值接收输入；失败时调用方仍保留上一个值，因此需要克隆传入 hook。
/// - 每个 hook 返回 `Ok(next)` 后先调用 `accept(&value, &next)` 校验候选值；校验返回
///   `Err(rejection)` 时丢弃 `next`，记录该 hook 为 `Failed`（错误码取 `rejection.code`），
///   继续执行下一个 hook。
/// - hook 返回 `Err(denial)` 时保留上一个值，记录 `Failed`（`denial.code`），继续下一个 hook。
/// - 取消语义与 [`run_interceptors`] 相同：剩余 hook 记为 `Skipped`，返回已接受的值。
pub async fn run_interceptors_fail_open<'a, T: Clone>(
    point: HookPoint,
    hooks: &[Arc<dyn Interceptor<T> + 'a>],
    cx: &HookContext<'_>,
    mut value: T,
    log: &mut HookRunLog,
    mut accept: impl FnMut(&T, &T) -> Result<(), HookDenial>,
) -> T {
    for (index, hook) in hooks.iter().enumerate() {
        if cx.cancel.is_cancelled() {
            for remaining in &hooks[index..] {
                log.push(record_for(
                    point,
                    (remaining.name(), remaining.source()),
                    0,
                    HookOutcome::Skipped,
                    None,
                ));
            }
            return value;
        }
        let started = Instant::now();
        let duration_ms = |started: Instant| started.elapsed().as_millis() as u64;
        match hook.intercept(cx, value.clone()).await {
            Ok(next) => match accept(&value, &next) {
                Ok(()) => {
                    value = next;
                    log.push(record_for(
                        point,
                        (hook.name(), hook.source()),
                        duration_ms(started),
                        HookOutcome::Ok,
                        None,
                    ));
                }
                Err(rejection) => log.push(record_for(
                    point,
                    (hook.name(), hook.source()),
                    duration_ms(started),
                    HookOutcome::Failed,
                    Some(rejection.code),
                )),
            },
            Err(denial) => log.push(record_for(
                point,
                (hook.name(), hook.source()),
                duration_ms(started),
                HookOutcome::Failed,
                Some(denial.code),
            )),
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{AgentDid, ConversationId};
    use std::future::Future;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Mutex;
    use std::task::{Context as TaskContext, Poll, Waker};

    /// 核心 crate 不依赖 tokio；测试里的 hook 都是立即就绪的 future，这里用无操作 waker 驱动。
    fn block_on<F: Future>(future: F) -> F::Output {
        let waker = Waker::noop();
        let mut task = TaskContext::from_waker(waker);
        let mut future = std::pin::pin!(future);
        loop {
            match future.as_mut().poll(&mut task) {
                Poll::Ready(value) => return value,
                Poll::Pending => std::thread::yield_now(),
            }
        }
    }

    struct TestCancel {
        cancelled: AtomicBool,
    }

    impl TestCancel {
        fn new() -> Self {
            Self {
                cancelled: AtomicBool::new(false),
            }
        }

        fn cancel(&self) {
            self.cancelled.store(true, Ordering::SeqCst);
        }
    }

    #[async_trait]
    impl HookCancel for TestCancel {
        fn is_cancelled(&self) -> bool {
            self.cancelled.load(Ordering::SeqCst)
        }

        async fn cancelled(&self) {
            std::future::pending::<()>().await;
        }
    }

    fn scope() -> ConversationScope {
        ConversationScope {
            agent_did: AgentDid::try_from("did:soma:agent:test".to_owned()).expect("valid did"),
            conversation_id: ConversationId::from(uuid::Uuid::from_u128(1)),
        }
    }

    fn execution_id() -> ExecutionId {
        ExecutionId::from(uuid::Uuid::from_u128(2))
    }

    fn hook_context<'a>(scope: &'a ConversationScope, cancel: &'a TestCancel) -> HookContext<'a> {
        HookContext {
            scope,
            execution_id: execution_id(),
            now: DateTime::<Utc>::from_timestamp(1_800_000_000, 0).expect("valid time"),
            cancel,
        }
    }

    struct AppendInterceptor {
        name: &'static str,
        suffix: &'static str,
        priority: i32,
        source: HookSource,
        calls: Arc<AtomicUsize>,
        order: Arc<Mutex<Vec<&'static str>>>,
    }

    #[async_trait]
    impl Interceptor<String> for AppendInterceptor {
        fn name(&self) -> &str {
            self.name
        }
        fn priority(&self) -> i32 {
            self.priority
        }
        fn source(&self) -> HookSource {
            self.source
        }
        async fn intercept(
            &self,
            _cx: &HookContext<'_>,
            mut input: String,
        ) -> Result<String, HookDenial> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.order.lock().expect("order lock").push(self.name);
            input.push_str(self.suffix);
            Ok(input)
        }
    }

    fn append(
        name: &'static str,
        suffix: &'static str,
        priority: i32,
        calls: &Arc<AtomicUsize>,
        order: &Arc<Mutex<Vec<&'static str>>>,
    ) -> Arc<dyn Interceptor<String>> {
        Arc::new(AppendInterceptor {
            name,
            suffix,
            priority,
            source: HookSource::Builtin,
            calls: Arc::clone(calls),
            order: Arc::clone(order),
        })
    }

    struct DenyInterceptor {
        name: &'static str,
        code: &'static str,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl Interceptor<String> for DenyInterceptor {
        fn name(&self) -> &str {
            self.name
        }
        async fn intercept(
            &self,
            _cx: &HookContext<'_>,
            _input: String,
        ) -> Result<String, HookDenial> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Err(HookDenial::new(self.code, "blocked by hook"))
        }
    }

    #[test]
    fn empty_chain_is_identity_for_both_runners() {
        block_on(async {
            let scope = scope();
            let cancel = TestCancel::new();
            let cx = hook_context(&scope, &cancel);
            let mut log = HookRunLog::default();

            let value = run_interceptors(
                HookPoint::PreToolUse,
                &[],
                &cx,
                "input".to_owned(),
                &mut log,
            )
            .await
            .expect("empty chain passes");
            assert_eq!(value, "input");
            assert!(log.is_empty());

            run_observers(HookPoint::PostToolUse, &[], &cx, &"event", &mut log).await;
            assert!(log.is_empty());
            assert!(log.into_records().is_empty());
        });
    }

    #[test]
    fn ordering_is_by_priority_then_registration_order() {
        let calls = Arc::new(AtomicUsize::new(0));
        let order = Arc::new(Mutex::new(Vec::new()));
        let hooks = vec![
            append("first", "", 0, &calls, &order),
            append("urgent", "", -10, &calls, &order),
            append("second", "", 0, &calls, &order),
            append("late", "", 5, &calls, &order),
        ];
        let ordered = order_interceptors(hooks);
        let names: Vec<&str> = ordered.iter().map(|hook| hook.name()).collect();
        assert_eq!(names, vec!["urgent", "first", "second", "late"]);
    }

    #[test]
    fn interceptors_fold_values_in_order() {
        block_on(async {
            let calls = Arc::new(AtomicUsize::new(0));
            let order = Arc::new(Mutex::new(Vec::new()));
            let hooks = order_interceptors([
                append("a", "-a", 0, &calls, &order),
                append("b", "-b", -1, &calls, &order),
            ]);
            let scope = scope();
            let cancel = TestCancel::new();
            let cx = hook_context(&scope, &cancel);
            let mut log = HookRunLog::default();

            let value = run_interceptors(
                HookPoint::PreModelCall,
                &hooks,
                &cx,
                "x".to_owned(),
                &mut log,
            )
            .await
            .expect("chain passes");
            assert_eq!(value, "x-b-a");
            assert_eq!(*order.lock().expect("order lock"), vec!["b", "a"]);
            let records = log.records();
            assert_eq!(records.len(), 2);
            assert_eq!(records[0].name, "b");
            assert_eq!(records[0].point, HookPoint::PreModelCall);
            assert_eq!(records[0].outcome, HookOutcome::Ok);
            assert!(records[0].decision_code.is_none());
        });
    }

    #[test]
    fn denial_short_circuits_and_skips_later_hooks() {
        block_on(async {
            let calls = Arc::new(AtomicUsize::new(0));
            let order = Arc::new(Mutex::new(Vec::new()));
            let denied_calls = Arc::new(AtomicUsize::new(0));
            let hooks: Vec<Arc<dyn Interceptor<String>>> = vec![
                append("before", "-x", 0, &calls, &order),
                Arc::new(DenyInterceptor {
                    name: "guard",
                    code: HOOK_DENIED,
                    calls: Arc::clone(&denied_calls),
                }),
                append("after", "-y", 0, &calls, &order),
            ];
            let scope = scope();
            let cancel = TestCancel::new();
            let cx = hook_context(&scope, &cancel);
            let mut log = HookRunLog::default();

            let denial = run_interceptors(
                HookPoint::UserPromptSubmit,
                &hooks,
                &cx,
                "x".to_owned(),
                &mut log,
            )
            .await
            .expect_err("denied");
            assert_eq!(denial.code, HOOK_DENIED);
            assert_eq!(denial.message, "blocked by hook");
            assert_eq!(*order.lock().expect("order lock"), vec!["before"]);
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            assert_eq!(denied_calls.load(Ordering::SeqCst), 1);
            let records = log.records();
            assert_eq!(records.len(), 2);
            assert_eq!(records[0].outcome, HookOutcome::Ok);
            assert_eq!(records[1].name, "guard");
            assert_eq!(records[1].outcome, HookOutcome::Denied);
            assert_eq!(records[1].decision_code.as_deref(), Some(HOOK_DENIED));
        });
    }

    struct RecordingObserver {
        name: &'static str,
        fail: Option<&'static str>,
        source: HookSource,
        seen: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl Observer<String> for RecordingObserver {
        fn name(&self) -> &str {
            self.name
        }
        fn source(&self) -> HookSource {
            self.source
        }
        async fn observe(&self, _cx: &HookContext<'_>, event: &String) -> Result<(), HookError> {
            self.seen.lock().expect("seen lock").push(event.clone());
            match self.fail {
                Some(code) => Err(HookError::new(code, "observer failed")),
                None => Ok(()),
            }
        }
    }

    #[test]
    fn observer_failure_is_isolated_from_other_observers() {
        block_on(async {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let hooks: Vec<Arc<dyn Observer<String>>> = vec![
                Arc::new(RecordingObserver {
                    name: "broken",
                    fail: Some(HOOK_FAILED),
                    source: HookSource::User,
                    seen: Arc::clone(&seen),
                }),
                Arc::new(RecordingObserver {
                    name: "healthy",
                    fail: None,
                    source: HookSource::Plugin,
                    seen: Arc::clone(&seen),
                }),
            ];
            let scope = scope();
            let cancel = TestCancel::new();
            let cx = hook_context(&scope, &cancel);
            let mut log = HookRunLog::default();

            run_observers(
                HookPoint::PostToolUse,
                &hooks,
                &cx,
                &"event".to_owned(),
                &mut log,
            )
            .await;
            assert_eq!(seen.lock().expect("seen lock").len(), 2);
            let records = log.records();
            assert_eq!(records.len(), 2);
            assert_eq!(records[0].name, "broken");
            assert_eq!(records[0].source, HookSource::User);
            assert_eq!(records[0].outcome, HookOutcome::Failed);
            assert_eq!(records[0].decision_code.as_deref(), Some(HOOK_FAILED));
            assert_eq!(records[1].name, "healthy");
            assert_eq!(records[1].source, HookSource::Plugin);
            assert_eq!(records[1].outcome, HookOutcome::Ok);
        });
    }

    struct CancelAfterInterceptor {
        cancel: Arc<TestCancel>,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl Interceptor<String> for CancelAfterInterceptor {
        fn name(&self) -> &str {
            "cancel"
        }
        async fn intercept(
            &self,
            _cx: &HookContext<'_>,
            input: String,
        ) -> Result<String, HookDenial> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.cancel.cancel();
            Ok(input)
        }
    }

    #[test]
    fn cancellation_before_first_hook_records_all_skipped() {
        block_on(async {
            let calls = Arc::new(AtomicUsize::new(0));
            let order = Arc::new(Mutex::new(Vec::new()));
            let hooks = vec![
                append("a", "", 0, &calls, &order),
                append("b", "", 0, &calls, &order),
            ];
            let scope = scope();
            let cancel = TestCancel::new();
            cancel.cancel();
            let cx = hook_context(&scope, &cancel);
            let mut log = HookRunLog::default();

            let value = run_interceptors(HookPoint::Stop, &hooks, &cx, "kept".to_owned(), &mut log)
                .await
                .expect("cancelled chain returns folded value");
            assert_eq!(value, "kept");
            assert_eq!(calls.load(Ordering::SeqCst), 0);
            let records = log.records();
            assert_eq!(records.len(), 2);
            assert!(records.iter().all(|r| r.outcome == HookOutcome::Skipped));
            assert!(records.iter().all(|r| r.duration_ms == 0));
        });
    }

    #[test]
    fn cancellation_between_hooks_returns_value_folded_so_far() {
        block_on(async {
            let scope = scope();
            let cancel = Arc::new(TestCancel::new());
            let cancel_calls = Arc::new(AtomicUsize::new(0));
            let calls = Arc::new(AtomicUsize::new(0));
            let order = Arc::new(Mutex::new(Vec::new()));
            let hooks: Vec<Arc<dyn Interceptor<String>>> = vec![
                Arc::new(CancelAfterInterceptor {
                    cancel: Arc::clone(&cancel),
                    calls: Arc::clone(&cancel_calls),
                }),
                append("later", "-z", 0, &calls, &order),
            ];
            let cx = hook_context(&scope, &cancel);
            let mut log = HookRunLog::default();

            let value =
                run_interceptors(HookPoint::PreToolUse, &hooks, &cx, "x".to_owned(), &mut log)
                    .await
                    .expect("folded value returned");
            assert_eq!(value, "x");
            assert_eq!(cancel_calls.load(Ordering::SeqCst), 1);
            assert_eq!(calls.load(Ordering::SeqCst), 0);
            let records = log.records();
            assert_eq!(records.len(), 2);
            assert_eq!(records[0].outcome, HookOutcome::Ok);
            assert_eq!(records[1].name, "later");
            assert_eq!(records[1].outcome, HookOutcome::Skipped);
        });
    }

    #[test]
    fn fail_open_keeps_previous_value_and_continues_after_hook_failure() {
        block_on(async {
            let calls = Arc::new(AtomicUsize::new(0));
            let order = Arc::new(Mutex::new(Vec::new()));
            let denied_calls = Arc::new(AtomicUsize::new(0));
            let hooks: Vec<Arc<dyn Interceptor<String>>> = vec![
                append("first", "-a", 0, &calls, &order),
                Arc::new(DenyInterceptor {
                    name: "broken",
                    code: HOOK_FAILED,
                    calls: Arc::clone(&denied_calls),
                }),
                append("last", "-b", 0, &calls, &order),
            ];
            let scope = scope();
            let cancel = TestCancel::new();
            let cx = hook_context(&scope, &cancel);
            let mut log = HookRunLog::default();

            let value = run_interceptors_fail_open(
                HookPoint::ContextAssemble,
                &hooks,
                &cx,
                "x".to_owned(),
                &mut log,
                |_, _| Ok(()),
            )
            .await;
            assert_eq!(value, "x-a-b");
            let records = log.records();
            assert_eq!(records.len(), 3);
            assert_eq!(records[0].outcome, HookOutcome::Ok);
            assert_eq!(records[1].name, "broken");
            assert_eq!(records[1].outcome, HookOutcome::Failed);
            assert_eq!(records[1].decision_code.as_deref(), Some(HOOK_FAILED));
            assert_eq!(records[2].name, "last");
            assert_eq!(records[2].outcome, HookOutcome::Ok);
        });
    }

    #[test]
    fn fail_open_guard_rejection_rolls_back_candidate_and_records_failed() {
        block_on(async {
            let calls = Arc::new(AtomicUsize::new(0));
            let order = Arc::new(Mutex::new(Vec::new()));
            let hooks = order_interceptors([
                append("overflow", "-bad", 0, &calls, &order),
                append("healthy", "-ok", 0, &calls, &order),
            ]);
            let scope = scope();
            let cancel = TestCancel::new();
            let cx = hook_context(&scope, &cancel);
            let mut log = HookRunLog::default();

            let value = run_interceptors_fail_open(
                HookPoint::ContextAssemble,
                &hooks,
                &cx,
                "x".to_owned(),
                &mut log,
                |_previous, candidate| {
                    if candidate.contains("bad") {
                        Err(HookDenial::new(HOOK_INVALID_OUTPUT, "rejected by guard"))
                    } else {
                        Ok(())
                    }
                },
            )
            .await;
            assert_eq!(value, "x-ok");
            let records = log.records();
            assert_eq!(records.len(), 2);
            assert_eq!(records[0].name, "overflow");
            assert_eq!(records[0].outcome, HookOutcome::Failed);
            assert_eq!(
                records[0].decision_code.as_deref(),
                Some(HOOK_INVALID_OUTPUT)
            );
            assert_eq!(records[1].name, "healthy");
            assert_eq!(records[1].outcome, HookOutcome::Ok);
        });
    }

    #[test]
    fn cancelled_observers_are_recorded_as_skipped_without_failure() {
        block_on(async {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let hooks: Vec<Arc<dyn Observer<String>>> = vec![Arc::new(RecordingObserver {
                name: "after-cancel",
                fail: None,
                source: HookSource::Builtin,
                seen: Arc::clone(&seen),
            })];
            let scope = scope();
            let cancel = TestCancel::new();
            cancel.cancel();
            let cx = hook_context(&scope, &cancel);
            let mut log = HookRunLog::default();

            run_observers(
                HookPoint::PostCompact,
                &hooks,
                &cx,
                &"event".to_owned(),
                &mut log,
            )
            .await;
            assert!(seen.lock().expect("seen lock").is_empty());
            assert_eq!(log.records().len(), 1);
            assert_eq!(log.records()[0].outcome, HookOutcome::Skipped);
        });
    }

    #[test]
    fn run_records_map_fields_and_include_duration() {
        let record = HookRunRecord {
            point: HookPoint::PreCompact,
            name: "audit".to_owned(),
            source: HookSource::Builtin,
            duration_ms: 12,
            outcome: HookOutcome::Ok,
            decision_code: None,
        };
        let json = serde_json::to_value(&record).expect("serialize");
        assert_eq!(json["point"], "pre_compact");
        assert_eq!(json["name"], "audit");
        assert_eq!(json["source"], "builtin");
        assert_eq!(json["duration_ms"], 12);
        assert_eq!(json["outcome"], "ok");
        assert!(json.get("decision_code").is_none());
        assert!(std::mem::size_of::<HookRunRecord>() > 0);
    }

    #[test]
    fn nine_hook_points_use_stable_snake_case_names() {
        let expected = [
            "user_prompt_submit",
            "context_assemble",
            "pre_model_call",
            "post_model_call",
            "pre_tool_use",
            "post_tool_use",
            "pre_compact",
            "post_compact",
            "stop",
        ];
        let points: Vec<String> = HookPoint::ALL
            .iter()
            .map(|point| serde_json::to_value(point).expect("serialize"))
            .map(|value| value.as_str().expect("string").to_owned())
            .collect();
        assert_eq!(points, expected);
        for (point, name) in HookPoint::ALL.iter().zip(expected.iter()) {
            assert_eq!(point.as_str(), *name);
            let parsed: HookPoint = serde_json::from_value(serde_json::json!(name)).expect("parse");
            assert_eq!(parsed, *point);
        }
    }
}
