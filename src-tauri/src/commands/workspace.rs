use super::*;

pub(crate) const MAX_OPEN_WITH_APPLICATIONS: usize = 200;

/// 校验 Open With… 选择的应用包：必须是已存在的绝对 `.app` 目录，并规范化路径。
pub(crate) fn validate_application_bundle(path: &Path) -> Result<PathBuf, ()> {
    if path.as_os_str().is_empty() || !path.is_absolute() {
        return Err(());
    }
    let is_app = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("app"));
    if !is_app {
        return Err(());
    }
    let metadata = std::fs::metadata(path).map_err(|_| ())?;
    if !metadata.is_dir() {
        return Err(());
    }
    let canonical = std::fs::canonicalize(path).map_err(|_| ())?;
    if canonical.is_dir() {
        Ok(canonical)
    } else {
        Err(())
    }
}

/// 构造系统 opener 的参数列表；路径作为独立参数传递，不经过 shell，也不接受任意参数。
pub(crate) fn open_launch_args(target: &Path, application: Option<&Path>) -> Vec<OsString> {
    match application {
        Some(application) => vec![
            OsString::from("-a"),
            application.as_os_str().to_os_string(),
            target.as_os_str().to_os_string(),
        ],
        None => vec![target.as_os_str().to_os_string()],
    }
}

/// 使用 macOS LaunchServices 打开已校验的绝对路径。
pub(crate) fn launch_open(target: &Path, application: Option<&Path>) -> Result<(), ()> {
    #[cfg(target_os = "macos")]
    {
        let status = Command::new("/usr/bin/open")
            .args(open_launch_args(target, application))
            .status()
            .map_err(|_| ())?;
        if status.success() {
            Ok(())
        } else {
            Err(())
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (target, application);
        Err(())
    }
}

/// 扫描应用目录中的 `.app` 包，排序去重并限制数量；不跟随符号链接。
pub(crate) fn collect_open_with_applications(
    directories: &[PathBuf],
) -> Vec<OpenWithApplicationView> {
    let mut apps = Vec::new();
    let mut seen = HashSet::new();
    for directory in directories {
        let Ok(entries) = std::fs::read_dir(directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !file_name.to_ascii_lowercase().ends_with(".app") {
                continue;
            }
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                continue;
            }
            let Ok(canonical) = std::fs::canonicalize(&path) else {
                continue;
            };
            if !seen.insert(canonical.clone()) {
                continue;
            }
            let name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or(file_name)
                .to_owned();
            apps.push(OpenWithApplicationView {
                name,
                path: canonical.to_string_lossy().into_owned(),
            });
        }
    }
    apps.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left.path.cmp(&right.path))
    });
    apps.truncate(MAX_OPEN_WITH_APPLICATIONS);
    apps
}

/// 返回 Open With… 可选的已安装应用；目录不可读时忽略该目录。
#[tauri::command]
pub fn list_open_with_applications(state: State<'_, AppState>) -> Vec<OpenWithApplicationView> {
    let mut directories = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
        PathBuf::from("/System/Applications/Utilities"),
    ];
    if let Ok(home) = state.app_handle().path().home_dir() {
        directories.push(home.join("Applications"));
    }
    collect_open_with_applications(&directories)
}

/// 以系统默认应用打开工作区内的文件；用户发起，不接受 shell 拼接或任意参数。
#[tauri::command]
pub async fn open_workspace_file(
    state: State<'_, AppState>,
    path: String,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<(), UiError> {
    let session = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let target = state
        .host()
        .workspace_resolve_file_for(&session.scope, path.trim())
        .await
        .map_err(|error| ui_error(&state, &error))?;
    launch_open(&target, None).map_err(|_| open_unavailable_error(&state))
}

/// 用 Open With… 选择的应用打开工作区内的文件；应用必须是已存在的 `.app` 目录。
#[tauri::command]
pub async fn open_workspace_file_with(
    state: State<'_, AppState>,
    path: String,
    application: String,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<(), UiError> {
    let session = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let target = state
        .host()
        .workspace_resolve_file_for(&session.scope, path.trim())
        .await
        .map_err(|error| ui_error(&state, &error))?;
    let application = validate_application_bundle(Path::new(application.trim()))
        .map_err(|_| open_unavailable_error(&state))?;
    launch_open(&target, Some(&application)).map_err(|_| open_unavailable_error(&state))
}

#[tauri::command]
pub async fn workspace_list(
    state: State<'_, AppState>,
    path: Option<String>,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<Vec<WorkspaceEntryView>, UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    state
        .host()
        .workspace_list_for(&target.scope, path.as_deref())
        .await
        .map(|entries| {
            entries
                .into_iter()
                .map(|entry| WorkspaceEntryView {
                    name: entry.name,
                    path: entry.path,
                    is_dir: entry.is_dir,
                    size: entry.size,
                })
                .collect()
        })
        .map_err(|error| ui_error(&state, &error))
}

#[tauri::command]
pub async fn workspace_read(
    state: State<'_, AppState>,
    path: String,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<WorkspaceFileView, UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    state
        .host()
        .workspace_read_for(&target.scope, &path)
        .await
        .map(|file| WorkspaceFileView {
            path: file.path,
            bytes: file.bytes,
            binary: file.binary,
            text: file.text,
        })
        .map_err(|error| ui_error(&state, &error))
}
