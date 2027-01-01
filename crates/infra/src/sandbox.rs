//! 脚本、终端与命令 hook 共享的进程沙箱 helper。
//!
//! Workspace Write 在 macOS 上通过 Seatbelt（`/usr/bin/sandbox-exec`）限制文件读写到工作区与
//! 一次性运行目录，同时允许出站网络；Full Access 直接执行。两种模式都使用清空后的最小环境
//! 与独立进程组，便于超时/取消时杀掉整个进程组。

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use agent_core::security::PermissionMode;
use tokio::process::Command;
use uuid::Uuid;

pub const SAFE_PATH: &str = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";
pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// 清空宿主环境后构造最小环境；非 Full Access 的 HOME 指向一次性临时目录。
pub fn environment(mode: PermissionMode, run_directory: &Path) -> Vec<(OsString, OsString)> {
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

pub fn apply_environment(command: &mut Command, mode: PermissionMode, run_directory: &Path) {
    command.env_clear();
    for (key, value) in environment(mode, run_directory) {
        command.env(key, value);
    }
}

/// macOS Seatbelt 配置；其它平台不提供该沙箱，由调用方返回 `hook_unavailable`。
#[cfg(target_os = "macos")]
pub fn sandbox_profile(workspace: &Path, run_directory: &Path) -> Result<String, &'static str> {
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

#[cfg(target_os = "macos")]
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

pub struct RunDirectory {
    path: PathBuf,
}

impl RunDirectory {
    pub fn create() -> Result<Self, &'static str> {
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

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for RunDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// 子进程以 `process_group(0)` 启动；guard 丢弃时向整个进程组发送 SIGKILL，避免遗留后代。
pub struct ProcessGroupGuard {
    pgid: i32,
}

impl ProcessGroupGuard {
    pub fn new(pgid: i32) -> Self {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_write_environment_uses_safe_path_and_run_directory() {
        let run_directory = RunDirectory::create().unwrap();
        let workspace_write = environment(PermissionMode::WorkspaceWrite, run_directory.path());
        let value = |key: &str| {
            workspace_write
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        };
        assert_eq!(value("PATH"), Some(OsString::from(SAFE_PATH)));
        assert_eq!(
            value("HOME"),
            Some(run_directory.path().as_os_str().to_owned())
        );
        assert_eq!(
            value("TMPDIR"),
            Some(run_directory.path().as_os_str().to_owned())
        );
        assert!(value("TEMP").is_some());
        assert!(value("TMP").is_some());
        assert!(workspace_write
            .iter()
            .all(|(name, _)| { name != "SOMA_TEST_SECRET" }));

        let full_access = environment(PermissionMode::FullAccess, run_directory.path());
        let full_path = full_access
            .iter()
            .find(|(name, _)| name == "PATH")
            .map(|(_, value)| value.clone());
        assert_eq!(
            full_path,
            Some(std::env::var_os("PATH").unwrap_or_else(|| OsString::from(SAFE_PATH)))
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn sandbox_profile_bounds_workspace_and_allows_outbound_network() {
        let profile =
            sandbox_profile(Path::new("/tmp/soma-workspace"), Path::new("/tmp/soma-run")).unwrap();
        assert!(profile.contains("(deny default)"));
        assert!(profile.contains("(allow network-outbound)"));
        assert!(profile.contains("(subpath \"/tmp/soma-workspace\")"));
        assert!(profile.contains("(subpath \"/tmp/soma-run\")"));
        assert!(profile.contains("(allow file-write* (subpath \"/tmp/soma-workspace\")"));
        assert!(profile.contains("(allow process-exec*)"));
        assert!(sandbox_profile(Path::new("/tmp/bad\npath"), Path::new("/tmp/run")).is_err());
    }
}
