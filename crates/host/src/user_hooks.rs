//! 用户 hook 的宿主适配：把已加载并通过信任门的命令 hook 包成统一注册表的拦截器/观察器。
//!
//! 每次运行都是一次策略动作（`hook.run`，资源为事件名 + 处理器种类）：先授权后启动进程，
//! 授权与运行结果都写入 `hook_outcome` 审计；载荷只投影文档约定的字段，拒绝理由有界。
//! 用户 hook 只可拒绝或放行，永远返回原值，因此不能改写工具参数或审批事实。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agent_app::authorization::AuthorizationError;
use agent_app::hooks::{Hooks, PromptSubmit, StopEvent, ToolResultEvent, ToolUseEvent};
use agent_core::audit::{
    AuditCode, AuditCorrelation, AuditEventBody, AuditEventDraft, AuditHookHandlerKind, AuditSink,
    AuditSubject,
};
use agent_core::conversation::ToolOutcome;
use agent_core::hook::{
    HookContext, HookDenial, HookError, HookOutcome, HookSource, Interceptor, Observer,
    HOOK_DENIED, HOOK_FAILED, HOOK_UNAVAILABLE,
};
use agent_core::identity::{AgentDid, DeviceId, TaskId, UserId};
use agent_core::security::grants::GrantStore;
use agent_core::security::policy::LocalPolicy;
use agent_core::security::{
    ActionContext, ActionDestination, ActionFacts, ActionId, ActionProposal, ActionResource,
    ActionTarget, DataScope, HttpsEndpoint, PermissionMode, PreparedAction,
};
use agent_infra::hooks::{CommandHandler, HandlerDecision, HttpHandler};
use async_trait::async_trait;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::hook_config::{HookEvent, HookHandler, HookLayer, SkippedHook, UserHookConfig};
use crate::{authorize_action, ActionApprover, HostError};

/// 用户 hook 的策略动作标识。
pub(crate) const HOOK_RUN_ACTION: &str = "hook.run";
/// 用户 hook 在链中的优先级：保证内置 hook（默认 0）先于用户 hook 执行。
pub(crate) const USER_HOOK_PRIORITY: i32 = 100;
/// 插件 hook 在链中的优先级：内置 → 用户 → 插件，与配置来源顺序一致。
pub(crate) const PLUGIN_HOOK_PRIORITY: i32 = 200;
/// 成功运行写入审计的稳定结果码。
const HOOK_OK_CODE: &str = "ok";

/// 每回合固定一次的宿主上下文：策略、审计、授权、工作区与权限模式快照。
pub(crate) struct UserHookRuntime<'a> {
    policy: &'a LocalPolicy,
    audit: &'a dyn AuditSink,
    grants: &'a dyn GrantStore,
    approver: &'a dyn ActionApprover,
    owner: UserId,
    agent_did: AgentDid,
    device: DeviceId,
    request_id: Uuid,
    workspace: Option<PathBuf>,
    permission_mode: PermissionMode,
}

impl<'a> UserHookRuntime<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        policy: &'a LocalPolicy,
        audit: &'a dyn AuditSink,
        grants: &'a dyn GrantStore,
        approver: &'a dyn ActionApprover,
        owner: UserId,
        agent_did: AgentDid,
        device: DeviceId,
        request_id: Uuid,
        workspace: Option<PathBuf>,
        permission_mode: PermissionMode,
    ) -> Self {
        Self {
            policy,
            audit,
            grants,
            approver,
            owner,
            agent_did,
            device,
            request_id,
            workspace,
            permission_mode,
        }
    }
}

