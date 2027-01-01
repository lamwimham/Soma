use super::*;

/// 列出已配置的 MCP 服务器状态与就绪目录。
#[tauri::command]
pub fn mcp_servers(state: State<'_, AppState>) -> Vec<McpServerView> {
    mcp_views(&state.host())
}

/// 启动时 `mcp.json` 未通过校验时返回 true；界面只展示通用错误，不暴露文件内容或路径。
#[tauri::command]
pub fn mcp_config_error(state: State<'_, AppState>) -> bool {
    state.mcp_config_error()
}

#[tauri::command]
pub async fn mcp_connect(
    state: State<'_, AppState>,
    server_id: String,
) -> Result<Vec<McpServerView>, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    let host = state.host();
    host.mcp_connect(&id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_views(&host))
}

#[tauri::command]
pub async fn mcp_disconnect(
    state: State<'_, AppState>,
    server_id: String,
) -> Result<Vec<McpServerView>, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    let host = state.host();
    host.mcp_disconnect(&id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_views(&host))
}

#[tauri::command]
pub async fn mcp_reconnect(
    state: State<'_, AppState>,
    server_id: String,
) -> Result<Vec<McpServerView>, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    let host = state.host();
    host.mcp_reconnect(&id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_views(&host))
}

#[tauri::command]
pub async fn mcp_enable(
    state: State<'_, AppState>,
    server_id: String,
) -> Result<Vec<McpServerView>, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    crate::mcp_config::set_enabled(state.data_directory(), &id, true)
        .map_err(|_| mcp_command_error(&state))?;
    let host = state.host();
    host.mcp_enable(&id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_views(&host))
}

#[tauri::command]
pub async fn mcp_disable(
    state: State<'_, AppState>,
    server_id: String,
) -> Result<Vec<McpServerView>, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    crate::mcp_config::set_enabled(state.data_directory(), &id, false)
        .map_err(|_| mcp_command_error(&state))?;
    let host = state.host();
    host.mcp_disable(&id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_views(&host))
}

#[tauri::command]
pub async fn mcp_remove(
    state: State<'_, AppState>,
    server_id: String,
) -> Result<Vec<McpServerView>, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    crate::mcp_config::remove_server(state.data_directory(), &id)
        .map_err(|_| mcp_command_error(&state))?;
    let host = state.host();
    host.mcp_remove(&id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_views(&host))
}

/// 经 `mcp.read` 授权读取一个已声明的 MCP 资源。
#[tauri::command]
pub async fn mcp_read_resource(
    state: State<'_, AppState>,
    server_id: String,
    uri: String,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<McpResourceView, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let host = state.host();
    let content = host
        .mcp_read_resource(&target.scope, Uuid::now_v7(), &id, &uri)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_resource_view(content))
}

/// 经 `mcp.read` 授权取得一个已声明的 MCP prompt。
#[tauri::command]
pub async fn mcp_get_prompt(
    state: State<'_, AppState>,
    server_id: String,
    name: String,
    arguments: Option<serde_json::Value>,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<McpPromptView, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    let arguments = arguments.unwrap_or_else(|| serde_json::json!({}));
    if !arguments.is_object() {
        return Err(invalid_input(&state));
    }
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let host = state.host();
    let prompt = host
        .mcp_get_prompt(&target.scope, Uuid::now_v7(), &id, &name, arguments)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_prompt_view(prompt))
}

/// 经 `mcp.read` 授权按需加载一个已声明的远端 Skill。
#[tauri::command]
pub async fn mcp_load_remote_skill(
    state: State<'_, AppState>,
    server_id: String,
    name: String,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<McpLoadedSkillView, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let host = state.host();
    let skill = host
        .mcp_load_remote_skill(&target.scope, Uuid::now_v7(), &id, &name)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_loaded_skill_view(skill))
}

/// 经 `mcp.read` 授权读取远端 Skill 清单中列出的文件。
#[tauri::command]
pub async fn mcp_read_remote_skill_file(
    state: State<'_, AppState>,
    server_id: String,
    name: String,
    path: String,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<McpSkillFileView, UiError> {
    let id = mcp_server_id(&state, server_id.trim())?;
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let host = state.host();
    let file = host
        .mcp_read_remote_skill_file(&target.scope, Uuid::now_v7(), &id, &name, &path)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(mcp_skill_file_view(file))
}

pub(crate) fn mcp_server_id(state: &AppState, value: &str) -> Result<McpServerId, UiError> {
    McpServerId::try_from(value).map_err(|_| mcp_command_error(state))
}
