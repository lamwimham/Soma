//! 工作区脚本执行：按权限模式选择直接执行或 Seatbelt 沙箱执行。
//!
//! 脚本必须是工作区内、无符号链接的 `.py`、`.sh` 或 `.bash` 普通文件。`Read Only`
//! 不执行脚本；`Workspace Write` 通过 `/usr/bin/sandbox-exec` 启动解释器，只允许读写
//! 工作区与每次运行独立的临时目录，并允许出站网络访问；`Full Access` 直接以当前用户权限启动
//! 解释器。两种模式都清空宿主环境、使用独立进程组，并在超时/取消丢弃 future 时杀掉
//! 整个进程组。策略、审批证据、grant 和审计仍由宿主统一处理。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use agent_app::{
    Invocation, ToolContext, ToolExecutor, INVALID_ARGUMENTS, OUTPUT_TOO_LARGE, PERMISSION_DENIED,
    SCRIPT_OUTSIDE_SCRIPTS_DIR, TOOL_FAILED,
};
use agent_core::conversation::ToolOutcome;
use agent_core::model::ModelToolDefinition;
use agent_core::project::SessionRole;
use agent_core::security::PermissionMode;
use agent_core::skill::SkillMetadata;
use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};

use crate::sandbox::{
    apply_environment, sandbox_profile, ProcessGroupGuard, RunDirectory, SANDBOX_EXEC,
};
use crate::workspace::{
    is_in_scripts_dir, validate_relative_path, workspace_tool_error, WorkspaceBinding, SCRIPTS_DIR,
};

pub(crate) const RUN_SCRIPT_TOOL: &str = "run_script";
pub(crate) const RUN_SCRIPT_ACTION: &str = "workspace.script";
pub(crate) const RUN_SCRIPT_RESOURCE: &str = "workspace/script";
pub(crate) const LIST_SCRIPTS_TOOL: &str = "list_scripts";
pub(crate) const LIST_SCRIPTS_ACTION: &str = "workspace.list_scripts";
pub(crate) const LIST_SCRIPTS_RESOURCE: &str = "workspace/scripts";

const MAX_SCRIPT_ARGS: usize = 16;
const MAX_SCRIPT_ARG_BYTES: usize = 1024;
const MAX_SCRIPT_ARG_TOTAL_BYTES: usize = 4096;
const MAX_LISTED_SCRIPTS: usize = 100;
const MAX_SCAN_ENTRIES: usize = 2_000;
const MAX_SCRIPT_DEPTH: usize = 16;
const MAX_SCRIPT_PATH_BYTES: usize = 512;

struct Interpreter {
    label: &'static str,
    program: &'static str,
}

pub(crate) fn run_script_definition() -> ModelToolDefinition {
    ModelToolDefinition {
        name: RUN_SCRIPT_TOOL.to_owned(),
        description: "Run a script file inside the agent workspace. The path is relative to the workspace root and must be under the scripts/ directory (for example scripts/probe.py); write_file only allows .py, .sh, and .bash files there. Supported extensions: .py (python3), .sh (/bin/sh), and .bash (/bin/bash). Pass arguments as an array of strings. The working directory is the workspace root. The active permission mode is stated in the session context: Read Only cannot run scripts; Workspace Write confines file writes to the workspace and a per-run temporary directory and allows outbound network access; Full Access runs directly with the user's permissions. Outbound network access is available in Workspace Write and Full Access: attempt the network request instead of assuming it is blocked, and report actual failures from exit_code, stdout, and stderr. Returns exit_code, stdout, and stderr, including non-zero exits.".to_owned(),
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["path"],
            "properties": {
                "path": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 512,
                    "description": "Relative path to a .py, .sh, or .bash script under the workspace scripts/ directory, for example scripts/probe.py.",
                },
                "args": {
                    "type": "array",
                    "maxItems": 16,
                    "description": "Arguments passed to the script as separate argv entries.",
                    "items": {
                        "type": "string",
                        "maxLength": 1024,
                    },
                },
            },
        }),
    }
}

