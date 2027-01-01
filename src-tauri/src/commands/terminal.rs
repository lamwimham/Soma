use super::*;

#[tauri::command]
pub async fn terminal_open(
    state: State<'_, AppState>,
    cols: Option<u16>,
    rows: Option<u16>,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<TerminalOpenedView, UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let opened = state
        .host()
        .open_terminal(&target.scope, Uuid::now_v7(), cols, rows)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(TerminalOpenedView {
        terminal_id: opened.terminal_id,
        cols: opened.cols,
        rows: opened.rows,
    })
}

#[tauri::command]
pub async fn terminal_read(
    state: State<'_, AppState>,
    terminal_id: String,
    cursor: u64,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<TerminalSnapshotView, UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let snapshot = state
        .host()
        .read_terminal(&target.scope, &terminal_id, cursor)
        .map_err(|error| ui_error(&state, &error))?;
    Ok(terminal_snapshot_view(snapshot))
}

#[tauri::command]
pub async fn terminal_input(
    state: State<'_, AppState>,
    terminal_id: String,
    data: String,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<(), UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    state
        .host()
        .input_terminal(&target.scope, Uuid::now_v7(), &terminal_id, &data)
        .await
        .map_err(|error| ui_error(&state, &error))
}

#[tauri::command]
pub async fn terminal_resize(
    state: State<'_, AppState>,
    terminal_id: String,
    cols: u16,
    rows: u16,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<(), UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    state
        .host()
        .resize_terminal(&target.scope, &terminal_id, cols, rows)
        .map_err(|error| ui_error(&state, &error))
}

#[tauri::command]
pub async fn terminal_close(
    state: State<'_, AppState>,
    terminal_id: String,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<(), UiError> {
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    state
        .host()
        .close_terminal(&target.scope, Uuid::now_v7(), &terminal_id)
        .await
        .map_err(|error| ui_error(&state, &error))
}
