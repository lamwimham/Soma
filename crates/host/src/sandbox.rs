//! 工作区脚本与终端共享的 macOS Seatbelt 配置、运行临时目录和安全环境变量。
//! Workspace Write 保留工作区文件隔离，并允许出站网络连接（不开放监听或入站）。

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use agent_core::security::PermissionMode;
use tokio::process::Command;
use uuid::Uuid;

pub(crate) const SAFE_PATH: &str = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";
pub(crate) const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// 清空宿主环境后构造最小环境；Workspace Write 的 HOME 指向一次性临时目录。
pub(crate) fn environment(mode: PermissionMode, run_directory: &Path) -> Vec<(OsString, OsString)> {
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
    let mut values = vec![
        (OsString::from("PATH"), path),
        (OsString::from("HOME"), home),
        (
            OsString::from("TMPDIR"),
            run_directory.as_os_str().to_os_string(),
        ),
        (
            OsString::from("TMP"),
            run_directory.as_os_str().to_os_string(),
        ),
        (
            OsString::from("TEMP"),
            run_directory.as_os_str().to_os_string(),
        ),
    ];
    if let Some(lang) = std::env::var_os("LANG") {
        values.push((OsString::from("LANG"), lang));
    }
    if let Some(locale) = std::env::var_os("LC_ALL") {
        values.push((OsString::from("LC_ALL"), locale));
    }
    values
}

pub(crate) fn apply_environment(command: &mut Command, mode: PermissionMode, run_directory: &Path) {
    command.env_clear();
    for (key, value) in environment(mode, run_directory) {
        command.env(key, value);
    }
}

pub(crate) fn sandbox_profile(
    workspace: &Path,
    run_directory: &Path,
) -> Result<String, &'static str> {
    let workspace = quoted_path(workspace)?;
    let run_directory = quoted_path(run_directory)?;
    Ok(format!(
        r#"(version 1)
(deny default)
(allow file-read*
  (literal "/")
  (literal "/var")
  (literal "/etc")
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
  (literal "/dev/tty")
  (subpath {workspace})
  (subpath {run_directory}))
(allow file-write* (subpath {workspace}) (subpath {run_directory}) (literal "/dev/null") (literal "/dev/tty"))
(allow network-outbound)
(allow process-exec*)
(allow process-fork)
(allow sysctl-read)
"#
    ))
}

fn quoted_path(path: &Path) -> Result<String, &'static str> {
    let path = path.to_str().ok_or("tool_failed")?;
    if path.is_empty() || path.chars().any(|ch| matches!(ch, '\0' | '\n' | '\r')) {
        return Err("tool_failed");
    }
    Ok(format!(
        "\"{}\"",
        path.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

pub(crate) struct RunDirectory {
    path: PathBuf,
}

impl RunDirectory {
    pub(crate) fn create() -> Result<Self, &'static str> {
        let path = std::env::temp_dir().join(format!("soma-run-{}", Uuid::now_v7()));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|_| "tool_failed")?;
        let path = fs::canonicalize(&path).map_err(|_| {
            let _ = fs::remove_dir_all(&path);
            "tool_failed"
        })?;
        Ok(Self { path })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for RunDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}