pub(crate) fn list_scripts_definition() -> ModelToolDefinition {
    ModelToolDefinition {
        name: LIST_SCRIPTS_TOOL.to_owned(),
        description: "List script files under the workspace scripts/ directory that run_script can execute. Read-only and available in every permission mode. Returns workspace-relative paths (including the scripts/ prefix) with their interpreter (.py -> python3, .sh -> sh, .bash -> bash) and byte size. Symlinks and non-script files are excluded. Call this before run_script when you do not know which script files already exist; do not assume a script exists. Scripts must be created with write_file under scripts/.".to_owned(),
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {},
        }),
    }
}

pub(crate) struct ListScriptsExecutor {
    workspace: WorkspaceBinding,
}

impl ListScriptsExecutor {
    pub(crate) fn new(workspace: WorkspaceBinding) -> Self {
        Self { workspace }
    }
}

#[async_trait]
impl ToolExecutor for ListScriptsExecutor {
    fn prepare(
        &self,
        arguments: &Value,
        _config: &agent_app::agent::AgentLoopConfig,
    ) -> Result<Invocation, &'static str> {
        parse_list_arguments(arguments)?;
        Ok(Invocation::External {
            name: LIST_SCRIPTS_TOOL.to_owned(),
            arguments: arguments.clone(),
        })
    }

    async fn execute(
        &self,
        context: &ToolContext<'_>,
        invocation: &Invocation,
        _skill: Option<&SkillMetadata>,
    ) -> ToolOutcome {
        let Invocation::External { name, arguments } = invocation else {
            return error(TOOL_FAILED);
        };
        if name != LIST_SCRIPTS_TOOL {
            return error(TOOL_FAILED);
        }
        if parse_list_arguments(arguments).is_err() {
            return error(INVALID_ARGUMENTS);
        }
        let workspace = match self.workspace.resolve(context.scope).await {
            Ok(workspace) => workspace,
            Err(failure) => return error(workspace_tool_error(failure)),
        };
        let listing = match list_scripts(&workspace.root) {
            Ok(listing) => listing,
            Err(()) => return error(TOOL_FAILED),
        };
        let scripts = listing
            .scripts
            .iter()
            .map(|entry| {
                json!({
                    "path": entry.path,
                    "interpreter": entry.interpreter,
                    "bytes": entry.bytes,
                })
            })
            .collect::<Vec<_>>();
        ToolOutcome::Result {
            value: json!({
                "scripts": scripts,
                "truncated": listing.truncated,
            }),
        }
    }
}

pub(crate) struct ScriptExecutor {
    workspace: WorkspaceBinding,
    permission_mode: agent_core::security::PermissionModeHandle,
    max_output: usize,
}

impl ScriptExecutor {
    pub(crate) fn new(
        workspace: WorkspaceBinding,
        permission_mode: agent_core::security::PermissionModeHandle,
        max_output: usize,
    ) -> Self {
        Self {
            workspace,
            permission_mode,
            max_output,
        }
    }
}

