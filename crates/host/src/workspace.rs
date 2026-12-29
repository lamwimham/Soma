//! 工作区文件能力：只允许在宿主配置的目录内创建或覆盖 UTF-8 文本文件。
//!
//! 路径解析拒绝绝对路径、父级跳转和符号链接，写入先落到同目录临时文件再原子重命名。
//! `ReadOnly` 权限模式在执行层拒绝所有写入，`WorkspaceWrite`/`FullAccess` 允许工作区写入。
//! 该能力只负责文件系统副作用；策略、审批和审计仍由宿主统一处理。

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use agent_app::agent::AgentLoopConfig;
use agent_app::{
    Invocation, ToolContext, ToolExecutor, INVALID_ARGUMENTS, TOOL_FAILED, WORKSPACE_UNAVAILABLE,
};
use agent_core::conversation::{ConversationScope, ToolOutcome};
use agent_core::identity::ProjectId;
use agent_core::model::ModelToolDefinition;
use agent_core::project::{Project, ProjectStore, SessionRole};
use agent_core::security::PermissionModeHandle;
use agent_core::skill::SkillMetadata;
use agent_infra::local::SqliteAgentStore;
use async_trait::async_trait;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::HostError;

pub(crate) const WRITE_FILE_TOOL: &str = "write_file";
pub(crate) const WRITE_FILE_ACTION: &str = "workspace.write";
pub(crate) const WRITE_FILE_RESOURCE: &str = "workspace/file";

const MAX_WRITE_FILE_BYTES: usize = 256 * 1024;
const MAX_READ_FILE_BYTES: usize = 128 * 1024;
const MAX_LIST_ENTRIES: usize = 200;
const MAX_WORKSPACE_PATH_BYTES: usize = 512;
const MAX_WORKSPACE_PATH_DEPTH: usize = 16;
const PERMISSION_DENIED: &str = "permission_denied";

/// 工作区目录项（只读、结构化，供 Workbench Files/Preview 使用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: Option<u64>,
}

/// 工作区文件读取结果；二进制文件只返回大小，不返回正文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceFile {
    pub path: String,
    pub bytes: usize,
    pub binary: bool,
    pub text: Option<String>,
}

/// 只读工作区文件访问的稳定错误类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WorkspaceError {
    #[error("workspace path is invalid")]
    InvalidPath,
    #[error("workspace resource was not found")]
    NotFound,
    #[error("workspace file is too large")]
    TooLarge,
    #[error("workspace roots overlap")]
    Overlap,
    #[error("workspace is unavailable")]
    Unavailable,
}

/// 创建并规范化工作区根目录。根目录由用户配置，后续所有路径都相对它解析。
pub(crate) fn canonical_root(path: &Path) -> Result<PathBuf, HostError> {
    fs::create_dir_all(path).map_err(|_| HostError::InvalidConfig)?;
    let root = fs::canonicalize(path).map_err(|_| HostError::InvalidConfig)?;
    if root.is_dir() {
        Ok(root)
    } else {
        Err(HostError::InvalidConfig)
    }
}

pub(crate) fn write_file_definition() -> ModelToolDefinition {
    ModelToolDefinition {
        name: WRITE_FILE_TOOL.to_owned(),
        description: "Create or replace a UTF-8 text file inside the agent workspace. The path is relative to the workspace root; use forward slashes for subdirectories. File writes are unavailable in Read Only mode.".to_owned(),
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["path", "content"],
            "properties": {
                "path": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": MAX_WORKSPACE_PATH_BYTES,
                    "description": "Relative path inside the workspace, for example notes/todo.txt.",
                },
                "content": {
                    "type": "string",
                    "maxLength": MAX_WRITE_FILE_BYTES,
                    "description": "Complete UTF-8 file contents.",
                },
            },
        }),
    }
}

/// 根据 Session 的 Project 归属解析工作区；Inbox 使用宿主配置的默认根目录。
#[derive(Clone)]
pub(crate) struct WorkspaceResolver {
    store: SqliteAgentStore,
    default_root: Option<PathBuf>,
}

pub(crate) struct ResolvedWorkspace {
    pub(crate) root: PathBuf,
    pub(crate) role: SessionRole,
}