/// 把配置里的用户 hook 注册进链；同一事件的多个 hook 保持配置顺序。
pub(crate) fn register<'a>(
    hooks: Hooks<'a>,
    runtime: Arc<UserHookRuntime<'a>>,
    configs: &[UserHookConfig],
) -> Hooks<'a> {
    let mut hooks = hooks;
    let mut ordinals = [0usize; 4];
    for config in configs {
        let slot = &mut ordinals[config.event.index()];
        *slot += 1;
        let name = config
            .name
            .clone()
            .unwrap_or_else(|| format!("{}-{}", config.event.hook_point().as_str(), *slot));
        let hook = UserHook::new(config.clone(), name, Arc::clone(&runtime));
        hooks = match config.event {
            HookEvent::UserPromptSubmit => hooks.with_pre_prompt(Arc::new(PromptSubmitHook(hook))),
            HookEvent::PreToolUse => hooks.with_pre_tool(Arc::new(PreToolHook(hook))),
            HookEvent::PostToolUse => hooks.with_post_tool(Arc::new(PostToolHook(hook))),
            HookEvent::Stop => hooks.with_stop(Arc::new(StopHook(hook))),
        };
    }
    hooks
}

/// 为信任门或能力门跳过的 hook 各写一条 `Skipped` 审计记录（耗时 0，不发起任何运行）。
pub(crate) fn record_skipped(
    audit: &dyn AuditSink,
    subject: &AuditSubject,
    correlation: &AuditCorrelation,
    skipped: &[SkippedHook],
) -> Result<(), HostError> {
    for skip in skipped {
        let code = AuditCode::new(skip.code)
            .map_err(|_| HostError::Audit(agent_core::audit::AuditStoreError::InvalidEvent))?;
        let draft = AuditEventDraft {
            subject: subject.clone(),
            correlation: correlation.clone(),
            body: AuditEventBody::HookOutcome {
                event: skip.event.hook_point(),
                handler: skip.handler,
                outcome: HookOutcome::Skipped,
                code,
                duration_ms: 0,
                destination: None,
            },
        };
        audit.append(draft)?;
    }
    Ok(())
}

struct UserHook<'a> {
    config: UserHookConfig,
    name: String,
    runtime: Arc<UserHookRuntime<'a>>,
}

impl<'a> UserHook<'a> {
    fn new(config: UserHookConfig, name: String, runtime: Arc<UserHookRuntime<'a>>) -> Self {
        Self {
            config,
            name,
            runtime,
        }
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn handler_kind(&self) -> AuditHookHandlerKind {
        self.config.handler.kind()
    }

    /// 命令处理器绑定本地动作；http 处理器绑定配置声明的 HTTPS 端点。
    fn destination(&self) -> Result<ActionDestination, &'static str> {
        match &self.config.handler {
            HookHandler::Command { .. } => Ok(ActionDestination::Local),
            HookHandler::Http { endpoint } => HttpsEndpoint::try_from(endpoint.as_str())
                .map(ActionDestination::Https)
                .map_err(|_| "invalid hook endpoint"),
        }
    }

    /// 运行记录与链序中的来源和优先级由配置层决定；插件层保留 `Plugin` 来源。
    fn source(&self) -> HookSource {
        match self.config.layer {
            HookLayer::Plugin => HookSource::Plugin,
            HookLayer::User | HookLayer::Project | HookLayer::Local => HookSource::User,
        }
    }

    fn priority(&self) -> i32 {
        match self.config.layer {
            HookLayer::Plugin => PLUGIN_HOOK_PRIORITY,
            HookLayer::User | HookLayer::Project | HookLayer::Local => USER_HOOK_PRIORITY,
        }
    }

    /// 按工具名通配过滤；仅工具事件使用匹配器，其它事件忽略匹配器。
    fn matches_tool(&self, tool_name: &str) -> bool {
        match &self.config.matcher {
            None => true,
            Some(pattern) => wildcard_match(pattern, tool_name),
        }
    }

    /// 构造事件载荷：公共字段加各事件约定的投影字段，绝不包含完整历史、系统提示或凭证。
    fn payload(&self, cx: &HookContext<'_>, event: HookEvent, fields: Map<String, Value>) -> Value {
        let mut map = Map::new();
        map.insert("hook_event_name".to_owned(), json!(event.as_str()));
        map.insert(
            "session_id".to_owned(),
            json!(Uuid::from(cx.scope.conversation_id).to_string()),
        );
        if let Some(workspace) = &self.runtime.workspace {
            map.insert("cwd".to_owned(), json!(workspace.to_string_lossy()));
        }
        map.extend(fields);
        Value::Object(map)
    }