#[async_trait]
impl ToolExecutor for ScriptExecutor {
    fn prepare(
        &self,
        arguments: &Value,
        _config: &agent_app::agent::AgentLoopConfig,
    ) -> Result<Invocation, &'static str> {
        parse_arguments(arguments)?;
        if self.permission_mode.get() == PermissionMode::ReadOnly {
            return Err(PERMISSION_DENIED);
        }
        Ok(Invocation::External {
            name: RUN_SCRIPT_TOOL.to_owned(),
            arguments: arguments.clone(),
        })
    }

    async fn execute(
        &self,
        context: &ToolContext<'_>,
        invocation: &Invocation,
        _skill: Option<&SkillMetadata>,
    ) -> ToolOutcome {
        let Invocation::External { name, arguments } = invocation else {
            return error(TOOL_FAILED);
        };
        if name != RUN_SCRIPT_TOOL {
            return error(TOOL_FAILED);
        }
        let workspace = match self.workspace.resolve(context.scope).await {
            Ok(workspace) => workspace,
            Err(failure) => return error(workspace_tool_error(failure)),
        };
        let root = workspace.root;
        let requested_mode = self.permission_mode.get();
        if requested_mode == PermissionMode::ReadOnly {
            return error(PERMISSION_DENIED);
        }
        // Worker 在 Full Access 下也强制使用 Seatbelt 工作区限制，避免背景执行跨项目访问。
        let mode = if workspace.role == SessionRole::Worker
            && requested_mode == PermissionMode::FullAccess
        {
            PermissionMode::WorkspaceWrite
        } else {
            requested_mode
        };
        let parsed = match parse_arguments(arguments) {
            Ok(parsed) => parsed,
            Err(code) => return error(code),
        };
        let interpreter = match interpreter_for(&parsed.relative) {
            Some(interpreter) => interpreter,
            None => return error(INVALID_ARGUMENTS),
        };
        let script = match resolve_script(&root, &parsed.relative) {
            Ok(script) => script,
            Err(code) => return error(code),
        };
        let run_directory = match RunDirectory::create() {
            Ok(directory) => directory,
            Err(code) => return error(code),
        };

        let profile = if mode == PermissionMode::WorkspaceWrite {
            match sandbox_profile(&root, run_directory.path()) {
                Ok(profile) => Some(profile),
                Err(code) => return error(code),
            }
        } else {
            None
        };
        let mut command = if let Some(profile) = profile {
            let mut command = Command::new(SANDBOX_EXEC);
            command
                .arg("-p")
                .arg(profile)
                .arg(interpreter.program)
                .arg(&script)
                .args(&parsed.args);
            command
        } else {
            let mut command = Command::new(interpreter.program);
            command.arg(&script).args(&parsed.args);
            command
        };
        command
            .current_dir(&root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .process_group(0);
        apply_environment(&mut command, mode, run_directory.path());

        let child = match command.spawn() {
            Ok(child) => child,
            Err(_) => return error(TOOL_FAILED),
        };
        let process_group = child.id().map(|id| ProcessGroupGuard::new(id as i32));
        let (status, stdout, stderr) =
            match read_bounded_output(child, process_group, self.max_output).await {
                Ok(output) => output,
                Err(code) => return error(code),
            };
        ToolOutcome::Result {
            value: json!({
                "path": parsed.relative,
                "interpreter": interpreter.label,
                "exit_code": status.code(),
                "stdout": String::from_utf8_lossy(&stdout),
                "stderr": String::from_utf8_lossy(&stderr),
            }),
        }
    }
}

const OUTPUT_CHUNK_BYTES: usize = 8 * 1024;

async fn read_stream_chunk<R: AsyncRead + Unpin>(
    stream: &mut Option<R>,
    buffer: &mut [u8],
) -> std::io::Result<usize> {
    match stream {
        Some(stream) => stream.read(buffer).await,
        None => Ok(0),
    }
}

