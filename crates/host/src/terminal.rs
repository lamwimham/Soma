//! 交互式终端会话：macOS 上以 PTY 启动工作区 shell，输出有界保留，关闭时清理进程组。
//!
//! 授权、权限模式与审计由 `DesktopHost` 在调用这里之前完成；本模块只负责会话生命周期、
//! 输入/尺寸控制与有界输出，不记录输入或输出内容。

use agent_core::conversation::ConversationScope;
use agent_core::security::PermissionMode;
use thiserror::Error;
#[cfg(target_os = "macos")]
use uuid::Uuid;

pub(crate) const OPEN_ACTION: &str = "terminal.open";
pub(crate) const INPUT_ACTION: &str = "terminal.input";
pub(crate) const CLOSE_ACTION: &str = "terminal.close";
pub(crate) const RESOURCE: &str = "workspace/terminal";

/// 因权限模式收紧被宿主关闭的终端；保留归属供调用方写入 `terminal.close` 审计。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) struct ClosedTerminal {
    pub(crate) scope: ConversationScope,
    pub(crate) terminal_id: String,
}

/// 终端启动模式是否宽于新的权限模式；`WorkspaceWrite` 终端升级到 `FullAccess` 时保留。
#[cfg(target_os = "macos")]
fn exceeds_mode(launch: PermissionMode, target: PermissionMode) -> bool {
    matches!(
        (launch, target),
        (
            PermissionMode::FullAccess,
            PermissionMode::WorkspaceWrite | PermissionMode::ReadOnly
        ) | (PermissionMode::WorkspaceWrite, PermissionMode::ReadOnly)
    )
}

pub const DEFAULT_COLS: u16 = 80;
pub const DEFAULT_ROWS: u16 = 24;
pub const MIN_COLS: u16 = 20;
pub const MAX_COLS: u16 = 500;
pub const MIN_ROWS: u16 = 4;
pub const MAX_ROWS: u16 = 200;
pub const MAX_INPUT_BYTES: usize = 4096;
#[cfg(target_os = "macos")]
pub const MAX_SESSIONS: usize = 8;
#[cfg(target_os = "macos")]
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;
#[cfg(target_os = "macos")]
pub const MAX_READ_BYTES: usize = 16 * 1024;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum TerminalError {
    #[error("terminal is unavailable in Read Only mode")]
    PermissionDenied,
    #[error("terminal was not found")]
    NotFound,
    #[error("terminal input is invalid")]
    InvalidInput,
    #[error("terminal session limit was reached")]
    LimitReached,
    #[error("terminal has closed")]
    Closed,
    #[error("terminal is unavailable")]
    Unavailable,
}

impl TerminalError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::PermissionDenied => "permission_denied",
            Self::NotFound => "terminal_not_found",
            Self::InvalidInput => "invalid_input",
            Self::LimitReached => "terminal_limit_reached",
            Self::Closed => "terminal_closed",
            Self::Unavailable => "terminal_unavailable",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalStatus {
    Running,
    Exited,
}