    /// 先授权（`hook.run`，L2 经现有审批与 grant 路径）再运行处理器，最后写 `hook_outcome` 审计。
    async fn run(
        &self,
        cx: &HookContext<'_>,
        event: HookEvent,
        payload: Value,
    ) -> Result<(), HookDenial> {
        let started = Instant::now();
        let action = self
            .prepare_action(event)
            .map_err(|message| HookDenial::new(HOOK_FAILED, message))?;
        let (outcome, code, denial) = match authorize_action(
            self.runtime.policy,
            self.runtime.audit,
            self.runtime.grants,
            self.runtime.approver,
            &action,
            None,
            true,
        )
        .await
        {
            Ok(_) => self.run_handler(cx, &payload).await,
            Err(
                AuthorizationError::Denied
                | AuthorizationError::Expired
                | AuthorizationError::Revoked,
            ) => (
                HookOutcome::Denied,
                HOOK_DENIED,
                Some(HookDenial::new(HOOK_DENIED, "hook was denied by policy")),
            ),
            Err(AuthorizationError::Unavailable) => (
                HookOutcome::Failed,
                HOOK_FAILED,
                Some(HookDenial::new(
                    HOOK_FAILED,
                    "hook policy evaluation is unavailable",
                )),
            ),
        };
        let duration_ms = started.elapsed().as_millis() as u64;
        // 审计失败时阻断点按失败处理：不允许未经审计的放行。
        if self
            .record_audit(&action, event, outcome, code, duration_ms)
            .is_err()
        {
            return Err(HookDenial::new(HOOK_FAILED, "hook audit is unavailable"));
        }
        match denial {
            Some(denial) => Err(denial),
            None => Ok(()),
        }
    }

    async fn run_handler(
        &self,
        cx: &HookContext<'_>,
        payload: &Value,
    ) -> (HookOutcome, &'static str, Option<HookDenial>) {
        let timeout = Duration::from_millis(self.config.timeout_ms);
        let output = match &self.config.handler {
            HookHandler::Command { command, args } => {
                let workspace = match &self.runtime.workspace {
                    Some(workspace) => workspace.clone(),
                    None => {
                        return (
                            HookOutcome::Failed,
                            HOOK_UNAVAILABLE,
                            Some(HookDenial::new(
                                HOOK_UNAVAILABLE,
                                "hook workspace is unavailable",
                            )),
                        )
                    }
                };
                CommandHandler::new(
                    command.clone(),
                    args.clone(),
                    timeout,
                    workspace,
                    self.runtime.permission_mode,
                )
                .run(cx, payload)
                .await
            }
            HookHandler::Http { endpoint } => {
                HttpHandler::new(endpoint.clone(), timeout)
                    .run(cx, payload)
                    .await
            }
        };
        match output {
            Ok(output) => match output.decision {
                HandlerDecision::Allow => (HookOutcome::Ok, HOOK_OK_CODE, None),
                HandlerDecision::Deny { reason } => (
                    HookOutcome::Denied,
                    HOOK_DENIED,
                    Some(HookDenial::new(
                        HOOK_DENIED,
                        reason.unwrap_or_else(|| "hook denied the action".to_owned()),
                    )),
                ),
            },
            Err(error) => (
                HookOutcome::Failed,
                error.code,
                Some(HookDenial::new(error.code, error.message)),
            ),
        }
    }

