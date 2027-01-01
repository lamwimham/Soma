use super::*;

#[tauri::command]
pub fn bootstrap(state: State<'_, AppState>) -> Bootstrap {
    bootstrap_view(&state)
}

#[tauri::command]
pub fn set_permission_mode(
    state: State<'_, AppState>,
    mode: PermissionMode,
) -> Result<(), UiError> {
    state
        .set_permission_mode(mode)
        .map_err(|error| ui_error(&state, &error))
}

/// UI 启动目录：无参数文案静态渲染；带占位符的文案保留模板供前端格式化。
pub(crate) fn bootstrap_messages(translator: &Translator) -> BTreeMap<String, String> {
    let mut messages = BTreeMap::new();
    for key in UI_KEYS {
        let value = match translator.translate_strict(key, &[]) {
            Ok(rendered) => rendered,
            Err(CatalogError::MissingArgument) => translator
                .template_text(key)
                .unwrap_or_else(|| (*key).to_owned()),
            Err(_) => translator.translate(key, &[]),
        };
        messages.insert((*key).to_owned(), value);
    }
    messages
}

pub(crate) fn bootstrap_view(state: &AppState) -> Bootstrap {
    Bootstrap {
        agent_did: state.conversation.agent_did.as_str().to_owned(),
        conversation_id: Uuid::from(state.conversation.conversation_id).to_string(),
        locale: state.translator.active_locale().as_str().to_owned(),
        messages: bootstrap_messages(&state.translator),
        skills: skill_views(state),
        provider: state.provider(),
        permission_mode: state.permission_mode(),
        workspace_root: state.workspace_root().to_string_lossy().into_owned(),
    }
}

/// 打开系统文件夹选择器；取消时返回 None，不改变当前工作区。
#[tauri::command]
pub async fn choose_workspace_folder(
    state: State<'_, AppState>,
) -> Result<Option<String>, UiError> {
    let title = state.translator.translate("ui.workspace.choose_title", &[]);
    let mut picker = state.app_handle().dialog().file().set_title(title);
    let current = state.workspace_root();
    if current.is_dir() {
        picker = picker.set_directory(&current);
    }
    match picker.blocking_pick_folder() {
        None => Ok(None),
        Some(folder) => folder
            .into_path()
            .map(|path| Some(path.to_string_lossy().into_owned()))
            .map_err(|_| UiError {
                code: "workspace_invalid_path".to_owned(),
                message: state
                    .translator
                    .translate("error.workspace_invalid_path", &[]),
            }),
    }
}

/// 切换工作区根目录并重建宿主运行时；先校验路径，空闲时才允许切换。
#[tauri::command]
pub async fn set_workspace_root(
    state: State<'_, AppState>,
    path: String,
) -> Result<Bootstrap, UiError> {
    state
        .set_workspace_root(std::path::Path::new(path.trim()))
        .map_err(|error| match error {
            HostError::Workspace(agent_host::WorkspaceError::InvalidPath) => UiError {
                code: "workspace_invalid_path".to_owned(),
                message: state
                    .translator
                    .translate("error.workspace_invalid_path", &[]),
            },
            HostError::Workspace(agent_host::WorkspaceError::Overlap) => UiError {
                code: "workspace_overlap".to_owned(),
                message: state.translator.translate("error.workspace_overlap", &[]),
            },
            HostError::Workspace(agent_host::WorkspaceError::NotFound) => UiError {
                code: "workspace_not_found".to_owned(),
                message: state.translator.translate("error.workspace_not_found", &[]),
            },
            HostError::Workspace(agent_host::WorkspaceError::Unavailable) => UiError {
                code: "workspace_unavailable".to_owned(),
                message: state
                    .translator
                    .translate("error.workspace_unavailable", &[]),
            },
            HostError::Workspace(agent_host::WorkspaceError::Changed) => UiError {
                code: "workspace_changed".to_owned(),
                message: state.translator.translate("error.workspace_changed", &[]),
            },
            _ => UiError {
                code: "invalid_input".to_owned(),
                message: state
                    .translator
                    .translate("error.execution_in_progress", &[]),
            },
        })?;
    Ok(bootstrap_view(&state))
}

#[tauri::command]
pub fn translate(
    state: State<'_, AppState>,
    key: String,
    args: Option<BTreeMap<String, String>>,
) -> String {
    let args = args.unwrap_or_default();
    let arguments = args
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect::<Vec<_>>();
    state.translator.translate(&key, &arguments)
}

/// 首启配置：验证模型配置、写入本地凭据/非秘密配置并替换运行时。
#[tauri::command(rename_all = "snake_case")]
pub async fn configure_provider(
    state: State<'_, AppState>,
    input: ProviderInput,
) -> Result<Bootstrap, UiError> {
    state.configure_provider(input).map_err(|_| UiError {
        code: "invalid_input".to_owned(),
        message: state.translator.translate("ui.setup.error_connect", &[]),
    })?;
    Ok(bootstrap_view(&state))
}

/// 开发回显 provider：仅本次运行有效，供无模型端点的本地验证。
#[tauri::command]
pub async fn use_development_provider(state: State<'_, AppState>) -> Result<Bootstrap, UiError> {
    state.use_development_provider().map_err(|_| UiError {
        code: "invalid_input".to_owned(),
        message: state.translator.translate("ui.setup.error_connect", &[]),
    })?;
    Ok(bootstrap_view(&state))
}