/// 并发读取 stdout/stderr 到有界缓冲区；合计超过 `max_output` 时立刻停止读取、
/// 杀掉整个进程组并回收子进程，避免阻塞脚本或大量输出占满内存。
async fn read_bounded_output(
    mut child: Child,
    process_group: Option<ProcessGroupGuard>,
    max_output: usize,
) -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), &'static str> {
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let mut stdout_bytes = Vec::new();
    let mut stderr_bytes = Vec::new();
    let mut stdout_chunk = [0u8; OUTPUT_CHUNK_BYTES];
    let mut stderr_chunk = [0u8; OUTPUT_CHUNK_BYTES];
    let mut stdout_open = stdout.is_some();
    let mut stderr_open = stderr.is_some();
    let failure = loop {
        if !stdout_open && !stderr_open {
            break None;
        }
        tokio::select! {
            result = read_stream_chunk(&mut stdout, &mut stdout_chunk), if stdout_open => {
                match result {
                    Ok(0) => stdout_open = false,
                    Ok(read) => {
                        stdout_bytes.extend_from_slice(&stdout_chunk[..read]);
                        if stdout_bytes.len().saturating_add(stderr_bytes.len()) > max_output {
                            break Some(OUTPUT_TOO_LARGE);
                        }
                    }
                    Err(_) => break Some(TOOL_FAILED),
                }
            }
            result = read_stream_chunk(&mut stderr, &mut stderr_chunk), if stderr_open => {
                match result {
                    Ok(0) => stderr_open = false,
                    Ok(read) => {
                        stderr_bytes.extend_from_slice(&stderr_chunk[..read]);
                        if stdout_bytes.len().saturating_add(stderr_bytes.len()) > max_output {
                            break Some(OUTPUT_TOO_LARGE);
                        }
                    }
                    Err(_) => break Some(TOOL_FAILED),
                }
            }
        }
    };
    if let Some(code) = failure {
        // 丢弃 guard 即向整个进程组发送 SIGKILL，随后 wait 回收子进程。
        drop(process_group);
        let _ = child.wait().await;
        return Err(code);
    }
    let status = child.wait().await.map_err(|_| TOOL_FAILED)?;
    Ok((status, stdout_bytes, stderr_bytes))
}

struct ScriptArguments {
    relative: String,
    args: Vec<String>,
}

fn parse_arguments(arguments: &Value) -> Result<ScriptArguments, &'static str> {
    let object = arguments.as_object().ok_or(INVALID_ARGUMENTS)?;
    if object.keys().any(|key| key != "path" && key != "args") {
        return Err(INVALID_ARGUMENTS);
    }
    let relative = object
        .get("path")
        .and_then(Value::as_str)
        .ok_or(INVALID_ARGUMENTS)?;
    let components = validate_relative_path(relative)?;
    // 与 write_file 相同：解析后统一使用规范化路径作为脚本标识与结果回写。
    let relative = components.join("/");
    if interpreter_for(&relative).is_none() {
        return Err(INVALID_ARGUMENTS);
    }
    // 脚本统一存放在工作区 `scripts/` 下，避免与用户文档混放并保证发现与执行范围一致。
    if !is_in_scripts_dir(&components) {
        return Err(SCRIPT_OUTSIDE_SCRIPTS_DIR);
    }
    let mut args = Vec::new();
    if let Some(value) = object.get("args") {
        let values = value.as_array().ok_or(INVALID_ARGUMENTS)?;
        if values.len() > MAX_SCRIPT_ARGS {
            return Err(INVALID_ARGUMENTS);
        }
        let mut total = 0usize;
        for value in values {
            let arg = value.as_str().ok_or(INVALID_ARGUMENTS)?;
            if arg.contains('\0') || arg.len() > MAX_SCRIPT_ARG_BYTES {
                return Err(INVALID_ARGUMENTS);
            }
            total = total.saturating_add(arg.len());
            if total > MAX_SCRIPT_ARG_TOTAL_BYTES {
                return Err(INVALID_ARGUMENTS);
            }
            args.push(arg.to_owned());
        }
    }
    Ok(ScriptArguments { relative, args })
}

struct ScriptListing {
    scripts: Vec<ScriptEntry>,
    truncated: bool,
}

struct ScriptEntry {
    path: String,
    interpreter: &'static str,
    bytes: u64,
}

struct ScanBudget {
    entries_left: usize,
}

fn parse_list_arguments(arguments: &Value) -> Result<(), &'static str> {
    match arguments.as_object() {
        Some(object) if object.is_empty() => Ok(()),
        _ => Err(INVALID_ARGUMENTS),
    }
}

fn list_scripts(root: &Path) -> Result<ScriptListing, ()> {
    list_scripts_scanning(root).map(|(listing, _)| listing)
}

