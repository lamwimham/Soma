use super::*;

/// 用户对未决派发给出的确认结果；由前端在核对目标状态后提交。
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DispatchResolution {
    Completed { value: serde_json::Value },
    NotExecuted,
    Unknown,
}

pub(crate) fn resolution_outcome(resolution: DispatchResolution) -> ToolOutcome {
    match resolution {
        DispatchResolution::Completed { value } => ToolOutcome::Result { value },
        DispatchResolution::NotExecuted => ToolOutcome::Error {
            code: agent_app::NOT_EXECUTED.to_owned(),
        },
        DispatchResolution::Unknown => ToolOutcome::Error {
            code: agent_app::UNKNOWN_OUTCOME.to_owned(),
        },
    }
}

pub(crate) fn parse_execution_id(
    state: &AppState,
    execution_id: &str,
) -> Result<ExecutionId, UiError> {
    Uuid::parse_str(execution_id)
        .map(ExecutionId::from)
        .map_err(|_| invalid_input(state))
}

/// 列出一次执行的派发记录（pending 与已确认），供恢复界面展示。
#[tauri::command]
pub async fn dispatches(
    state: State<'_, AppState>,
    execution_id: String,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<Vec<DispatchView>, UiError> {
    let execution = parse_execution_id(&state, &execution_id)?;
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    let records = state
        .host()
        .dispatches(&target.scope, execution)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(records.into_iter().map(dispatch_view).collect())
}

/// 用用户确认的结果解决一个未决派发，并返回更新后的记录列表。
#[tauri::command]
pub async fn resolve_dispatch(
    state: State<'_, AppState>,
    execution_id: String,
    call_id: String,
    resolution: DispatchResolution,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<Vec<DispatchView>, UiError> {
    let execution = parse_execution_id(&state, &execution_id)?;
    if call_id.trim().is_empty() {
        return Err(invalid_input(&state));
    }
    let target = resolve_target(&state, session_id.as_deref(), project_id.as_deref()).await?;
    state
        .host()
        .resolve_dispatch(
            &target.scope,
            execution,
            &call_id,
            resolution_outcome(resolution),
        )
        .await
        .map_err(|error| ui_error(&state, &error))?;
    let records = state
        .host()
        .dispatches(&target.scope, execution)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(records.into_iter().map(dispatch_view).collect())
}
