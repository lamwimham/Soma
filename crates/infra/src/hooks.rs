//! 用户 hook 的 `command` 处理器适配器。
//!
//! 协议：stdin 写入一个事件 JSON 对象（`hook_event_name`、`session_id`、`cwd` 与投影字段）；
//! 可阻断点在退出码 0 时必须在 stdout 输出一个决策对象
//! `{"decision":"allow"}` / `{"decision":"deny","reason":"..."}`；退出码 2 表示拒绝，有界 stderr
//! 作为拒绝理由；其它退出码为非阻断错误 `hook_failed`。超时与取消杀掉整个进程组，stdout/stderr
//! 超限或决策 JSON 无效返回 `hook_invalid_output`，无法启动或沙箱不可用返回
//! `hook_unavailable`。进程在 `Workspace Write` 下走与 `run_script` 相同的 Seatbelt 沙箱，
//! `Read Only` 直接拒绝命令 hook。

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use agent_core::hook::{
    HookContext, HookError, HOOK_FAILED, HOOK_INVALID_OUTPUT, HOOK_TIMEOUT, HOOK_UNAVAILABLE,
};
use agent_core::security::PermissionMode;
use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::sandbox::{apply_environment, ProcessGroupGuard, RunDirectory};

/// stdout 上限（字节）；超过即 `hook_invalid_output`。
pub const MAX_HOOK_STDOUT_BYTES: usize = 8 * 1024;
/// stderr 上限（字节）；超过即 `hook_invalid_output`。
pub const MAX_HOOK_STDERR_BYTES: usize = 8 * 1024;
/// 拒绝理由上限（字节），超出按 UTF-8 边界截断并加省略号。
pub const MAX_HOOK_REASON_BYTES: usize = 512;
/// `http` 处理器响应体上限（字节）；超过即 `hook_invalid_output`。
pub const MAX_HOOK_HTTP_RESPONSE_BYTES: usize = 8 * 1024;

const BLOCKING_EVENTS: [&str; 2] = ["UserPromptSubmit", "PreToolUse"];
const OBSERVER_EVENTS: [&str; 2] = ["PostToolUse", "Stop"];