fn list_scripts_scanning(root: &Path) -> Result<(ScriptListing, usize), ()> {
    let mut listing = ScriptListing {
        scripts: Vec::new(),
        truncated: false,
    };
    let mut budget = ScanBudget {
        entries_left: MAX_SCAN_ENTRIES,
    };
    // 只扫描固定的 `scripts/` 目录；目录缺失时返回空列表，符号链接或非目录不跟随。
    let scripts_root = root.join(SCRIPTS_DIR);
    match fs::symlink_metadata(&scripts_root) {
        Ok(metadata) if !metadata.file_type().is_symlink() && metadata.is_dir() => {
            let canonical_root = fs::canonicalize(root).map_err(|_| ())?;
            let canonical_scripts = fs::canonicalize(&scripts_root).map_err(|_| ())?;
            if !canonical_scripts.starts_with(&canonical_root) {
                return Err(());
            }
            collect_scripts(&scripts_root, SCRIPTS_DIR, 0, &mut budget, &mut listing)?;
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(()),
    }
    let inspected = MAX_SCAN_ENTRIES - budget.entries_left;
    listing
        .scripts
        .sort_by(|left, right| left.path.cmp(&right.path));
    Ok((listing, inspected))
}

fn collect_scripts(
    directory: &Path,
    relative: &str,
    depth: usize,
    budget: &mut ScanBudget,
    listing: &mut ScriptListing,
) -> Result<(), ()> {
    if listing.truncated {
        return Ok(());
    }
    let read_dir = match fs::read_dir(directory) {
        Ok(read_dir) => read_dir,
        Err(_) if depth == 0 => return Err(()),
        Err(_) => return Ok(()),
    };
    // 惰性消费目录项，预算用尽时只探测是否还有剩余项，绝不物化整个目录。
    for entry in read_dir {
        if listing.truncated {
            return Ok(());
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        if budget.entries_left == 0 {
            listing.truncated = true;
            return Ok(());
        }
        budget.entries_left -= 1;
        let name = match entry.file_name().into_string() {
            Ok(name) => name,
            Err(_) => continue,
        };
        let metadata = match fs::symlink_metadata(entry.path()) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        let path = if relative.is_empty() {
            name
        } else {
            format!("{relative}/{name}")
        };
        if path.len() > MAX_SCRIPT_PATH_BYTES {
            listing.truncated = true;
            continue;
        }
        if metadata.is_dir() {
            if depth + 1 < MAX_SCRIPT_DEPTH {
                collect_scripts(&entry.path(), &path, depth + 1, budget, listing)?;
            }
        } else if metadata.is_file() {
            if let Some(interpreter) = interpreter_for(&path) {
                if listing.scripts.len() >= MAX_LISTED_SCRIPTS {
                    listing.truncated = true;
                    return Ok(());
                }
                listing.scripts.push(ScriptEntry {
                    path,
                    interpreter: interpreter.label,
                    bytes: metadata.len(),
                });
            }
        }
    }
    Ok(())
}

fn interpreter_for(relative: &str) -> Option<Interpreter> {
    match Path::new(relative).extension().and_then(|ext| ext.to_str()) {
        Some("py") => Some(Interpreter {
            label: "python3",
            program: "/usr/bin/python3",
        }),
        Some("sh") => Some(Interpreter {
            label: "sh",
            program: "/bin/sh",
        }),
        Some("bash") => Some(Interpreter {
            label: "bash",
            program: "/bin/bash",
        }),
        _ => None,
    }
}

fn resolve_script(root: &Path, relative: &str) -> Result<PathBuf, &'static str> {
    let components = validate_relative_path(relative)?;
    let mut target = root.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        target.push(component);
        let metadata = fs::symlink_metadata(&target).map_err(|_| INVALID_ARGUMENTS)?;
        if metadata.file_type().is_symlink() {
            return Err(INVALID_ARGUMENTS);
        }
        if index + 1 == components.len() {
            if !metadata.is_file() {
                return Err(INVALID_ARGUMENTS);
            }
        } else if !metadata.is_dir() {
            return Err(INVALID_ARGUMENTS);
        }
    }
    let canonical = fs::canonicalize(&target).map_err(|_| INVALID_ARGUMENTS)?;
    if !canonical.starts_with(root) {
        return Err(INVALID_ARGUMENTS);
    }
    Ok(canonical)
}