impl WorkspaceResolver {
    pub(crate) fn new(store: SqliteAgentStore, default_root: Option<PathBuf>) -> Self {
        Self {
            store,
            default_root,
        }
    }

    pub(crate) async fn resolve(
        &self,
        scope: &ConversationScope,
    ) -> Result<ResolvedWorkspace, WorkspaceError> {
        let assignment = self
            .store
            .session_assignment(scope)
            .await
            .map_err(|_| WorkspaceError::Unavailable)?;
        let (project_id, role) = match assignment {
            Some(assignment) => (assignment.project_id, assignment.role),
            None => (None, SessionRole::Lead),
        };
        if let Some(project_id) = project_id {
            let project = self
                .store
                .get_project(&scope.agent_did, project_id)
                .await
                .map_err(|_| WorkspaceError::Unavailable)?;
            let root = project.workspace_root.ok_or(WorkspaceError::Unavailable)?;
            let root = existing_directory(Path::new(&root))?;
            return Ok(ResolvedWorkspace { root, role });
        }
        let root = self
            .default_root
            .clone()
            .ok_or(WorkspaceError::Unavailable)?;
        Ok(ResolvedWorkspace { root, role })
    }

    pub(crate) async fn resolve_root(
        &self,
        scope: &ConversationScope,
    ) -> Result<PathBuf, WorkspaceError> {
        Ok(self.resolve(scope).await?.root)
    }
}

fn existing_directory(path: &Path) -> Result<PathBuf, WorkspaceError> {
    if !path.is_absolute() {
        return Err(WorkspaceError::Unavailable);
    }
    let canonical = fs::canonicalize(path).map_err(|_| WorkspaceError::Unavailable)?;
    if canonical.is_dir() {
        Ok(canonical)
    } else {
        Err(WorkspaceError::Unavailable)
    }
}

/// 校验显式选择的既有目录；缺失、相对路径或文件都返回稳定错误。
pub(crate) fn validate_existing_root(path: &Path) -> Result<PathBuf, WorkspaceError> {
    if !path.is_absolute() {
        return Err(WorkspaceError::InvalidPath);
    }
    let metadata = fs::metadata(path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            WorkspaceError::NotFound
        } else {
            WorkspaceError::Unavailable
        }
    })?;
    if !metadata.is_dir() {
        return Err(WorkspaceError::InvalidPath);
    }
    existing_directory(path).map_err(|_| WorkspaceError::Unavailable)
}

/// 为没有显式目录的项目分配宿主管理的唯一子目录。
pub(crate) fn managed_project_root(
    conversation_database: &Path,
    project_id: ProjectId,
) -> Result<PathBuf, WorkspaceError> {
    let parent = conversation_database
        .parent()
        .ok_or(WorkspaceError::Unavailable)?;
    let base = parent.join("projects");
    fs::create_dir_all(&base).map_err(|_| WorkspaceError::Unavailable)?;
    let directory = base.join(Uuid::from(project_id).to_string());
    fs::create_dir_all(&directory).map_err(|_| WorkspaceError::Unavailable)?;
    existing_directory(&directory).map_err(|_| WorkspaceError::Unavailable)
}

/// 拒绝与其他项目的相同、父级或子级工作区目录重叠。
pub(crate) fn validate_no_overlap(
    root: &Path,
    projects: &[Project],
    exclude: Option<ProjectId>,
) -> Result<(), WorkspaceError> {
    for project in projects {
        if Some(project.project_id) == exclude {
            continue;
        }
        let Some(other) = project.workspace_root.as_deref() else {
            continue;
        };
        let stored = Path::new(other);
        let resolved = fs::canonicalize(stored).unwrap_or_else(|_| stored.to_path_buf());
        if roots_overlap(root, &resolved) || roots_overlap(root, stored) {
            return Err(WorkspaceError::Overlap);
        }
    }
    Ok(())
}

fn roots_overlap(left: &Path, right: &Path) -> bool {
    left == right || left.starts_with(right) || right.starts_with(left)
}

fn workspace_tool_error(error: WorkspaceError) -> &'static str {
    match error {
        WorkspaceError::InvalidPath => INVALID_ARGUMENTS,
        WorkspaceError::NotFound
        | WorkspaceError::TooLarge
        | WorkspaceError::Overlap
        | WorkspaceError::Unavailable => WORKSPACE_UNAVAILABLE,
    }
}