    fn prepare_action(&self, event: HookEvent) -> Result<PreparedAction, &'static str> {
        let policy_revision = self
            .runtime
            .policy
            .revision()
            .ok_or("hook policy is unavailable")?;
        let action_id =
            ActionId::try_from(HOOK_RUN_ACTION.to_owned()).map_err(|_| "invalid hook action")?;
        let kind = self.handler_kind();
        let destination = self.destination()?;
        let resource = ActionResource::new(
            self.runtime.agent_did.clone(),
            format!("{}/{}", event.hook_point().as_str(), kind.as_str()),
        )
        .map_err(|_| "invalid hook action resource")?;
        let facts = ActionFacts {
            action_id: action_id.clone(),
            context: ActionContext {
                owner: self.runtime.owner,
                agent_did: self.runtime.agent_did.clone(),
                device: self.runtime.device,
                task: TaskId::from(Uuid::now_v7()),
                request_id: self.runtime.request_id,
                attempt_id: Uuid::now_v7(),
            },
            target: ActionTarget {
                resource,
                data_scope: DataScope::AgentPrivate,
                destination,
                plugin: None,
            },
            policy_revision,
        };
        let proposal: ActionProposal =
            serde_json::from_value(json!({ "action_id": HOOK_RUN_ACTION }))
                .map_err(|_| "invalid hook action proposal")?;
        let parameters = json!({
            "event": event.hook_point().as_str(),
            "handler": kind.as_str(),
            "name": self.name,
        });
        agent_app::security::prepare_action(proposal, facts, parameters)
            .map_err(|_| "hook action could not be prepared")
    }

    fn record_audit(
        &self,
        action: &PreparedAction,
        event: HookEvent,
        outcome: HookOutcome,
        code: &str,
        duration_ms: u64,
    ) -> Result<(), agent_core::audit::AuditStoreError> {
        let code =
            AuditCode::new(code).map_err(|_| agent_core::audit::AuditStoreError::InvalidEvent)?;
        let destination = match &self.config.handler {
            HookHandler::Command { .. } => None,
            HookHandler::Http { endpoint } => Some(endpoint.clone()),
        };
        let draft = AuditEventDraft {
            subject: AuditSubject::for_action(action),
            correlation: AuditCorrelation::for_action(action),
            body: AuditEventBody::HookOutcome {
                event: event.hook_point(),
                handler: self.handler_kind(),
                outcome,
                code,
                duration_ms,
                destination,
            },
        };
        self.runtime.audit.append(draft).map(|_| ())
    }
}

/// 单段通配符匹配：`*` 匹配任意长度字符序列，`?` 匹配单个字符，其余字符按字面比较。
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut mark = 0usize;
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            mark = t;
            p += 1;
        } else if let Some(star_at) = star {
            p = star_at + 1;
            mark += 1;
            t = mark;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

/// `UserPromptSubmit` 投影：只带用户提交的纯文本。
fn prompt_fields(input: &PromptSubmit) -> Map<String, Value> {
    let mut fields = Map::new();
    if let Some(prompt) = &input.prompt {
        fields.insert("prompt".to_owned(), json!(prompt));
    }
    fields
}

/// `PreToolUse` 投影：工具名与参数。
fn pre_tool_fields(input: &ToolUseEvent) -> Map<String, Value> {
    let mut fields = Map::new();
    fields.insert("tool_name".to_owned(), json!(input.tool_name));
    fields.insert("arguments".to_owned(), input.arguments.clone());
    fields
}

/// `PostToolUse` 投影：工具名与有界结果分类，不携带工具输出正文。
fn post_tool_fields(event: &ToolResultEvent) -> Map<String, Value> {
    let mut fields = Map::new();
    fields.insert("tool_name".to_owned(), json!(event.call.tool_name));
    match &event.outcome {
        ToolOutcome::Result { .. } => {
            fields.insert("outcome".to_owned(), json!("ok"));
        }
        ToolOutcome::Error { code } => {
            fields.insert("outcome".to_owned(), json!("error"));
            fields.insert("error_code".to_owned(), json!(code));
        }
    }
    fields
}

/// `Stop` 投影：停止原因与回合统计。
fn stop_fields(event: &StopEvent) -> Map<String, Value> {
    let mut fields = Map::new();
    fields.insert("reason".to_owned(), json!(event.reason));
    fields.insert("model_rounds".to_owned(), json!(event.model_rounds));
    fields.insert("tool_calls".to_owned(), json!(event.tool_calls));
    fields
}

struct PromptSubmitHook<'a>(UserHook<'a>);