/// 处理器返回的决策；观察器点忽略 `Deny`，因为它只接受 `Allow`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandlerDecision {
    Allow,
    Deny { reason: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandlerOutput {
    pub decision: HandlerDecision,
}

impl HandlerOutput {
    pub fn allow() -> Self {
        Self {
            decision: HandlerDecision::Allow,
        }
    }
}

/// 在受限环境中运行声明式 `command` hook 的适配器。
pub struct CommandHandler {
    command: String,
    args: Vec<String>,
    timeout: Duration,
    workspace: PathBuf,
    permission_mode: PermissionMode,
}

impl CommandHandler {
    pub fn new(
        command: impl Into<String>,
        args: Vec<String>,
        timeout: Duration,
        workspace: PathBuf,
        permission_mode: PermissionMode,
    ) -> Self {
        Self {
            command: command.into(),
            args,
            timeout,
            workspace,
            permission_mode,
        }
    }

    pub async fn run(
        &self,
        cx: &HookContext<'_>,
        input: &Value,
    ) -> Result<HandlerOutput, HookError> {
        let blocking = blocking_point(input)?;
        if self.permission_mode == PermissionMode::ReadOnly {
            return Err(HookError::new(
                HOOK_UNAVAILABLE,
                "command hooks are unavailable in read-only mode",
            ));
        }
        let payload = serde_json::to_vec(input).map_err(|_| {
            HookError::new(HOOK_FAILED, "hook input could not be serialized as JSON")
        })?;
        let run_directory = RunDirectory::create()
            .map_err(|_| HookError::new(HOOK_UNAVAILABLE, "hook run directory is unavailable"))?;
        let mut command = self.build_command(run_directory.path())?;
        let mut child = command
            .spawn()
            .map_err(|_| HookError::new(HOOK_UNAVAILABLE, "hook command could not be started"))?;
        let _process_group = child.id().map(|id| ProcessGroupGuard::new(id as i32));
        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| HookError::new(HOOK_FAILED, "hook stdout is unavailable"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| HookError::new(HOOK_FAILED, "hook stderr is unavailable"))?;
        let stdout_reader = tokio::spawn(read_capped(stdout, MAX_HOOK_STDOUT_BYTES));
        let stderr_reader = tokio::spawn(read_capped(stderr, MAX_HOOK_STDERR_BYTES));
        let writer = tokio::spawn(async move {
            if let Some(mut stdin) = stdin {
                let _ = stdin.write_all(&payload).await;
                let _ = stdin.shutdown().await;
            }
        });

        let deadline = tokio::time::sleep(self.timeout);
        let waited = tokio::select! {
            status = child.wait() => WaitOutcome::Exited(status),
            _ = deadline => WaitOutcome::TimedOut,
            _ = cx.cancel.cancelled() => WaitOutcome::Cancelled,
        };
        let status = match waited {
            WaitOutcome::Exited(Ok(status)) => status,
            WaitOutcome::Exited(Err(_)) => {
                abort_all(&stdout_reader, &stderr_reader, &writer);
                return Err(HookError::new(
                    HOOK_FAILED,
                    "hook process could not be awaited",
                ));
            }
            WaitOutcome::TimedOut => {
                let _ = child.kill().await;
                abort_all(&stdout_reader, &stderr_reader, &writer);
                return Err(HookError::new(HOOK_TIMEOUT, "hook timed out"));
            }
            WaitOutcome::Cancelled => {
                let _ = child.kill().await;
                abort_all(&stdout_reader, &stderr_reader, &writer);
                return Err(HookError::new(HOOK_FAILED, "hook was cancelled"));
            }
        };
        let _ = writer.await;
        let stdout = stdout_reader.await.unwrap_or_default();
        let stderr = stderr_reader.await.unwrap_or_default();
        if stdout.overflowed || stderr.overflowed {
            return Err(HookError::new(
                HOOK_INVALID_OUTPUT,
                "hook output exceeded the size limit",
            ));
        }
        match status.code() {
            Some(0) if blocking => parse_decision(&stdout.bytes),
            Some(0) => Ok(HandlerOutput::allow()),
            Some(2) if blocking => Ok(HandlerOutput {
                decision: HandlerDecision::Deny {
                    reason: denial_reason(&stderr.bytes),
                },
            }),
            Some(2) => Err(HookError::new(
                HOOK_FAILED,
                "non-blocking hook exited with deny status",
            )),
            _ => Err(HookError::new(HOOK_FAILED, "hook command failed")),
        }
    }

    fn build_command(&self, run_directory: &Path) -> Result<Command, HookError> {
        #[cfg(target_os = "macos")]
        let mut command = if self.permission_mode == PermissionMode::WorkspaceWrite {
            let profile = crate::sandbox::sandbox_profile(&self.workspace, run_directory)
                .map_err(|_| HookError::new(HOOK_UNAVAILABLE, "hook sandbox profile is invalid"))?;
            let mut command = Command::new(crate::sandbox::SANDBOX_EXEC);
            command.arg("-p").arg(profile).arg(&self.command);
            command
        } else {
            Command::new(&self.command)
        };
        #[cfg(not(target_os = "macos"))]
        let mut command = {
            if self.permission_mode == PermissionMode::WorkspaceWrite {
                return Err(HookError::new(
                    HOOK_UNAVAILABLE,
                    "command hook sandbox is unavailable on this platform",
                ));
            }
            Command::new(&self.command)
        };
        command
            .args(&self.args)
            .current_dir(&self.workspace)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .process_group(0);
        apply_environment(&mut command, self.permission_mode, run_directory);
        Ok(command)
    }
}

/// 把投影后的事件 JSON 以 POST 发往声明 HTTPS 端点的适配器。
///
/// 端点合法性（HTTPS 校验、策略目标绑定与授权）由宿主在构造前完成；本适配器只负责协议：
/// 2xx 且可阻断点要求决策 JSON（观察器点忽略响应正文）；非 2xx（含未跟随的重定向）为
/// `hook_failed`；超时为 `hook_timeout`；响应超限或决策 JSON 无效为 `hook_invalid_output`。
/// 不跟随重定向、不使用环境代理，响应正文不写入日志或审计。
pub struct HttpHandler {
    endpoint: String,
    timeout: Duration,
}

impl HttpHandler {
    pub fn new(endpoint: impl Into<String>, timeout: Duration) -> Self {
        Self {
            endpoint: endpoint.into(),
            timeout,
        }
    }

    pub async fn run(
        &self,
        cx: &HookContext<'_>,
        input: &Value,
    ) -> Result<HandlerOutput, HookError> {
        let blocking = blocking_point(input)?;
        let payload = serde_json::to_vec(input).map_err(|_| {
            HookError::new(HOOK_FAILED, "hook input could not be serialized as JSON")
        })?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()
            .map_err(|_| HookError::new(HOOK_FAILED, "hook http client is unavailable"))?;
        let exchange = async {
            let mut response = client
                .post(&self.endpoint)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(payload)
                .send()
                .await
                .map_err(map_transport_error)?;
            if !response.status().is_success() {
                return Err(HookError::new(
                    HOOK_FAILED,
                    "hook endpoint returned a non-success status",
                ));
            }
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(map_transport_error)? {
                if body.len() + chunk.len() > MAX_HOOK_HTTP_RESPONSE_BYTES {
                    return Err(HookError::new(
                        HOOK_INVALID_OUTPUT,
                        "hook response exceeded the size limit",
                    ));
                }
                body.extend_from_slice(&chunk);
            }
            Ok(body)
        };
        let body = tokio::select! {
            result = exchange => result?,
            _ = tokio::time::sleep(self.timeout) => {
                return Err(HookError::new(HOOK_TIMEOUT, "hook timed out"));
            }
            _ = cx.cancel.cancelled() => {
                return Err(HookError::new(HOOK_FAILED, "hook was cancelled"));
            }
        };
        if blocking {
            parse_decision(&body)
        } else {
            Ok(HandlerOutput::allow())
        }
    }
}

fn map_transport_error(error: reqwest::Error) -> HookError {
    if error.is_timeout() {
        HookError::new(HOOK_TIMEOUT, "hook timed out")
    } else {
        HookError::new(HOOK_FAILED, "hook request failed")
    }
}

enum WaitOutcome {
    Exited(std::io::Result<std::process::ExitStatus>),
    TimedOut,
    Cancelled,
}

fn abort_all(
    stdout: &tokio::task::JoinHandle<Captured>,
    stderr: &tokio::task::JoinHandle<Captured>,
    writer: &tokio::task::JoinHandle<()>,
) {
    stdout.abort();
    stderr.abort();
    writer.abort();
}

fn blocking_point(input: &Value) -> Result<bool, HookError> {
    let event = input
        .as_object()
        .and_then(|object| object.get("hook_event_name"))
        .and_then(Value::as_str)
        .ok_or_else(|| HookError::new(HOOK_FAILED, "hook input requires hook_event_name"))?;
    if BLOCKING_EVENTS.contains(&event) {
        Ok(true)
    } else if OBSERVER_EVENTS.contains(&event) {
        Ok(false)
    } else {
        Err(HookError::new(HOOK_FAILED, "unsupported hook event"))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionFile {
    decision: DecisionKind,
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum DecisionKind {
    Allow,
    Deny,
}

fn parse_decision(stdout: &[u8]) -> Result<HandlerOutput, HookError> {
    let file: DecisionFile = serde_json::from_slice(stdout).map_err(|_| {
        HookError::new(
            HOOK_INVALID_OUTPUT,
            "hook stdout must be one decision JSON object",
        )
    })?;
    match file.decision {
        DecisionKind::Allow => Ok(HandlerOutput::allow()),
        DecisionKind::Deny => Ok(HandlerOutput {
            decision: HandlerDecision::Deny {
                reason: file.reason.as_deref().and_then(bound_reason),
            },
        }),
    }
}

fn denial_reason(stderr: &[u8]) -> Option<String> {
    bound_reason(&String::from_utf8_lossy(stderr))
}

fn bound_reason(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(truncate_bytes(trimmed, MAX_HOOK_REASON_BYTES))
}

fn truncate_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes.saturating_sub('…'.len_utf8());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

#[derive(Default)]
struct Captured {
    bytes: Vec<u8>,
    overflowed: bool,
}

/// 有界读取子进程输出；超限后立即停止读取并关闭管道（子进程随后会收到 EPIPE）。
async fn read_capped<R: AsyncRead + Unpin>(mut reader: R, limit: usize) -> Captured {
    let mut captured = Captured::default();
    let mut buffer = [0u8; 4096];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) => break,
            Ok(read) => {
                if captured.bytes.len() + read > limit {
                    captured.overflowed = true;
                    break;
                }
                captured.bytes.extend_from_slice(&buffer[..read]);
            }
            Err(_) => break,
        }
    }
    captured
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Instant;

    use agent_core::conversation::ConversationScope;
    use agent_core::hook::HookCancel;
    use agent_core::identity::{AgentDid, ConversationId, ExecutionId};
    use async_trait::async_trait;
    use chrono::DateTime;
    use serde_json::json;
    use uuid::Uuid;

    const TEST_NOW: i64 = 1_800_000_000;

    struct TempWorkspace(PathBuf);

    impl TempWorkspace {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!("soma-hook-{label}-{}", Uuid::now_v7()));
            std::fs::create_dir_all(&path).unwrap();
            let canonical = std::fs::canonicalize(&path).unwrap();
            Self(canonical)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn read(&self, name: &str) -> String {
            std::fs::read_to_string(self.0.join(name)).unwrap_or_default()
        }

        fn exists(&self, name: &str) -> bool {
            self.0.join(name).exists()
        }
    }

    impl Drop for TempWorkspace {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct TestCancel {
        cancelled: AtomicBool,
        notify: tokio::sync::Notify,
    }

    impl TestCancel {
        fn new() -> Self {
            Self {
                cancelled: AtomicBool::new(false),
                notify: tokio::sync::Notify::new(),
            }
        }

        fn cancel(&self) {
            self.cancelled.store(true, Ordering::SeqCst);
            self.notify.notify_waiters();
        }
    }

    #[async_trait]
    impl HookCancel for TestCancel {
        fn is_cancelled(&self) -> bool {
            self.cancelled.load(Ordering::SeqCst)
        }

        async fn cancelled(&self) {
            loop {
                let notified = self.notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if self.is_cancelled() {
                    return;
                }
                notified.await;
                if self.is_cancelled() {
                    return;
                }
            }
        }
    }

    fn scope() -> ConversationScope {
        ConversationScope {
            agent_did: AgentDid::try_from("did:web:agent.example".to_owned()).unwrap(),
            conversation_id: ConversationId::from(Uuid::from_u128(1)),
        }
    }

    fn cx<'a>(scope: &'a ConversationScope, cancel: &'a dyn HookCancel) -> HookContext<'a> {
        HookContext {
            scope,
            execution_id: ExecutionId::from(Uuid::from_u128(2)),
            now: DateTime::from_timestamp(TEST_NOW, 0).unwrap(),
            cancel,
        }
    }

    fn handler(
        workspace: &TempWorkspace,
        script: &str,
        timeout: Duration,
        mode: PermissionMode,
    ) -> CommandHandler {
        CommandHandler::new(
            "/bin/sh",
            vec!["-c".to_owned(), script.to_owned()],
            timeout,
            workspace.path().to_path_buf(),
            mode,
        )
    }

    fn pre_tool_input() -> Value {
        json!({
            "hook_event_name": "PreToolUse",
            "session_id": "session-1",
            "cwd": "/tmp/workspace",
            "tool_name": "write_file",
            "arguments": {"path": "notes.txt", "content": "hello"},
        })
    }

    #[tokio::test]
    async fn allow_decision_json_passes_at_blocking_point() {
        let workspace = TempWorkspace::new("allow");
        let handler = handler(
            &workspace,
            "printf '{\"decision\":\"allow\"}'",
            Duration::from_secs(5),
            PermissionMode::FullAccess,
        );
        let cancel = TestCancel::new();
        let scope = scope();
        let output = handler
            .run(&cx(&scope, &cancel), &pre_tool_input())
            .await
            .expect("allow decision");
        assert_eq!(output.decision, HandlerDecision::Allow);
    }

    #[tokio::test]
    async fn exit_code_two_denies_with_bounded_stderr_reason() {
        let workspace = TempWorkspace::new("deny");
        let long_reason = format!("no writes allowed {}", "x".repeat(800));
        let script = format!("printf '%s' '{long_reason}' >&2; exit 2");
        let denier = handler(
            &workspace,
            &script,
            Duration::from_secs(5),
            PermissionMode::FullAccess,
        );
        let cancel = TestCancel::new();
        let scope = scope();
        let output = denier
            .run(&cx(&scope, &cancel), &pre_tool_input())
            .await
            .expect("deny decision");
        let HandlerDecision::Deny { reason } = output.decision else {
            panic!("expected deny, got {:?}", output.decision);
        };
        let reason = reason.expect("reason");
        assert!(reason.starts_with("no writes allowed"));
        assert!(reason.ends_with('…'));
        assert!(reason.len() <= MAX_HOOK_REASON_BYTES);

        let silent = handler(
            &workspace,
            "exit 2",
            Duration::from_secs(5),
            PermissionMode::FullAccess,
        );
        let output = silent
            .run(&cx(&scope, &cancel), &pre_tool_input())
            .await
            .expect("silent deny");
        assert_eq!(output.decision, HandlerDecision::Deny { reason: None });
    }

    #[tokio::test]
    async fn deny_decision_json_uses_bounded_reason() {
        let workspace = TempWorkspace::new("deny-json");
        let script = format!(
            "printf '{{\"decision\":\"deny\",\"reason\":\"blocked {}\"}}'",
            "y".repeat(800)
        );
        let handler = handler(
            &workspace,
            &script,
            Duration::from_secs(5),
            PermissionMode::FullAccess,
        );
        let cancel = TestCancel::new();
        let scope = scope();
        let output = handler
            .run(&cx(&scope, &cancel), &pre_tool_input())
            .await
            .expect("deny json");
        let HandlerDecision::Deny { reason } = output.decision else {
            panic!("expected deny");
        };
        let reason = reason.expect("reason");
        assert!(reason.starts_with("blocked "));
        assert!(reason.len() <= MAX_HOOK_REASON_BYTES);
    }

    #[tokio::test]
    async fn non_zero_exit_is_hook_failed() {
        let workspace = TempWorkspace::new("failed");
        let handler = handler(
            &workspace,
            "exit 1",
            Duration::from_secs(5),
            PermissionMode::FullAccess,
        );
        let cancel = TestCancel::new();
        let scope = scope();
        let error = handler
            .run(&cx(&scope, &cancel), &pre_tool_input())
            .await
            .expect_err("exit 1 fails");
        assert_eq!(error.code, HOOK_FAILED);
    }

    #[tokio::test]
    async fn blocking_point_requires_one_decision_json_object() {
        let workspace = TempWorkspace::new("invalid-stdout");
        let cancel = TestCancel::new();
        let scope = scope();
        for script in [
            "printf 'not json'",
            "true",
            "printf '{\"decision\":\"maybe\"}'",
            "printf '{\"decision\":\"allow\",\"extra\":1}'",
            "printf '{\"decision\":\"allow\"}{\"decision\":\"allow\"}'",
        ] {
            let handler = handler(
                &workspace,
                script,
                Duration::from_secs(5),
                PermissionMode::FullAccess,
            );
            let error = handler
                .run(&cx(&scope, &cancel), &pre_tool_input())
                .await
                .expect_err("invalid decision output");
            assert_eq!(error.code, HOOK_INVALID_OUTPUT, "script: {script}");
        }
    }

    #[tokio::test]
    async fn observer_points_allow_exit_zero_and_reject_deny_status() {
        let workspace = TempWorkspace::new("observer");
        let cancel = TestCancel::new();
        let scope = scope();
        let input = json!({
            "hook_event_name": "PostToolUse",
            "session_id": "session-1",
            "cwd": "/tmp/workspace",
            "tool_name": "write_file",
            "outcome": "ok",
        });
        let allow = handler(
            &workspace,
            "printf 'observer chatter'",
            Duration::from_secs(5),
            PermissionMode::FullAccess,
        );
        let output = allow.run(&cx(&scope, &cancel), &input).await.unwrap();
        assert_eq!(output.decision, HandlerDecision::Allow);

        let deny = handler(
            &workspace,
            "echo no >&2; exit 2",
            Duration::from_secs(5),
            PermissionMode::FullAccess,
        );
        let error = deny.run(&cx(&scope, &cancel), &input).await.unwrap_err();
        assert_eq!(error.code, HOOK_FAILED);
    }

    #[tokio::test]
    async fn missing_binary_is_hook_unavailable() {
        let workspace = TempWorkspace::new("missing");
        let handler = CommandHandler::new(
            "/nonexistent/soma-hook-command",
            Vec::new(),
            Duration::from_secs(5),
            workspace.path().to_path_buf(),
            PermissionMode::FullAccess,
        );
        let cancel = TestCancel::new();
        let scope = scope();
        let error = handler
            .run(&cx(&scope, &cancel), &pre_tool_input())
            .await
            .unwrap_err();
        assert_eq!(error.code, HOOK_UNAVAILABLE);
    }

    #[tokio::test]
    async fn read_only_refuses_command_hooks_without_spawning() {
        let workspace = TempWorkspace::new("read-only");
        let handler = handler(
            &workspace,
            "echo ran > marker.txt; printf '{\"decision\":\"allow\"}'",
            Duration::from_secs(5),
            PermissionMode::ReadOnly,
        );
        let cancel = TestCancel::new();
        let scope = scope();
        let error = handler
            .run(&cx(&scope, &cancel), &pre_tool_input())
            .await
            .unwrap_err();
        assert_eq!(error.code, HOOK_UNAVAILABLE);
        assert!(!workspace.exists("marker.txt"));
    }

    #[tokio::test]
    async fn stdout_and_stderr_floods_are_invalid_output() {
        let workspace = TempWorkspace::new("flood");
        let cancel = TestCancel::new();
        let scope = scope();
        let flood_stdout = handler(
            &workspace,
            "yes x | head -c 32768; printf '{\"decision\":\"allow\"}'",
            Duration::from_secs(5),
            PermissionMode::FullAccess,
        );
        let error = flood_stdout
            .run(&cx(&scope, &cancel), &pre_tool_input())
            .await
            .unwrap_err();
        assert_eq!(error.code, HOOK_INVALID_OUTPUT);

        let flood_stderr = handler(
            &workspace,
            "yes x | head -c 32768 >&2; printf '{\"decision\":\"allow\"}'",
            Duration::from_secs(5),
            PermissionMode::FullAccess,
        );
        let error = flood_stderr
            .run(&cx(&scope, &cancel), &pre_tool_input())
            .await
            .unwrap_err();
        assert_eq!(error.code, HOOK_INVALID_OUTPUT);
    }

    #[tokio::test]
    async fn timeout_kills_the_process_group_and_stops_descendants() {
        let workspace = TempWorkspace::new("timeout");
        let script = "(while true; do echo tick >> child.log; sleep 0.05; done) & wait";
        let handler = handler(
            &workspace,
            script,
            Duration::from_millis(400),
            PermissionMode::FullAccess,
        );
        let cancel = TestCancel::new();
        let scope = scope();
        let started = Instant::now();
        let error = handler
            .run(&cx(&scope, &cancel), &pre_tool_input())
            .await
            .unwrap_err();
        assert_eq!(error.code, HOOK_TIMEOUT);
        assert!(started.elapsed() < Duration::from_secs(3));
        let first = wait_for_file(&workspace, "child.log").await;
        tokio::time::sleep(Duration::from_millis(250)).await;
        let second = workspace.read("child.log").len();
        assert_eq!(
            first, second,
            "background descendant kept writing after kill"
        );
    }

    #[tokio::test]
    async fn cancellation_kills_the_process_group_and_stops_descendants() {
        let workspace = TempWorkspace::new("cancel");
        let script = "(while true; do echo tick >> child.log; sleep 0.05; done) & wait";
        let handler = handler(
            &workspace,
            script,
            Duration::from_secs(5),
            PermissionMode::FullAccess,
        );
        let cancel = Arc::new(TestCancel::new());
        let scope = scope();
        let input = pre_tool_input();
        let hook_cx = cx(&scope, cancel.as_ref());
        let started = Instant::now();
        let (result, ()) = tokio::join!(handler.run(&hook_cx, &input), async {
            tokio::time::sleep(Duration::from_millis(150)).await;
            cancel.cancel();
        });
        let error = result.unwrap_err();
        assert_eq!(error.code, HOOK_FAILED);
        assert!(error.message.contains("cancelled"));
        assert!(started.elapsed() < Duration::from_secs(3));
        let first = wait_for_file(&workspace, "child.log").await;
        tokio::time::sleep(Duration::from_millis(250)).await;
        let second = workspace.read("child.log").len();
        assert_eq!(
            first, second,
            "background descendant kept writing after cancel"
        );
    }

    async fn wait_for_file(workspace: &TempWorkspace, name: &str) -> usize {
        for _ in 0..25 {
            let len = workspace.read(name).len();
            if len > 0 {
                return len;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{name} was not written before timeout");
    }

    #[tokio::test]
    async fn stdin_receives_event_payload_fixture_and_workspace_cwd() {
        let workspace = TempWorkspace::new("stdin");
        let cancel = TestCancel::new();
        let scope = scope();
        let cwd = workspace.path().display().to_string();
        let cases = [
            (
                "UserPromptSubmit",
                json!({
                    "hook_event_name": "UserPromptSubmit",
                    "session_id": "session-1",
                    "cwd": cwd,
                    "prompt": "Summarize the notes.",
                }),
                true,
            ),
            (
                "PreToolUse",
                json!({
                    "hook_event_name": "PreToolUse",
                    "session_id": "session-1",
                    "cwd": cwd,
                    "tool_name": "write_file",
                    "arguments": {"path": "notes.txt", "content": "hello"},
                }),
                true,
            ),
            (
                "PostToolUse",
                json!({
                    "hook_event_name": "PostToolUse",
                    "session_id": "session-1",
                    "cwd": cwd,
                    "tool_name": "write_file",
                    "outcome": "ok",
                }),
                false,
            ),
            (
                "Stop",
                json!({
                    "hook_event_name": "Stop",
                    "session_id": "session-1",
                    "cwd": cwd,
                    "reason": "completed",
                    "model_rounds": 2,
                    "tool_calls": 1,
                }),
                false,
            ),
        ];
        for (event, payload, blocking) in cases {
            let allow = if blocking {
                "printf '{\"decision\":\"allow\"}'"
            } else {
                "true"
            };
            let script = format!("pwd > cwd-{event}.txt; cat > captured-{event}.json; {allow}");
            let handler = handler(
                &workspace,
                &script,
                Duration::from_secs(5),
                PermissionMode::FullAccess,
            );
            let output = handler.run(&cx(&scope, &cancel), &payload).await.unwrap();
            assert_eq!(output.decision, HandlerDecision::Allow);
            let captured = workspace.read(&format!("captured-{event}.json"));
            let captured: Value = serde_json::from_str(&captured).unwrap();
            assert_eq!(captured, payload, "stdin fixture for {event}");
            let pwd = workspace.read(&format!("cwd-{event}.txt"));
            let pwd = std::fs::canonicalize(pwd.trim()).unwrap();
            assert_eq!(pwd, workspace.path(), "cwd for {event}");
        }
    }

    #[tokio::test]
    async fn invalid_event_input_is_rejected_without_spawning() {
        let workspace = TempWorkspace::new("bad-event");
        let handler = handler(
            &workspace,
            "echo ran > marker.txt; printf '{\"decision\":\"allow\"}'",
            Duration::from_secs(5),
            PermissionMode::FullAccess,
        );
        let cancel = TestCancel::new();
        let scope = scope();
        for input in [
            json!({"session_id": "session-1"}),
            json!({"hook_event_name": "ContextAssemble"}),
            json!("PreToolUse"),
        ] {
            let error = handler.run(&cx(&scope, &cancel), &input).await.unwrap_err();
            assert_eq!(error.code, HOOK_FAILED);
        }
        assert!(!workspace.exists("marker.txt"));
    }
    struct FakeHttpServer {
        endpoint: String,
        requests: Arc<std::sync::Mutex<Vec<Vec<u8>>>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl FakeHttpServer {
        async fn start(responses: Vec<Vec<u8>>, delay: Duration) -> Self {
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
                .await
                .unwrap();
            let port = listener.local_addr().unwrap().port();
            let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
            let recorded = Arc::clone(&requests);
            let task = tokio::spawn(async move {
                for response in responses {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        break;
                    };
                    let request = read_http_request(&mut stream).await;
                    recorded.lock().unwrap().push(request);
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                    use tokio::io::AsyncWriteExt;
                    let _ = stream.write_all(&response).await;
                    let _ = stream.shutdown().await;
                }
            });
            Self {
                endpoint: format!("http://127.0.0.1:{port}/hook"),
                requests,
                task,
            }
        }

        fn requests(&self) -> Vec<Vec<u8>> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl Drop for FakeHttpServer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn read_http_request(stream: &mut tokio::net::TcpStream) -> Vec<u8> {
        use tokio::io::AsyncReadExt;
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 1024];
        let header_end = loop {
            let read = stream.read(&mut chunk).await.unwrap_or(0);
            if read == 0 {
                return buffer;
            }
            buffer.extend_from_slice(&chunk[..read]);
            if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                break position + 4;
            }
        };
        let headers = String::from_utf8_lossy(&buffer[..header_end]).to_string();
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                if !name.eq_ignore_ascii_case("content-length") {
                    return None;
                }
                value.trim().parse::<usize>().ok()
            })
            .unwrap_or(0);
        while buffer.len() < header_end + content_length {
            let read = stream.read(&mut chunk).await.unwrap_or(0);
            if read == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..read]);
        }
        buffer
    }

    fn http_response(status: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn http_handler(endpoint: &str, timeout: Duration) -> HttpHandler {
        HttpHandler::new(endpoint.to_owned(), timeout)
    }

    #[tokio::test]
    async fn http_handler_posts_projected_payload_and_reads_allow_or_deny() {
        let server = FakeHttpServer::start(
            vec![
                http_response("200 OK", r#"{"decision":"allow"}"#),
                http_response(
                    "200 OK",
                    r#"{"decision":"deny","reason":"blocked by endpoint"}"#,
                ),
            ],
            Duration::ZERO,
        )
        .await;
        let handler = http_handler(&server.endpoint, Duration::from_secs(2));
        let cancel = TestCancel::new();
        let scope = scope();
        let input = pre_tool_input();
        let first = handler
            .run(&cx(&scope, &cancel), &input)
            .await
            .expect("allow response");
        assert_eq!(first.decision, HandlerDecision::Allow);
        let second = handler
            .run(&cx(&scope, &cancel), &input)
            .await
            .expect("deny response");
        let HandlerDecision::Deny { reason } = second.decision else {
            panic!("expected deny");
        };
        assert_eq!(reason.as_deref(), Some("blocked by endpoint"));

        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        let request = String::from_utf8_lossy(&requests[0]).to_string();
        assert!(request.starts_with("POST /hook HTTP/1.1\r\n"));
        assert!(request
            .to_ascii_lowercase()
            .contains("content-type: application/json"));
        let body = request.split("\r\n\r\n").nth(1).unwrap();
        let payload: Value = serde_json::from_str(body).unwrap();
        assert_eq!(payload["hook_event_name"], "PreToolUse");
        assert_eq!(payload["tool_name"], "write_file");
        assert_eq!(payload["arguments"]["path"], "notes.txt");
        assert!(!body.contains("system"), "payload is the projection only");
    }

    #[tokio::test]
    async fn http_handler_maps_non_success_and_redirect_responses_to_hook_failed() {
        let server = FakeHttpServer::start(
            vec![
                http_response("500 Internal Server Error", "oops"),
                http_response("302 Found", "moved"),
                http_response("200 OK", r#"{"decision":"allow"}"#),
            ],
            Duration::ZERO,
        )
        .await;
        let handler = http_handler(&server.endpoint, Duration::from_secs(2));
        let cancel = TestCancel::new();
        let scope = scope();
        let failed = handler
            .run(&cx(&scope, &cancel), &pre_tool_input())
            .await
            .expect_err("500 fails");
        assert_eq!(failed.code, HOOK_FAILED);

        let redirect = handler
            .run(&cx(&scope, &cancel), &pre_tool_input())
            .await
            .expect_err("redirect is not followed");
        assert_eq!(redirect.code, HOOK_FAILED);
        assert_eq!(
            server.requests().len(),
            2,
            "redirect target must never be requested"
        );
    }

    #[tokio::test]
    async fn http_handler_maps_timeout_and_cancellation_codes() {
        let server = FakeHttpServer::start(
            vec![
                http_response("200 OK", r#"{"decision":"allow"}"#),
                http_response("200 OK", r#"{"decision":"allow"}"#),
            ],
            Duration::from_millis(900),
        )
        .await;
        let handler = http_handler(&server.endpoint, Duration::from_millis(80));
        let cancel = TestCancel::new();
        let scope = scope();
        let started = Instant::now();
        let timed_out = handler
            .run(&cx(&scope, &cancel), &pre_tool_input())
            .await
            .expect_err("slow endpoint times out");
        assert_eq!(timed_out.code, HOOK_TIMEOUT);
        assert!(started.elapsed() < Duration::from_millis(600));

        cancel.cancel();
        let cancelled = handler
            .run(&cx(&scope, &cancel), &pre_tool_input())
            .await
            .expect_err("cancelled hook");
        assert_eq!(cancelled.code, HOOK_FAILED);
    }

    #[tokio::test]
    async fn http_handler_rejects_oversized_and_invalid_response_bodies() {
        let oversized = "x".repeat(MAX_HOOK_HTTP_RESPONSE_BYTES + 1);
        let server = FakeHttpServer::start(
            vec![
                http_response("200 OK", &oversized),
                http_response("200 OK", "not json"),
            ],
            Duration::ZERO,
        )
        .await;
        let handler = http_handler(&server.endpoint, Duration::from_secs(2));
        let cancel = TestCancel::new();
        let scope = scope();
        let too_large = handler
            .run(&cx(&scope, &cancel), &pre_tool_input())
            .await
            .expect_err("oversized response");
        assert_eq!(too_large.code, HOOK_INVALID_OUTPUT);
        let invalid = handler
            .run(&cx(&scope, &cancel), &pre_tool_input())
            .await
            .expect_err("invalid decision body");
        assert_eq!(invalid.code, HOOK_INVALID_OUTPUT);
    }

    #[tokio::test]
    async fn http_handler_ignores_response_body_at_observer_points() {
        let server =
            FakeHttpServer::start(vec![http_response("204 No Content", "")], Duration::ZERO).await;
        let handler = http_handler(&server.endpoint, Duration::from_secs(2));
        let cancel = TestCancel::new();
        let scope = scope();
        let event = json!({"hook_event_name": "PostToolUse", "session_id": "session-1", "tool_name": "write_file", "outcome": "ok"});
        let output = handler
            .run(&cx(&scope, &cancel), &event)
            .await
            .expect("observer accepts empty 2xx body");
        assert_eq!(output.decision, HandlerDecision::Allow);
        assert_eq!(server.requests().len(), 1);
    }
}