impl TerminalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Exited => "exited",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalOpened {
    pub terminal_id: String,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalSnapshot {
    pub terminal_id: String,
    pub status: TerminalStatus,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub data: String,
    pub next_cursor: u64,
    pub truncated: bool,
    pub has_more: bool,
    pub cols: u16,
    pub rows: u16,
}

pub(crate) fn normalize_size(
    cols: Option<u16>,
    rows: Option<u16>,
) -> Result<(u16, u16), TerminalError> {
    let cols = cols.unwrap_or(DEFAULT_COLS);
    let rows = rows.unwrap_or(DEFAULT_ROWS);
    validate_size(cols, rows)?;
    Ok((cols, rows))
}

pub(crate) fn validate_size(cols: u16, rows: u16) -> Result<(), TerminalError> {
    if (MIN_COLS..=MAX_COLS).contains(&cols) && (MIN_ROWS..=MAX_ROWS).contains(&rows) {
        Ok(())
    } else {
        Err(TerminalError::InvalidInput)
    }
}

pub(crate) fn validate_input(data: &str) -> Result<(), TerminalError> {
    if data.is_empty() || data.len() > MAX_INPUT_BYTES || data.contains('\0') {
        Err(TerminalError::InvalidInput)
    } else {
        Ok(())
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn normalize_id(id: &str) -> Result<String, TerminalError> {
    Uuid::parse_str(id.trim())
        .map(|value| value.to_string())
        .map_err(|_| TerminalError::InvalidInput)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn normalize_id(id: &str) -> Result<String, TerminalError> {
    if id.trim().is_empty() {
        Err(TerminalError::InvalidInput)
    } else {
        Ok(id.trim().to_owned())
    }
}

#[cfg(target_os = "macos")]
struct OutputBuffer {
    text: String,
    start_byte: u64,
    end_byte: u64,
    limit: usize,
}

#[cfg(target_os = "macos")]
impl OutputBuffer {
    fn new(limit: usize) -> Self {
        Self {
            text: String::new(),
            start_byte: 0,
            end_byte: 0,
            limit,
        }
    }

    fn push_str(&mut self, chunk: &str) {
        if chunk.is_empty() || self.limit == 0 {
            return;
        }
        self.text.push_str(chunk);
        self.end_byte = self.end_byte.saturating_add(chunk.len() as u64);
        if self.text.len() > self.limit {
            let mut drop = self.text.len() - self.limit;
            while drop < self.text.len() && !self.text.is_char_boundary(drop) {
                drop += 1;
            }
            self.text.drain(..drop);
            self.start_byte = self.start_byte.saturating_add(drop as u64);
        }
    }

    fn push_bytes(&mut self, pending: &mut Vec<u8>, bytes: &[u8]) {
        pending.extend_from_slice(bytes);
        loop {
            match std::str::from_utf8(pending) {
                Ok(text) => {
                    self.push_str(text);
                    pending.clear();
                    break;
                }
                Err(error) => {
                    let valid = error.valid_up_to();
                    if valid > 0 {
                        let prefix = String::from_utf8(pending[..valid].to_vec())
                            .expect("validated UTF-8 prefix");
                        self.push_str(&prefix);
                        pending.drain(..valid);
                    }
                    match error.error_len() {
                        Some(length) => {
                            let length = length.min(pending.len());
                            self.push_str("\u{FFFD}");
                            pending.drain(..length);
                        }
                        None => break,
                    }
                }
            }
        }
    }

    fn read(&self, cursor: u64, max_bytes: usize) -> (String, u64, bool, bool) {
        let (start, mut truncated) = if cursor < self.start_byte {
            (self.start_byte, true)
        } else if cursor > self.end_byte {
            (self.end_byte, true)
        } else {
            (cursor, false)
        };
        let mut offset = (start - self.start_byte) as usize;
        while offset < self.text.len() && !self.text.is_char_boundary(offset) {
            offset += 1;
        }
        let effective_start = self.start_byte.saturating_add(offset as u64);
        if effective_start != start {
            truncated = true;
        }
        let remaining = &self.text[offset..];
        let mut take = remaining.len().min(max_bytes);
        while take > 0 && !remaining.is_char_boundary(take) {
            take -= 1;
        }
        if take == 0 {
            if let Some(ch) = remaining.chars().next() {
                take = ch.len_utf8();
            }
        }
        let data = remaining[..take].to_owned();
        let next_cursor = effective_start.saturating_add(take as u64);
        (data, next_cursor, truncated, next_cursor < self.end_byte)
    }
}

#[cfg(target_os = "macos")]
pub(crate) struct TerminalRegistry {
    sessions: std::collections::HashMap<String, TerminalSession>,
}

#[cfg(target_os = "macos")]
impl TerminalRegistry {
    pub(crate) fn new() -> Self {
        Self {
            sessions: std::collections::HashMap::new(),
        }
    }

    pub(crate) fn open(
        &mut self,
        scope: &ConversationScope,
        root: &std::path::Path,
        mode: PermissionMode,
        cols: u16,
        rows: u16,
    ) -> Result<TerminalOpened, TerminalError> {
        if mode == PermissionMode::ReadOnly {
            return Err(TerminalError::PermissionDenied);
        }
        validate_size(cols, rows)?;
        if self.sessions.len() >= MAX_SESSIONS {
            return Err(TerminalError::LimitReached);
        }
        let session = TerminalSession::open(scope, root, mode, cols, rows)?;
        let terminal_id = Uuid::now_v7().to_string();
        self.sessions.insert(terminal_id.clone(), session);
        Ok(TerminalOpened {
            terminal_id,
            cols,
            rows,
        })
    }

    pub(crate) fn snapshot(
        &self,
        scope: &ConversationScope,
        terminal_id: &str,
        cursor: u64,
    ) -> Result<TerminalSnapshot, TerminalError> {
        let id = normalize_id(terminal_id)?;
        let session = self
            .sessions
            .get(&id)
            .filter(|session| &session.scope == scope)
            .ok_or(TerminalError::NotFound)?;
        session.snapshot(&id, cursor)
    }

    pub(crate) fn input(
        &self,
        scope: &ConversationScope,
        terminal_id: &str,
        data: &str,
    ) -> Result<(), TerminalError> {
        validate_input(data)?;
        let id = normalize_id(terminal_id)?;
        let session = self
            .sessions
            .get(&id)
            .filter(|session| &session.scope == scope)
            .ok_or(TerminalError::NotFound)?;
        session.input(data)
    }

    pub(crate) fn resize(
        &self,
        scope: &ConversationScope,
        terminal_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(), TerminalError> {
        validate_size(cols, rows)?;
        let id = normalize_id(terminal_id)?;
        let session = self
            .sessions
            .get(&id)
            .filter(|session| &session.scope == scope)
            .ok_or(TerminalError::NotFound)?;
        session.resize(cols, rows)
    }

    pub(crate) fn close(
        &mut self,
        scope: &ConversationScope,
        terminal_id: &str,
    ) -> Result<bool, TerminalError> {
        let id = normalize_id(terminal_id)?;
        let Some(session) = self.sessions.get(&id) else {
            return Ok(false);
        };
        if &session.scope != scope {
            return Ok(false);
        }
        if let Some(mut session) = self.sessions.remove(&id) {
            session.close();
        }
        Ok(true)
    }

    /// 关闭启动模式宽于 `mode` 的会话并返回其归属；关闭路径与显式关闭一致（杀进程组）。
    pub(crate) fn close_exceeding(&mut self, mode: PermissionMode) -> Vec<ClosedTerminal> {
        let ids = self
            .sessions
            .iter()
            .filter(|(_, session)| exceeds_mode(session.mode, mode))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        let mut closed = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(mut session) = self.sessions.remove(&id) {
                let scope = session.scope.clone();
                session.close();
                closed.push(ClosedTerminal {
                    scope,
                    terminal_id: id,
                });
            }
        }
        closed
    }
}

#[cfg(target_os = "macos")]
impl Drop for TerminalRegistry {
    fn drop(&mut self) {
        for (_, mut session) in self.sessions.drain() {
            session.close();
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) struct TerminalRegistry;

#[cfg(not(target_os = "macos"))]
impl TerminalRegistry {
    pub(crate) fn new() -> Self {
        Self
    }

    pub(crate) fn open(
        &mut self,
        _scope: &ConversationScope,
        _root: &std::path::Path,
        _mode: PermissionMode,
        _cols: u16,
        _rows: u16,
    ) -> Result<TerminalOpened, TerminalError> {
        Err(TerminalError::Unavailable)
    }

    pub(crate) fn snapshot(
        &self,
        _scope: &ConversationScope,
        _terminal_id: &str,
        _cursor: u64,
    ) -> Result<TerminalSnapshot, TerminalError> {
        Err(TerminalError::Unavailable)
    }

    pub(crate) fn input(
        &self,
        _scope: &ConversationScope,
        _terminal_id: &str,
        _data: &str,
    ) -> Result<(), TerminalError> {
        Err(TerminalError::Unavailable)
    }

    pub(crate) fn resize(
        &self,
        _scope: &ConversationScope,
        _terminal_id: &str,
        _cols: u16,
        _rows: u16,
    ) -> Result<(), TerminalError> {
        Err(TerminalError::Unavailable)
    }

    pub(crate) fn close(
        &mut self,
        _scope: &ConversationScope,
        _terminal_id: &str,
    ) -> Result<bool, TerminalError> {
        Err(TerminalError::Unavailable)
    }

    pub(crate) fn close_exceeding(&mut self, _mode: PermissionMode) -> Vec<ClosedTerminal> {
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
fn ensure_utf8_locale(env: &mut Vec<(std::ffi::OsString, std::ffi::OsString)>) {
    let fallback = std::ffi::OsString::from("en_US.UTF-8");
    let mut found = false;
    for (key, value) in env.iter_mut() {
        if matches!(key.to_str(), Some("LC_ALL" | "LC_CTYPE" | "LANG")) {
            let is_utf8 = value
                .to_str()
                .is_some_and(|text| text.to_ascii_uppercase().contains("UTF-8"));
            if !is_utf8 {
                *value = fallback.clone();
            }
            found = true;
        }
    }
    if !found {
        env.push((std::ffi::OsString::from("LANG"), fallback.clone()));
        env.push((std::ffi::OsString::from("LC_CTYPE"), fallback));
    }
}

#[cfg(target_os = "macos")]
struct SessionState {
    status: TerminalStatus,
    exit_code: Option<i32>,
    signal: Option<i32>,
    cols: u16,
    rows: u16,
}

#[cfg(target_os = "macos")]
struct TerminalSession {
    scope: ConversationScope,
    mode: PermissionMode,
    pid: libc::pid_t,
    master: std::sync::Arc<std::sync::Mutex<std::fs::File>>,
    output: std::sync::Arc<std::sync::Mutex<OutputBuffer>>,
    state: std::sync::Arc<std::sync::Mutex<SessionState>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    closed: bool,
    waiter: Option<std::thread::JoinHandle<()>>,
    reader: Option<std::thread::JoinHandle<()>>,
    _run_directory: crate::sandbox::RunDirectory,
}

#[cfg(target_os = "macos")]
impl TerminalSession {
    fn open(
        scope: &ConversationScope,
        root: &std::path::Path,
        mode: PermissionMode,
        cols: u16,
        rows: u16,
    ) -> Result<Self, TerminalError> {
        use std::ffi::{CString, OsString};
        use std::os::fd::FromRawFd;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::ffi::OsStringExt;
        use std::ptr;
        use std::sync::atomic::AtomicBool;
        use std::sync::{Arc, Mutex};

        let root =
            crate::workspace::canonical_root(root).map_err(|_| TerminalError::Unavailable)?;
        let run_directory =
            crate::sandbox::RunDirectory::create().map_err(|_| TerminalError::Unavailable)?;
        let profile = if mode == PermissionMode::WorkspaceWrite {
            Some(
                crate::sandbox::sandbox_profile(&root, run_directory.path())
                    .map_err(|_| TerminalError::Unavailable)?,
            )
        } else {
            None
        };
        let shell = "/bin/zsh";
        let mut command = if let Some(profile) = profile {
            vec![
                crate::sandbox::SANDBOX_EXEC.to_owned(),
                "-p".to_owned(),
                profile,
                shell.to_owned(),
                "-i".to_owned(),
                "+m".to_owned(),
            ]
        } else {
            vec![shell.to_owned(), "-i".to_owned(), "+m".to_owned()]
        };
        let program = CString::new(command.remove(0)).map_err(|_| TerminalError::Unavailable)?;
        let mut argv = vec![program.clone()];
        for arg in command {
            argv.push(CString::new(arg).map_err(|_| TerminalError::Unavailable)?);
        }
        let mut argv_ptrs: Vec<*const libc::c_char> =
            argv.iter().map(|value| value.as_ptr()).collect();
        argv_ptrs.push(ptr::null());

        let mut env = crate::sandbox::environment(mode, run_directory.path());
        ensure_utf8_locale(&mut env);
        env.push((OsString::from("TERM"), OsString::from("xterm-256color")));
        env.push((OsString::from("SHELL"), OsString::from(shell)));
        let mut envp = Vec::with_capacity(env.len());
        for (key, value) in env {
            let mut bytes = key.into_vec();
            if bytes.contains(&0) || bytes.contains(&b'=') {
                return Err(TerminalError::Unavailable);
            }
            bytes.push(b'=');
            let value = value.into_vec();
            if value.contains(&0) {
                return Err(TerminalError::Unavailable);
            }
            bytes.extend(value);
            envp.push(CString::new(bytes).map_err(|_| TerminalError::Unavailable)?);
        }
        let mut envp_ptrs: Vec<*const libc::c_char> =
            envp.iter().map(|value| value.as_ptr()).collect();
        envp_ptrs.push(ptr::null());
        let cwd =
            CString::new(root.as_os_str().as_bytes()).map_err(|_| TerminalError::Unavailable)?;

        let mut win = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let mut master_fd = -1;
        // SAFETY: 所有 exec 参数在 fork 前构造；子进程只执行异步信号安全的 chdir/execve/_exit。
        let pid = unsafe {
            libc::forkpty(
                &mut master_fd,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut win as *mut libc::winsize,
            )
        };
        if pid < 0 {
            return Err(TerminalError::Unavailable);
        }
        if pid == 0 {
            // SAFETY: 子进程立即替换为受控 shell；路径与参数已在父进程准备完毕。
            unsafe {
                if libc::chdir(cwd.as_ptr()) != 0 {
                    libc::_exit(126);
                }
                libc::execve(program.as_ptr(), argv_ptrs.as_ptr(), envp_ptrs.as_ptr());
                libc::_exit(127);
            }
        }

        let master = unsafe { std::fs::File::from_raw_fd(master_fd) };
        let reader_file = match master.try_clone() {
            Ok(file) => file,
            Err(_) => {
                kill_group_and_reap(pid);
                return Err(TerminalError::Unavailable);
            }
        };
        let master = Arc::new(Mutex::new(master));
        let output = Arc::new(Mutex::new(OutputBuffer::new(MAX_OUTPUT_BYTES)));
        let state = Arc::new(Mutex::new(SessionState {
            status: TerminalStatus::Running,
            exit_code: None,
            signal: None,
            cols,
            rows,
        }));
        let stop = Arc::new(AtomicBool::new(false));

        let waiter_state = Arc::clone(&state);
        let waiter = std::thread::spawn(move || {
            let mut status = 0;
            let result = loop {
                let result = unsafe { libc::waitpid(pid, &mut status, 0) };
                if result == -1
                    && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
                {
                    continue;
                }
                break result;
            };
            let (exit_code, signal) = if result == pid {
                wait_status(&status)
            } else {
                (None, None)
            };
            if let Ok(mut current) = waiter_state.lock() {
                current.status = TerminalStatus::Exited;
                current.exit_code = exit_code;
                current.signal = signal;
            }
        });

        let reader_output = Arc::clone(&output);
        let reader_stop = Arc::clone(&stop);
        let reader = std::thread::spawn(move || {
            use std::io::ErrorKind;
            use std::os::fd::AsRawFd;
            let file = reader_file;
            let fd = file.as_raw_fd();
            let mut buffer = [0u8; 4096];
            let mut pending = Vec::new();
            loop {
                if reader_stop.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                let mut descriptor = libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                };
                let ready = unsafe { libc::poll(&mut descriptor, 1, 50) };
                if ready < 0 {
                    if std::io::Error::last_os_error().kind() == ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
                if ready == 0 {
                    continue;
                }
                if descriptor.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) == 0 {
                    continue;
                }
                let read = unsafe {
                    libc::read(fd, buffer.as_mut_ptr().cast::<libc::c_void>(), buffer.len())
                };
                if read > 0 {
                    if let Ok(mut current) = reader_output.lock() {
                        current.push_bytes(&mut pending, &buffer[..read as usize]);
                    }
                } else if read == 0 {
                    break;
                } else {
                    let kind = std::io::Error::last_os_error().kind();
                    if matches!(kind, ErrorKind::WouldBlock | ErrorKind::Interrupted) {
                        continue;
                    }
                    break;
                }
            }
            if !pending.is_empty() {
                if let Ok(mut current) = reader_output.lock() {
                    current.push_str(&String::from_utf8_lossy(&pending));
                }
            }
        });

        Ok(Self {
            scope: scope.clone(),
            mode,
            pid,
            master: Arc::clone(&master),
            output,
            state,
            stop,
            closed: false,
            waiter: Some(waiter),
            reader: Some(reader),
            _run_directory: run_directory,
        })
    }

    fn snapshot(&self, terminal_id: &str, cursor: u64) -> Result<TerminalSnapshot, TerminalError> {
        let current = self.state.lock().map_err(|_| TerminalError::Unavailable)?;
        let output = self.output.lock().map_err(|_| TerminalError::Unavailable)?;
        let (data, next_cursor, truncated, has_more) = output.read(cursor, MAX_READ_BYTES);
        Ok(TerminalSnapshot {
            terminal_id: terminal_id.to_owned(),
            status: current.status,
            exit_code: current.exit_code,
            signal: current.signal,
            data,
            next_cursor,
            truncated,
            has_more,
            cols: current.cols,
            rows: current.rows,
        })
    }

    fn input(&self, data: &str) -> Result<(), TerminalError> {
        {
            let current = self.state.lock().map_err(|_| TerminalError::Unavailable)?;
            if current.status != TerminalStatus::Running {
                return Err(TerminalError::Closed);
            }
        }
        use std::io::Write;
        let mut master = self.master.lock().map_err(|_| TerminalError::Unavailable)?;
        master
            .write_all(data.as_bytes())
            .map_err(|_| TerminalError::Closed)
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), TerminalError> {
        use std::os::fd::AsRawFd;
        let master = self.master.lock().map_err(|_| TerminalError::Unavailable)?;
        let win = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let result = unsafe {
            libc::ioctl(
                master.as_raw_fd(),
                libc::TIOCSWINSZ,
                &win as *const libc::winsize,
            )
        };
        if result != 0 {
            return Err(TerminalError::Unavailable);
        }
        let mut current = self.state.lock().map_err(|_| TerminalError::Unavailable)?;
        current.cols = cols;
        current.rows = rows;
        Ok(())
    }

    fn close(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        // SAFETY: forkpty 使 shell 成为会话首进程；负 pid 只作用于该进程组。
        unsafe {
            libc::kill(-self.pid, libc::SIGKILL);
        }
        if let Some(waiter) = self.waiter.take() {
            let _ = waiter.join();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

#[cfg(target_os = "macos")]
impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(target_os = "macos")]
fn kill_group_and_reap(pid: libc::pid_t) {
    // SAFETY: 子进程刚由 forkpty 创建；负 pid 只作用于它自己的进程组。
    unsafe {
        libc::kill(-pid, libc::SIGKILL);
        let mut status = 0;
        libc::waitpid(pid, &mut status, 0);
    }
}

#[cfg(target_os = "macos")]
fn wait_status(status: &libc::c_int) -> (Option<i32>, Option<i32>) {
    if libc::WIFEXITED(*status) {
        (Some(libc::WEXITSTATUS(*status)), None)
    } else if libc::WIFSIGNALED(*status) {
        (None, Some(libc::WTERMSIG(*status)))
    } else {
        (None, None)
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn output_buffer_bounds_bytes_and_preserves_utf8_boundaries() {
        let mut buffer = OutputBuffer::new(8);
        assert_eq!(buffer.read(0, 16), (String::new(), 0, false, false));
        buffer.push_str("1234");
        assert_eq!(buffer.read(0, 16), ("1234".to_owned(), 4, false, false));
        assert_eq!(buffer.read(0, 2), ("12".to_owned(), 2, false, true));
        buffer.push_str("5678");
        buffer.push_str("9");
        let (data, cursor, truncated, has_more) = buffer.read(0, 16);
        assert_eq!(data, "23456789");
        assert_eq!(cursor, 9);
        assert!(truncated);
        assert!(!has_more);
        assert_eq!(buffer.read(9, 16), (String::new(), 9, false, false));
        buffer.push_str("0123456789abcdef");
        let (data, cursor, truncated, has_more) = buffer.read(0, 4);
        assert_eq!(data, "89ab");
        assert_eq!(cursor, 21);
        assert!(truncated);
        assert!(has_more);
        assert_eq!(
            buffer.read(cursor, 4),
            ("cdef".to_owned(), 25, false, false)
        );

        let mut utf8 = OutputBuffer::new(64);
        let mut pending = Vec::new();
        let bytes = "你好，Soma".as_bytes();
        utf8.push_bytes(&mut pending, &bytes[..2]);
        assert_eq!(utf8.read(0, 64), (String::new(), 0, false, false));
        utf8.push_bytes(&mut pending, &bytes[2..]);
        assert_eq!(
            utf8.read(0, 64),
            ("你好，Soma".to_owned(), bytes.len() as u64, false, false)
        );
        assert_eq!(utf8.read(3, 64).0, "好，Soma");
    }

    #[test]
    fn validates_sizes_ids_and_input_bounds() {
        assert_eq!(normalize_size(None, None).unwrap(), (80, 24));
        assert_eq!(normalize_size(Some(100), Some(30)).unwrap(), (100, 30));
        assert_eq!(
            normalize_size(Some(10), None),
            Err(TerminalError::InvalidInput)
        );
        assert_eq!(
            normalize_size(None, Some(1)),
            Err(TerminalError::InvalidInput)
        );
        assert!(validate_input("echo hi\r").is_ok());
        assert!(validate_input("").is_err());
        assert!(validate_input("a\0b").is_err());
        assert!(validate_input(&"x".repeat(MAX_INPUT_BYTES + 1)).is_err());
        assert!(normalize_id("019fb000-0000-7000-8000-000000000001").is_ok());
        assert!(normalize_id("bad").is_err());
    }

    #[test]
    fn downgrade_closes_only_terminals_wider_than_the_new_mode() {
        assert!(exceeds_mode(
            PermissionMode::FullAccess,
            PermissionMode::WorkspaceWrite
        ));
        assert!(exceeds_mode(
            PermissionMode::FullAccess,
            PermissionMode::ReadOnly
        ));
        assert!(exceeds_mode(
            PermissionMode::WorkspaceWrite,
            PermissionMode::ReadOnly
        ));
        assert!(!exceeds_mode(
            PermissionMode::FullAccess,
            PermissionMode::FullAccess
        ));
        assert!(!exceeds_mode(
            PermissionMode::WorkspaceWrite,
            PermissionMode::WorkspaceWrite
        ));
        assert!(!exceeds_mode(
            PermissionMode::WorkspaceWrite,
            PermissionMode::FullAccess
        ));
        assert!(!exceeds_mode(
            PermissionMode::ReadOnly,
            PermissionMode::ReadOnly
        ));
        assert!(!exceeds_mode(
            PermissionMode::ReadOnly,
            PermissionMode::FullAccess
        ));
    }
}