/// 宿主侧的工作区写入执行器。每次调用按会话归属解析项目根目录。
pub(crate) struct WorkspaceFileExecutor {
    workspace: WorkspaceResolver,
    permission_mode: PermissionModeHandle,
}

impl WorkspaceFileExecutor {
    pub(crate) fn new(workspace: WorkspaceResolver, permission_mode: PermissionModeHandle) -> Self {
        Self {
            workspace,
            permission_mode,
        }
    }
}

#[async_trait]
impl ToolExecutor for WorkspaceFileExecutor {
    fn prepare(
        &self,
        arguments: &Value,
        _config: &AgentLoopConfig,
    ) -> Result<Invocation, &'static str> {
        parse_write_file_arguments(arguments)?;
        Ok(Invocation::External {
            name: WRITE_FILE_TOOL.to_owned(),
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
        if name != WRITE_FILE_TOOL {
            return error(TOOL_FAILED);
        }
        if !self.permission_mode.get().allows_workspace_writes() {
            return error(PERMISSION_DENIED);
        }
        let root = match self.workspace.resolve_root(context.scope).await {
            Ok(root) => root,
            Err(failure) => return error(workspace_tool_error(failure)),
        };
        let (relative, content) = match parse_write_file_arguments(arguments) {
            Ok(parsed) => parsed,
            Err(code) => return error(code),
        };
        match write_file(&root, &relative, &content) {
            Ok(()) => ToolOutcome::Result {
                value: json!({
                    "path": relative,
                    "bytes": content.len(),
                }),
            },
            Err(code) => error(code),
        }
    }
}

fn error(code: &'static str) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.to_owned(),
    }
}

fn parse_write_file_arguments(arguments: &Value) -> Result<(String, String), &'static str> {
    let object = arguments.as_object().ok_or(INVALID_ARGUMENTS)?;
    if object.len() != 2 || !object.contains_key("path") || !object.contains_key("content") {
        return Err(INVALID_ARGUMENTS);
    }
    let relative = object
        .get("path")
        .and_then(Value::as_str)
        .ok_or(INVALID_ARGUMENTS)?;
    let content = object
        .get("content")
        .and_then(Value::as_str)
        .ok_or(INVALID_ARGUMENTS)?;
    validate_relative_path(relative)?;
    if content.len() > MAX_WRITE_FILE_BYTES {
        return Err(INVALID_ARGUMENTS);
    }
    Ok((relative.to_owned(), content.to_owned()))
}

/// 只接受由普通路径段组成的相对路径；绝对路径、`.`、`..` 和空路径都拒绝。
pub(crate) fn validate_relative_path(path: &str) -> Result<Vec<String>, &'static str> {
    if path.is_empty()
        || path.len() > MAX_WORKSPACE_PATH_BYTES
        || path.contains('\0')
        || path.ends_with('/')
        || path.ends_with('\\')
    {
        return Err(INVALID_ARGUMENTS);
    }
    let mut components = Vec::new();
    for component in Path::new(path).components() {
        let Component::Normal(part) = component else {
            return Err(INVALID_ARGUMENTS);
        };
        components.push(part.to_string_lossy().into_owned());
        if components.len() > MAX_WORKSPACE_PATH_DEPTH {
            return Err(INVALID_ARGUMENTS);
        }
    }
    if components.is_empty() {
        Err(INVALID_ARGUMENTS)
    } else {
        Ok(components)
    }
}