#[async_trait]
impl Interceptor<PromptSubmit> for PromptSubmitHook<'_> {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn priority(&self) -> i32 {
        self.0.priority()
    }

    fn source(&self) -> HookSource {
        self.0.source()
    }

    async fn intercept(
        &self,
        cx: &HookContext<'_>,
        input: PromptSubmit,
    ) -> Result<PromptSubmit, HookDenial> {
        let payload = self
            .0
            .payload(cx, HookEvent::UserPromptSubmit, prompt_fields(&input));
        self.0.run(cx, HookEvent::UserPromptSubmit, payload).await?;
        Ok(input)
    }
}

struct PreToolHook<'a>(UserHook<'a>);

#[async_trait]
impl Interceptor<ToolUseEvent> for PreToolHook<'_> {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn priority(&self) -> i32 {
        self.0.priority()
    }

    fn source(&self) -> HookSource {
        self.0.source()
    }

    async fn intercept(
        &self,
        cx: &HookContext<'_>,
        input: ToolUseEvent,
    ) -> Result<ToolUseEvent, HookDenial> {
        if !self.0.matches_tool(&input.tool_name) {
            return Ok(input);
        }
        let payload = self
            .0
            .payload(cx, HookEvent::PreToolUse, pre_tool_fields(&input));
        self.0.run(cx, HookEvent::PreToolUse, payload).await?;
        Ok(input)
    }
}

struct PostToolHook<'a>(UserHook<'a>);

#[async_trait]
impl Observer<ToolResultEvent> for PostToolHook<'_> {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn priority(&self) -> i32 {
        self.0.priority()
    }

    fn source(&self) -> HookSource {
        self.0.source()
    }

    async fn observe(
        &self,
        cx: &HookContext<'_>,
        event: &ToolResultEvent,
    ) -> Result<(), HookError> {
        if !self.0.matches_tool(&event.call.tool_name) {
            return Ok(());
        }
        let payload = self
            .0
            .payload(cx, HookEvent::PostToolUse, post_tool_fields(event));
        self.0
            .run(cx, HookEvent::PostToolUse, payload)
            .await
            .map_err(|denial| HookError::new(denial.code, denial.message))
    }
}

struct StopHook<'a>(UserHook<'a>);

