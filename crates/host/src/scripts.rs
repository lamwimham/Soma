//! 工作区脚本执行：按权限模式选择直接执行或 Seatbelt 沙箱执行。
//!
//! 脚本必须是工作区内、无符号链接的 `.py`、`.sh` 或 `.bash` 普通文件。`Read Only`
//! 不执行脚本；`Workspace Write` 通过 `/usr/bin/sandbox-exec` 启动解释器，只允许读写
//! 工作区与每次运行独立的临时目录，并禁止网络；`Full Access` 直接以当前用户权限启动
//! 解释器。两种模式都清空宿主环境、使用独立进程组，并在超时/取消丢弃 future 时杀掉
//! 整个进程组。策略、审批证据、grant 和审计仍由宿主统一处理。

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use agent_app::{
    Invocation, ToolContext, ToolExecutor, INVALID_ARGUMENTS, OUTPUT_TOO_LARGE, PERMISSION_DENIED,
    TOOL_FAILED,
};
use agent_core::conversation::ToolOutcome;
use agent_core::model::ModelToolDefinition;
use agent_core::security::PermissionMode;
use agent_core::skill::SkillMetadata;
use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::process::Command;
use uuid::Uuid;

use crate::workspace::validate_relative_path;

pub(crate) const RUN_SCRIPT_TOOL: &str = "run_script";
pub(crate) const RUN_SCRIPT_ACTION: &str = "workspace.script";
pub(crate) const RUN_SCRIPT_RESOURCE: &str = "workspace/script";

const MAX_SCRIPT_ARGS: usize = 16;
const MAX_SCRIPT_ARG_BYTES: usize = 1024;
const MAX_SCRIPT_ARG_TOTAL_BYTES: usize = 4096;
const SAFE_PATH: &str = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

struct Interpreter {
    label: &'static str,
    program: &'static str,
}