fn write_file(root: &Path, relative: &str, content: &str) -> Result<(), &'static str> {
    if content.len() > MAX_WRITE_FILE_BYTES {
        return Err(INVALID_ARGUMENTS);
    }
    let components = validate_relative_path(relative)?;
    let mut target = root.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        target.push(component);
        let is_file = index + 1 == components.len();
        match fs::symlink_metadata(&target) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(INVALID_ARGUMENTS);
                }
                if is_file {
                    if !metadata.is_file() {
                        return Err(INVALID_ARGUMENTS);
                    }
                } else if !metadata.is_dir() {
                    return Err(INVALID_ARGUMENTS);
                }
                // 规范化校验还覆盖平台特定的目录联接/重解析点。
                let canonical = fs::canonicalize(&target).map_err(|_| TOOL_FAILED)?;
                if !canonical.starts_with(root) {
                    return Err(INVALID_ARGUMENTS);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if is_file {
                    continue;
                }
                match fs::create_dir(&target) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        let metadata = fs::symlink_metadata(&target).map_err(|_| TOOL_FAILED)?;
                        if metadata.file_type().is_symlink() || !metadata.is_dir() {
                            return Err(INVALID_ARGUMENTS);
                        }
                        let canonical = fs::canonicalize(&target).map_err(|_| TOOL_FAILED)?;
                        if !canonical.starts_with(root) {
                            return Err(INVALID_ARGUMENTS);
                        }
                    }
                    Err(_) => return Err(TOOL_FAILED),
                }
            }
            Err(_) => return Err(TOOL_FAILED),
        }
    }
    let parent = target.parent().ok_or(INVALID_ARGUMENTS)?;
    let temporary = parent.join(format!(".write-file-{}.tmp", Uuid::now_v7()));
    let result = (|| -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(content.as_bytes())?;
        drop(file);
        fs::rename(&temporary, &target)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
        return Err(TOOL_FAILED);
    }
    Ok(())
}