#[async_trait]
impl Observer<StopEvent> for StopHook<'_> {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn priority(&self) -> i32 {
        self.0.priority()
    }

    fn source(&self) -> HookSource {
        self.0.source()
    }

    async fn observe(&self, cx: &HookContext<'_>, event: &StopEvent) -> Result<(), HookError> {
        let payload = self.0.payload(cx, HookEvent::Stop, stop_fields(event));
        self.0
            .run(cx, HookEvent::Stop, payload)
            .await
            .map_err(|denial| HookError::new(denial.code, denial.message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_core::audit::{AuditRecord, AuditStoreError};
    use agent_core::conversation::ExecutionStop;
    use agent_core::hook::HookSource;
    use agent_core::identity::ExecutionId;
    use agent_core::security::approval::{ApprovalError, VerifiedApproval};
    use agent_core::security::grants::{GrantAccess, GrantError, GrantId, GrantIssuance};
    use agent_core::security::policy::PolicyEvaluation;
    use agent_core::security::ActionPlugin;

    struct DummyAudit;

    impl AuditSink for DummyAudit {
        fn append(&self, _draft: AuditEventDraft) -> Result<AuditRecord, AuditStoreError> {
            unreachable!("registration tests never run a hook")
        }
    }

    struct DummyGrants;

    impl GrantStore for DummyGrants {
        fn activate_policy(&self, _revision: std::num::NonZeroU64) -> Result<(), GrantError> {
            unreachable!()
        }
        fn issue(&self, _issuance: &GrantIssuance<'_>) -> Result<GrantId, GrantError> {
            unreachable!()
        }
        fn consume(&self, _grant: GrantId, _access: &GrantAccess<'_>) -> Result<(), GrantError> {
            unreachable!()
        }
        fn revoke_grant(&self, _grant: GrantId) -> Result<(), GrantError> {
            unreachable!()
        }
        fn revoke_device(&self, _device: DeviceId) -> Result<(), GrantError> {
            unreachable!()
        }
        fn revoke_artifact(&self, _artifact: &ActionPlugin) -> Result<(), GrantError> {
            unreachable!()
        }
    }

    struct DummyApprover;

    #[async_trait]
    impl ActionApprover for DummyApprover {
        async fn verify(
            &self,
            _action: &PreparedAction,
            _evaluation: &PolicyEvaluation,
            _lifetime: chrono::TimeDelta,
            _max_uses: u8,
        ) -> Result<VerifiedApproval, ApprovalError> {
            unreachable!()
        }
    }

    fn config(event: HookEvent, name: Option<&str>, matcher: Option<&str>) -> UserHookConfig {
        UserHookConfig {
            event,
            layer: crate::hook_config::HookLayer::User,
            name: name.map(str::to_owned),
            matcher: matcher.map(str::to_owned),
            handler: HookHandler::Command {
                command: "/bin/sh".to_owned(),
                args: vec!["-c".to_owned(), "true".to_owned()],
            },
            timeout_ms: 1000,
        }
    }

    fn tool_event(name: &str) -> ToolUseEvent {
        ToolUseEvent {
            execution_id: ExecutionId::from(Uuid::from_u128(7)),
            call_id: "call-1".to_owned(),
            tool_name: name.to_owned(),
            arguments: json!({"path": "notes.txt"}),
            effect: agent_app::ToolEffect::ReadOnly,
        }
    }

    #[test]
    fn wildcard_matcher_supports_literals_stars_and_question_marks() {
        assert!(wildcard_match("*", "write_file"));
        assert!(wildcard_match("write_file", "write_file"));
        assert!(!wildcard_match("write_file", "read_file"));
        assert!(wildcard_match("workspace_*", "workspace_list"));
        assert!(!wildcard_match("workspace_*", "write_file"));
        assert!(wildcard_match("?ead_*", "read_file"));
        assert!(wildcard_match("*.py", "scripts/run.py"));
        assert!(!wildcard_match("*.py", "scripts/run.sh"));
        assert!(wildcard_match("a*b*c", "axxbyyc"));
    }

    #[test]
    fn projections_keep_only_documented_fields() {
        let prompt = PromptSubmit {
            execution_id: ExecutionId::from(Uuid::from_u128(7)),
            input_message_id: 1,
            prompt: Some("Summarize the notes.".to_owned()),
        };
        let fields = prompt_fields(&prompt);
        assert_eq!(fields.len(), 1);
        assert_eq!(fields["prompt"], json!("Summarize the notes."));

        let tool = tool_event("write_file");
        let fields = pre_tool_fields(&tool);
        assert_eq!(fields["tool_name"], json!("write_file"));
        assert_eq!(fields["arguments"], json!({"path": "notes.txt"}));

        let post = ToolResultEvent {
            call: tool,
            outcome: ToolOutcome::Result {
                value: json!({"secret": "tool output body"}),
            },
            duration_ms: Some(3),
        };
        let fields = post_tool_fields(&post);
        assert_eq!(fields.len(), 2);
        assert_eq!(fields["tool_name"], json!("write_file"));
        assert_eq!(fields["outcome"], json!("ok"));
        assert!(!Value::Object(fields.clone())
            .to_string()
            .contains("tool output body"));

        let failed = ToolResultEvent {
            call: tool_event("workspace_read"),
            outcome: ToolOutcome::Error {
                code: "file_not_found".to_owned(),
            },
            duration_ms: None,
        };
        let fields = post_tool_fields(&failed);
        assert_eq!(fields["outcome"], json!("error"));
        assert_eq!(fields["error_code"], json!("file_not_found"));

        let stop = StopEvent {
            reason: ExecutionStop::Failed,
            model_rounds: 2,
            tool_calls: 1,
            duration_ms: 42,
        };
        let fields = stop_fields(&stop);
        assert_eq!(fields.len(), 3);
        assert_eq!(fields["reason"], json!("failed"));
        assert_eq!(fields["model_rounds"], json!(2));
        assert_eq!(fields["tool_calls"], json!(1));
    }

    #[test]
    fn register_wires_each_event_with_user_source_and_builtin_first_priority() {
        let policy = LocalPolicy::load(None);
        let audit = DummyAudit;
        let grants = DummyGrants;
        let approver = DummyApprover;
        let runtime = Arc::new(UserHookRuntime::new(
            &policy,
            &audit,
            &grants,
            &approver,
            UserId::from(Uuid::from_u128(1)),
            AgentDid::try_from("did:web:agent.example".to_owned()).unwrap(),
            DeviceId::from(Uuid::from_u128(2)),
            Uuid::from_u128(3),
            None,
            PermissionMode::FullAccess,
        ));
        let configs = [
            config(HookEvent::UserPromptSubmit, Some("prompt"), None),
            config(HookEvent::PreToolUse, None, Some("workspace_*")),
            config(HookEvent::PostToolUse, Some("post"), None),
            config(HookEvent::Stop, Some("stop"), None),
        ];
        let hooks = register(Hooks::new(), runtime, &configs);
        assert_eq!(hooks.pre_prompt().len(), 1);
        assert_eq!(hooks.pre_prompt()[0].name(), "prompt");
        assert_eq!(hooks.pre_prompt()[0].source(), HookSource::User);
        assert_eq!(hooks.pre_prompt()[0].priority(), USER_HOOK_PRIORITY);
        assert_eq!(hooks.pre_tool().len(), 1);
        assert_eq!(hooks.pre_tool()[0].name(), "pre_tool_use-1");
        assert_eq!(hooks.pre_tool()[0].source(), HookSource::User);
        assert_eq!(hooks.post_tool().len(), 1);
        assert_eq!(hooks.post_tool()[0].name(), "post");
        assert_eq!(hooks.stop().len(), 1);
        assert_eq!(hooks.stop()[0].name(), "stop");
        assert!(USER_HOOK_PRIORITY > 0);
    }

    #[test]
    fn plugin_layer_configs_keep_plugin_source_and_order_after_user_hooks() {
        let policy = LocalPolicy::load(None);
        let audit = DummyAudit;
        let grants = DummyGrants;
        let approver = DummyApprover;
        let runtime = Arc::new(UserHookRuntime::new(
            &policy,
            &audit,
            &grants,
            &approver,
            UserId::from(Uuid::from_u128(1)),
            AgentDid::try_from("did:web:agent.example".to_owned()).unwrap(),
            DeviceId::from(Uuid::from_u128(2)),
            Uuid::from_u128(3),
            None,
            PermissionMode::FullAccess,
        ));
        let mut plugin = config(HookEvent::PreToolUse, Some("plugin-guard"), None);
        plugin.layer = HookLayer::Plugin;
        let hooks = register(
            Hooks::new(),
            runtime,
            &[
                config(HookEvent::PreToolUse, Some("user-guard"), None),
                plugin,
            ],
        );
        let pre_tool = hooks.pre_tool();
        assert_eq!(pre_tool.len(), 2);
        assert_eq!(
            pre_tool.iter().map(|hook| hook.name()).collect::<Vec<_>>(),
            ["user-guard", "plugin-guard"]
        );
        assert_eq!(pre_tool[1].source(), HookSource::Plugin);
        assert_eq!(pre_tool[1].priority(), PLUGIN_HOOK_PRIORITY);
        assert!(PLUGIN_HOOK_PRIORITY > USER_HOOK_PRIORITY);
    }
}