pub(crate) fn run_script_definition() -> ModelToolDefinition {
    ModelToolDefinition {
        name: RUN_SCRIPT_TOOL.to_owned(),
        description: "Run a script file inside the agent workspace. The path is relative to the workspace root. Supported extensions: .py (python3), .sh (/bin/sh), and .bash (/bin/bash). Pass arguments as an array of strings. The working directory is the workspace root. Workspace Write confines file writes to the workspace and a per-run temporary directory and disables network access; Full Access runs directly; Read Only cannot run scripts. Returns exit_code, stdout, and stderr, including non-zero exits.".to_owned(),
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["path"],
            "properties": {
                "path": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 512,
                    "description": "Relative path to a .py, .sh, or .bash script inside the workspace.",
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

pub(crate) struct ScriptExecutor {
    root: PathBuf,
    permission_mode: agent_core::security::PermissionModeHandle,
    max_output: usize,
}

impl ScriptExecutor {
    pub(crate) fn new(
        root: PathBuf,
        permission_mode: agent_core::security::PermissionModeHandle,
        max_output: usize,
    ) -> Self {
        Self {
            root,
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
        _context: &ToolContext<'_>,
        invocation: &Invocation,
        _skill: Option<&SkillMetadata>,
    ) -> ToolOutcome {
        let Invocation::External { name, arguments } = invocation else {
            return error(TOOL_FAILED);
        };
        if name != RUN_SCRIPT_TOOL {
            return error(TOOL_FAILED);
        }
        let mode = self.permission_mode.get();
        if mode == PermissionMode::ReadOnly {
            return error(PERMISSION_DENIED);
        }
        let parsed = match parse_arguments(arguments) {
            Ok(parsed) => parsed,
            Err(code) => return error(code),
        };
        let interpreter = match interpreter_for(&parsed.relative) {
            Some(interpreter) => interpreter,
            None => return error(INVALID_ARGUMENTS),
        };
        let script = match resolve_script(&self.root, &parsed.relative) {
            Ok(script) => script,
            Err(code) => return error(code),
        };
        let run_directory = match RunDirectory::create() {
            Ok(directory) => directory,
            Err(code) => return error(code),
        };

        let profile = if mode == PermissionMode::WorkspaceWrite {
            match sandbox_profile(&self.root, run_directory.path()) {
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
            .current_dir(&self.root)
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
        let _process_group = child.id().map(|id| ProcessGroupGuard::new(id as i32));
        let output = match child.wait_with_output().await {
            Ok(output) => output,
            Err(_) => return error(TOOL_FAILED),
        };
        if output.stdout.len().saturating_add(output.stderr.len()) > self.max_output {
            return error(OUTPUT_TOO_LARGE);
        }
        ToolOutcome::Result {
            value: json!({
                "path": parsed.relative,
                "interpreter": interpreter.label,
                "exit_code": output.status.code(),
                "stdout": String::from_utf8_lossy(&output.stdout),
                "stderr": String::from_utf8_lossy(&output.stderr),
            }),
        }
    }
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
    validate_relative_path(relative)?;
    if interpreter_for(relative).is_none() {
        return Err(INVALID_ARGUMENTS);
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
    Ok(ScriptArguments {
        relative: relative.to_owned(),
        args,
    })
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

fn apply_environment(command: &mut Command, mode: PermissionMode, run_directory: &Path) {
    command.env_clear();
    let path = if mode == PermissionMode::FullAccess {
        std::env::var_os("PATH").unwrap_or_else(|| OsString::from(SAFE_PATH))
    } else {
        OsString::from(SAFE_PATH)
    };
    let home = if mode == PermissionMode::FullAccess {
        std::env::var_os("HOME").unwrap_or_else(|| run_directory.as_os_str().to_os_string())
    } else {
        run_directory.as_os_str().to_os_string()
    };
    command.env("PATH", path);
    command.env("HOME", home);
    command.env("TMPDIR", run_directory);
    command.env("TMP", run_directory);
    command.env("TEMP", run_directory);
    if let Some(lang) = std::env::var_os("LANG") {
        command.env("LANG", lang);
    }
    if let Some(locale) = std::env::var_os("LC_ALL") {
        command.env("LC_ALL", locale);
    }
}

fn sandbox_profile(workspace: &Path, run_directory: &Path) -> Result<String, &'static str> {
    let workspace = quoted_path(workspace)?;
    let run_directory = quoted_path(run_directory)?;
    Ok(format!(
        r#"(version 1)
(deny default)
(allow file-read*
  (literal "/")
  (literal "/var")
  (subpath "/System")
  (subpath "/usr")
  (subpath "/bin")
  (subpath "/sbin")
  (subpath "/Library")
  (subpath "/private/etc")
  (subpath "/private/var/db")
  (subpath "/private/var/select")
  (subpath "/opt/homebrew")
  (subpath "/usr/local")
  (literal "/dev/null")
  (literal "/dev/urandom")
  (literal "/dev/random")
  (subpath {workspace})
  (subpath {run_directory}))
(allow file-write* (subpath {workspace}) (subpath {run_directory}) (literal "/dev/null"))
(allow process-exec*)
(allow process-fork)
(allow sysctl-read)
"#
    ))
}

fn quoted_path(path: &Path) -> Result<String, &'static str> {
    let path = path.to_str().ok_or(TOOL_FAILED)?;
    if path.is_empty() || path.chars().any(|ch| matches!(ch, '\0' | '\n' | '\r')) {
        return Err(TOOL_FAILED);
    }
    Ok(format!(
        "\"{}\"",
        path.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

struct RunDirectory {
    path: PathBuf,
}

impl RunDirectory {
    fn create() -> Result<Self, &'static str> {
        let path = std::env::temp_dir().join(format!("soma-script-{}", Uuid::now_v7()));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|_| TOOL_FAILED)?;
        let path = fs::canonicalize(&path).map_err(|_| {
            let _ = fs::remove_dir_all(&path);
            TOOL_FAILED
        })?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for RunDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct ProcessGroupGuard {
    pgid: i32,
}

impl ProcessGroupGuard {
    fn new(pgid: i32) -> Self {
        Self { pgid }
    }
}

impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        // SAFETY: the child was spawned in its own process group; a negative pgid is only
        // meaningful for that group and the kernel validates the id.
        unsafe {
            libc::kill(-self.pgid, libc::SIGKILL);
        }
    }
}

fn error(code: &'static str) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn profile_allows_workspace_and_run_temp_but_denies_network() {
        let workspace = Path::new("/Users/example/Soma Workspace");
        let run = Path::new("/private/var/folders/example/T/soma-script-run");
        let profile = sandbox_profile(workspace, run).unwrap();
        assert!(profile.contains("(deny default)"));
        assert!(profile.contains("\"/Users/example/Soma Workspace\""));
        assert!(profile.contains("\"/private/var/folders/example/T/soma-script-run\""));
        assert!(profile.contains("(subpath \"/System\")"));
        assert!(!profile.contains("(allow network"));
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