/// 只读列出工作区目录；目录不存在、越界或包含符号链接时返回稳定错误。
pub(crate) fn list_entries(
    root: &Path,
    relative: Option<&str>,
) -> Result<Vec<WorkspaceEntry>, WorkspaceError> {
    let parent = relative.map(str::trim).filter(|value| !value.is_empty());
    let directory = match parent {
        Some(path) => {
            let (resolved, metadata) = resolve_existing(root, path)?;
            if !metadata.is_dir() {
                return Err(WorkspaceError::InvalidPath);
            }
            resolved
        }
        None => root.to_path_buf(),
    };
    let read_dir = fs::read_dir(&directory).map_err(|_| WorkspaceError::Unavailable)?;
    let mut entries = Vec::new();
    for entry in read_dir.flatten() {
        if entries.len() >= MAX_LIST_ENTRIES {
            break;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let metadata = match fs::symlink_metadata(entry.path()) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        let is_dir = metadata.is_dir();
        if !is_dir && !metadata.is_file() {
            continue;
        }
        let path = match parent {
            Some(parent) => format!("{parent}/{name}"),
            None => name.clone(),
        };
        entries.push(WorkspaceEntry {
            name,
            path,
            is_dir,
            size: (!is_dir).then_some(metadata.len()),
        });
    }
    entries.sort_by(|left, right| {
        right
            .is_dir
            .cmp(&left.is_dir)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(entries)
}

/// 解析工作区内的普通文件为规范化绝对路径，用于用户发起的系统应用打开。
pub(crate) fn resolve_file(root: &Path, relative: &str) -> Result<PathBuf, WorkspaceError> {
    let (target, metadata) = resolve_existing(root, relative)?;
    if !metadata.is_file() {
        return Err(WorkspaceError::InvalidPath);
    }
    Ok(target)
}

/// 读取工作区内的 UTF-8 文本文件；二进制或超限文件返回结构化状态/错误。
pub(crate) fn read_file(root: &Path, relative: &str) -> Result<WorkspaceFile, WorkspaceError> {
    let (target, metadata) = resolve_existing(root, relative)?;
    if !metadata.is_file() {
        return Err(WorkspaceError::InvalidPath);
    }
    if metadata.len() > MAX_READ_FILE_BYTES as u64 {
        return Err(WorkspaceError::TooLarge);
    }
    let bytes = fs::read(&target).map_err(|_| WorkspaceError::Unavailable)?;
    if bytes.len() > MAX_READ_FILE_BYTES {
        return Err(WorkspaceError::TooLarge);
    }
    let bytes_len = bytes.len();
    match String::from_utf8(bytes) {
        Ok(text) => Ok(WorkspaceFile {
            path: relative.to_owned(),
            bytes: bytes_len,
            binary: false,
            text: Some(text),
        }),
        Err(_) => Ok(WorkspaceFile {
            path: relative.to_owned(),
            bytes: bytes_len,
            binary: true,
            text: None,
        }),
    }
}

fn resolve_existing(
    root: &Path,
    relative: &str,
) -> Result<(PathBuf, fs::Metadata), WorkspaceError> {
    let components = validate_relative_path(relative).map_err(|_| WorkspaceError::InvalidPath)?;
    let mut target = root.to_path_buf();
    for component in components {
        target.push(component);
        let metadata = fs::symlink_metadata(&target).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                WorkspaceError::NotFound
            } else {
                WorkspaceError::Unavailable
            }
        })?;
        if metadata.file_type().is_symlink() {
            return Err(WorkspaceError::InvalidPath);
        }
    }
    let canonical = fs::canonicalize(&target).map_err(|_| WorkspaceError::Unavailable)?;
    if !canonical.starts_with(root) {
        return Err(WorkspaceError::InvalidPath);
    }
    let metadata = fs::metadata(&canonical).map_err(|_| WorkspaceError::Unavailable)?;
    Ok((canonical, metadata))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempWorkspace {
        root: PathBuf,
    }

    impl TempWorkspace {
        fn new(label: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("soma-workspace-{label}-{}", Uuid::now_v7()));
            fs::create_dir_all(&path).unwrap();
            let root = canonical_root(&path).unwrap();
            Self { root }
        }
    }

    impl Drop for TempWorkspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn writes_nested_files_and_replaces_content() {
        let workspace = TempWorkspace::new("nested");
        write_file(&workspace.root, "notes/todo.txt", "hello").unwrap();
        assert_eq!(
            fs::read_to_string(workspace.root.join("notes/todo.txt")).unwrap(),
            "hello"
        );

        write_file(&workspace.root, "notes/todo.txt", "updated").unwrap();
        assert_eq!(
            fs::read_to_string(workspace.root.join("notes/todo.txt")).unwrap(),
            "updated"
        );
    }

    #[test]
    fn rejects_absolute_traversal_and_reserved_paths() {
        for path in [
            "",
            "/tmp/out.txt",
            "../out.txt",
            "notes/../../out.txt",
            "notes/",
            ".",
            "notes/..",
        ] {
            let arguments = json!({"path": path, "content": "x"});
            assert!(
                parse_write_file_arguments(&arguments).is_err(),
                "path should be rejected: {path:?}"
            );
        }
        assert!(parse_write_file_arguments(&json!({"path": "a.txt", "content": "x"})).is_ok());
    }

    #[test]
    fn rejects_content_over_the_limit() {
        let arguments = json!({
            "path": "big.txt",
            "content": "x".repeat(MAX_WRITE_FILE_BYTES + 1),
        });
        assert!(parse_write_file_arguments(&arguments).is_err());
    }

    #[test]
    fn rejects_unknown_or_missing_arguments() {
        assert!(parse_write_file_arguments(&json!({"path": "a.txt"})).is_err());
        assert!(parse_write_file_arguments(
            &json!({"path": "a.txt", "content": "", "extra": true})
        )
        .is_err());
        assert!(parse_write_file_arguments(&json!(["a.txt", "content"])).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_a_symlink_escape_through_a_subdirectory() {
        let workspace = TempWorkspace::new("symlink");
        let outside = TempWorkspace::new("outside");
        std::os::unix::fs::symlink(&outside.root, workspace.root.join("link")).unwrap();

        assert_eq!(
            write_file(&workspace.root, "link/escaped.txt", "bad"),
            Err(INVALID_ARGUMENTS)
        );
        assert!(!outside.root.join("escaped.txt").exists());
    }

    #[test]
    fn lists_directories_first_and_reads_bounded_text() {
        let workspace = TempWorkspace::new("read");
        fs::create_dir_all(workspace.root.join("notes/archive")).unwrap();
        fs::write(workspace.root.join("z.txt"), "zeta").unwrap();
        fs::write(workspace.root.join("notes/readme.md"), "# Notes").unwrap();

        let root_entries = list_entries(&workspace.root, None).unwrap();
        assert_eq!(root_entries[0].name, "notes");
        assert!(root_entries[0].is_dir);
        assert_eq!(root_entries[0].path, "notes");
        assert_eq!(root_entries[1].name, "z.txt");
        assert_eq!(root_entries[1].size, Some(4));

        let nested = list_entries(&workspace.root, Some("notes")).unwrap();
        assert_eq!(nested[0].path, "notes/archive");
        assert_eq!(nested[1].path, "notes/readme.md");

        let file = read_file(&workspace.root, "notes/readme.md").unwrap();
        assert_eq!(file.path, "notes/readme.md");
        assert!(!file.binary);
        assert_eq!(file.text.as_deref(), Some("# Notes"));
        assert_eq!(file.bytes, 7);
    }

    #[test]
    fn rejects_unsafe_missing_directories_and_oversized_reads() {
        let workspace = TempWorkspace::new("read-reject");
        fs::create_dir_all(workspace.root.join("dir")).unwrap();
        fs::write(
            workspace.root.join("big.txt"),
            vec![b'a'; MAX_READ_FILE_BYTES + 1],
        )
        .unwrap();
        fs::write(workspace.root.join("binary.bin"), [0xff, 0xfe, 0x00]).unwrap();

        for path in ["../outside", "/etc/passwd", "dir/../../x", "", "dir/"] {
            assert_eq!(
                read_file(&workspace.root, path),
                Err(WorkspaceError::InvalidPath),
                "{path}"
            );
        }
        assert_eq!(
            read_file(&workspace.root, "missing.txt"),
            Err(WorkspaceError::NotFound)
        );
        assert_eq!(
            read_file(&workspace.root, "dir"),
            Err(WorkspaceError::InvalidPath)
        );
        assert_eq!(
            read_file(&workspace.root, "big.txt"),
            Err(WorkspaceError::TooLarge)
        );
        let binary = read_file(&workspace.root, "binary.bin").unwrap();
        assert!(binary.binary);
        assert_eq!(binary.text, None);
        assert_eq!(binary.bytes, 3);
    }

    #[test]
    fn resolves_regular_files_and_rejects_other_targets() {
        let workspace = TempWorkspace::new("resolve");
        fs::create_dir_all(workspace.root.join("dir")).unwrap();
        fs::write(workspace.root.join("notes.txt"), "hello").unwrap();
        fs::write(workspace.root.join("dir/nested.txt"), "nested").unwrap();

        assert_eq!(
            resolve_file(&workspace.root, "notes.txt").unwrap(),
            workspace.root.join("notes.txt")
        );
        assert_eq!(
            resolve_file(&workspace.root, "dir/nested.txt").unwrap(),
            workspace.root.join("dir/nested.txt")
        );
        for path in ["../notes.txt", "/etc/passwd", "", "dir/"] {
            assert_eq!(
                resolve_file(&workspace.root, path),
                Err(WorkspaceError::InvalidPath),
                "{path}"
            );
        }
        assert_eq!(
            resolve_file(&workspace.root, "missing.txt"),
            Err(WorkspaceError::NotFound)
        );
        assert_eq!(
            resolve_file(&workspace.root, "dir"),
            Err(WorkspaceError::InvalidPath)
        );
    }

    #[cfg(unix)]
    #[test]
    fn resolve_file_rejects_symlinks() {
        let workspace = TempWorkspace::new("resolve-symlink");
        let outside = TempWorkspace::new("resolve-outside");
        fs::write(outside.root.join("secret.txt"), "secret").unwrap();
        std::os::unix::fs::symlink(
            outside.root.join("secret.txt"),
            workspace.root.join("secret-link.txt"),
        )
        .unwrap();

        assert_eq!(
            resolve_file(&workspace.root, "secret-link.txt"),
            Err(WorkspaceError::InvalidPath)
        );
    }

    #[cfg(unix)]
    #[test]
    fn read_and_list_skip_or_reject_symlinks() {
        let workspace = TempWorkspace::new("read-symlink");
        let outside = TempWorkspace::new("read-outside");
        fs::write(outside.root.join("secret.txt"), "secret").unwrap();
        std::os::unix::fs::symlink(&outside.root, workspace.root.join("link")).unwrap();
        std::os::unix::fs::symlink(
            outside.root.join("secret.txt"),
            workspace.root.join("secret-link.txt"),
        )
        .unwrap();

        assert_eq!(
            read_file(&workspace.root, "link/secret.txt"),
            Err(WorkspaceError::InvalidPath)
        );
        assert_eq!(
            read_file(&workspace.root, "secret-link.txt"),
            Err(WorkspaceError::InvalidPath)
        );
        assert_eq!(
            list_entries(&workspace.root, Some("link")),
            Err(WorkspaceError::InvalidPath)
        );
        assert!(list_entries(&workspace.root, None).unwrap().is_empty());
    }
}