fn error(code: &'static str) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempWorkspace(PathBuf);

    impl TempWorkspace {
        fn new(label: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("soma-scripts-{label}-{}", uuid::Uuid::now_v7()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempWorkspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn accepts_supported_script_extensions_and_bounded_arguments() {
        assert_eq!(interpreter_for("scripts/demo.py").unwrap().label, "python3");
        assert_eq!(interpreter_for("scripts/demo.sh").unwrap().label, "sh");
        assert_eq!(interpreter_for("scripts/demo.bash").unwrap().label, "bash");
        assert!(interpreter_for("scripts/demo.txt").is_none());
        let parsed = parse_arguments(&json!({
            "path": "scripts/demo.py",
            "args": ["--flag", "value"],
        }))
        .unwrap();
        assert_eq!(parsed.relative, "scripts/demo.py");
        assert_eq!(parsed.args, vec!["--flag", "value"]);
        assert!(parse_arguments(&json!({"path": "scripts/demo.py"})).is_ok());
    }

    #[test]
    fn normalizes_accepted_script_paths() {
        let parsed = parse_arguments(&json!({"path": "scripts//./demo.py"})).unwrap();
        assert_eq!(parsed.relative, "scripts/demo.py");
    }

    #[test]
    fn rejects_scripts_outside_the_scripts_directory() {
        for path in [
            "weather_fetch.py",
            "tools/check.sh",
            "nested/deep/tool.bash",
        ] {
            assert_eq!(
                parse_arguments(&json!({"path": path})).err(),
                Some(SCRIPT_OUTSIDE_SCRIPTS_DIR),
                "{path}"
            );
        }
        assert_eq!(
            parse_arguments(&json!({"path": "scripts/demo.txt"})).err(),
            Some(INVALID_ARGUMENTS)
        );
        assert_eq!(
            parse_arguments(&json!({"path": "scripts"})).err(),
            Some(INVALID_ARGUMENTS)
        );
    }

    #[test]
    fn rejects_bad_paths_arguments_and_extensions() {
        for arguments in [
            json!({"path": "../escape.py"}),
            json!({"path": "/tmp/demo.py"}),
            json!({"path": "scripts/demo.txt"}),
            json!({"path": "scripts/demo.py", "args": "not-an-array"}),
            json!({"path": "scripts/demo.py", "args": [1]}),
            json!({"path": "scripts/demo.py", "args": ["a"], "extra": true}),
            json!({"path": "scripts/demo.py", "args": ["a\0b"]}),
            json!({"path": "scripts/demo.py", "args": vec!["x"; 17]}),
        ] {
            assert!(parse_arguments(&arguments).is_err(), "{arguments:?}");
        }
    }

    #[test]
    fn run_script_description_points_to_the_active_permission_mode_and_network_access() {
        let definition = run_script_definition();
        let description = &definition.description;
        assert!(description.contains("The active permission mode is stated in the session context"));
        assert!(description.contains("allows outbound network access"));
        assert!(
            description.contains("attempt the network request instead of assuming it is blocked")
        );
        assert!(description.contains("including non-zero exits"));
        assert!(!description.contains("disables network"));
    }

    #[test]
    fn profile_allows_workspace_temp_and_outbound_network() {
        let workspace = Path::new("/Users/example/Soma Workspace");
        let run = Path::new("/private/var/folders/example/T/soma-script-run");
        let profile = sandbox_profile(workspace, run).unwrap();
        assert!(profile.contains("(deny default)"));
        assert!(profile.contains("\"/Users/example/Soma Workspace\""));
        assert!(profile.contains("\"/private/var/folders/example/T/soma-script-run\""));
        assert!(profile.contains("(subpath \"/System\")"));
        assert!(profile.contains("(literal \"/etc\")"));
        assert!(profile.contains("(allow network-outbound)"));
        assert!(!profile.contains("(allow network-inbound"));
        assert!(!profile.contains("(allow network-bind"));
    }

    #[test]
    fn list_scripts_accepts_only_an_empty_object() {
        let definition = list_scripts_definition();
        assert_eq!(definition.name, LIST_SCRIPTS_TOOL);
        assert_eq!(definition.input_schema["type"], "object");
        assert!(parse_list_arguments(&json!({})).is_ok());
        assert!(parse_list_arguments(&json!({"path": "scripts"})).is_err());
        assert!(parse_list_arguments(&json!([])).is_err());
    }

    #[test]
    fn lists_runnable_scripts_recursively_without_following_symlinks() {
        let workspace = TempWorkspace::new("list");
        fs::create_dir_all(workspace.path().join("scripts/tools/deep")).unwrap();
        fs::write(
            workspace.path().join("scripts/weather_fetch.py"),
            "print('weather')",
        )
        .unwrap();
        fs::write(workspace.path().join("scripts/tools/check.sh"), "echo ok").unwrap();
        fs::write(
            workspace.path().join("scripts/tools/deep/tool.bash"),
            "echo deep",
        )
        .unwrap();
        fs::write(workspace.path().join("notes.txt"), "not a script").unwrap();
        // 工作区根目录的脚本不属于 scripts/，发现与执行都不接受。
        fs::write(workspace.path().join("root_level.py"), "print('root')").unwrap();
        fs::create_dir(workspace.path().join("scripts/folder.py")).unwrap();
        let outside_dir = TempWorkspace::new("list-outside");
        let outside = outside_dir.path().join("outside.py");
        fs::write(&outside, "print('outside')").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(&outside, workspace.path().join("scripts/linked.py")).unwrap();
            symlink(
                workspace.path().join("scripts/tools"),
                workspace.path().join("scripts/linked_tools"),
            )
            .unwrap();
        }

        let listing = list_scripts(workspace.path()).unwrap();
        assert!(!listing.truncated);
        let paths: Vec<&str> = listing
            .scripts
            .iter()
            .map(|entry| entry.path.as_str())
            .collect();
        assert_eq!(
            paths,
            vec![
                "scripts/tools/check.sh",
                "scripts/tools/deep/tool.bash",
                "scripts/weather_fetch.py"
            ]
        );
        assert_eq!(listing.scripts[0].interpreter, "sh");
        assert_eq!(listing.scripts[1].interpreter, "bash");
        assert_eq!(listing.scripts[2].interpreter, "python3");
        assert_eq!(listing.scripts[2].bytes, "print('weather')".len() as u64);
    }

    #[test]
    fn lists_nothing_when_the_scripts_directory_is_missing_or_not_a_directory() {
        let workspace = TempWorkspace::new("list-missing");
        fs::write(workspace.path().join("root_level.py"), "pass").unwrap();
        let listing = list_scripts(workspace.path()).unwrap();
        assert!(listing.scripts.is_empty());
        assert!(!listing.truncated);

        fs::write(workspace.path().join("scripts"), "not a directory").unwrap();
        let listing = list_scripts(workspace.path()).unwrap();
        assert!(listing.scripts.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_a_symlinked_scripts_directory() {
        let workspace = TempWorkspace::new("list-linked-dir");
        let outside = TempWorkspace::new("list-linked-outside");
        fs::write(outside.path().join("outside.py"), "print('outside')").unwrap();
        std::os::unix::fs::symlink(outside.path(), workspace.path().join("scripts")).unwrap();

        let listing = list_scripts(workspace.path()).unwrap();
        assert!(listing.scripts.is_empty());
        assert!(!listing.truncated);
    }

    #[test]
    fn bounds_listed_scripts_and_reports_truncation() {
        let workspace = TempWorkspace::new("truncated");
        fs::create_dir_all(workspace.path().join("scripts")).unwrap();
        for index in 0..(MAX_LISTED_SCRIPTS + 1) {
            fs::write(
                workspace
                    .path()
                    .join(format!("scripts/script_{index:03}.py")),
                "pass",
            )
            .unwrap();
        }
        let listing = list_scripts(workspace.path()).unwrap();
        assert!(listing.truncated);
        assert_eq!(listing.scripts.len(), MAX_LISTED_SCRIPTS);
    }

    #[cfg(unix)]
    async fn run_bounded_shell(
        script: &str,
        max_output: usize,
    ) -> (
        Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), &'static str>,
        std::time::Duration,
    ) {
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(script)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .process_group(0);
        let child = command.spawn().unwrap();
        let process_group = child.id().map(|id| ProcessGroupGuard::new(id as i32));
        let started = std::time::Instant::now();
        let result = read_bounded_output(child, process_group, max_output).await;
        (result, started.elapsed())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn output_over_budget_stops_reading_and_kills_the_process_group() {
        let directory = TempWorkspace::new("output-overflow");
        let marker = directory.path().join("descendant-marker");
        let script = format!(
            "(sleep 2; touch '{}') & printf '%0100d' 0; sleep 10",
            marker.display()
        );
        let (result, elapsed) = run_bounded_shell(&script, 64).await;
        assert_eq!(result.err(), Some(OUTPUT_TOO_LARGE));
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "overflow waited for natural exit: {elapsed:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(2_500)).await;
        assert!(!marker.exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stderr_and_combined_output_overflow_while_exact_limit_succeeds() {
        let stderr_only = run_bounded_shell("printf '%0100d' 0 >&2", 64).await.0;
        assert_eq!(stderr_only.err(), Some(OUTPUT_TOO_LARGE));
        let combined = run_bounded_shell("printf '%040d' 0; printf '%040d' 0 >&2", 64)
            .await
            .0;
        assert_eq!(combined.err(), Some(OUTPUT_TOO_LARGE));
        let within = run_bounded_shell("printf '%040d' 0; printf '%024d' 0 >&2", 64)
            .await
            .0
            .unwrap();
        assert_eq!(within.0.code(), Some(0));
        assert_eq!(within.1.len(), 40);
        assert_eq!(within.2.len(), 24);
        let exact = run_bounded_shell("printf '%064d' 0", 64).await.0.unwrap();
        assert_eq!(exact.0.code(), Some(0));
        assert_eq!(exact.1.len(), 64);
        assert!(exact.2.is_empty());
    }

    #[test]
    fn list_scripts_reports_truncated_for_more_than_the_scan_budget() {
        let workspace = TempWorkspace::new("scan-budget-flat");
        fs::create_dir_all(workspace.path().join("scripts")).unwrap();
        for index in 0..=MAX_SCAN_ENTRIES {
            fs::write(
                workspace
                    .path()
                    .join(format!("scripts/note_{index:04}.txt")),
                "",
            )
            .unwrap();
        }
        let listing = list_scripts(workspace.path()).unwrap();
        assert!(listing.truncated);
        assert!(listing.scripts.is_empty());
    }

    #[test]
    fn scan_budget_stops_at_limit_and_is_shared_across_nested_directories() {
        let workspace = TempWorkspace::new("scan-budget-nested");
        fs::create_dir_all(workspace.path().join("scripts/nested")).unwrap();
        for index in 0..1_100 {
            fs::write(
                workspace
                    .path()
                    .join(format!("scripts/note_{index:04}.txt")),
                "",
            )
            .unwrap();
            fs::write(
                workspace
                    .path()
                    .join(format!("scripts/nested/note_{index:04}.txt")),
                "",
            )
            .unwrap();
        }
        let (listing, inspected) = list_scripts_scanning(workspace.path()).unwrap();
        assert!(listing.truncated);
        assert!(listing.scripts.is_empty());
        assert_eq!(inspected, MAX_SCAN_ENTRIES);
    }

    #[test]
    fn run_directory_is_private_and_removed_on_drop() {
        let directory = RunDirectory::create().unwrap();
        let path = directory.path().to_path_buf();
        assert!(path.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        drop(directory);
        assert!(!path.exists());
    }
}
