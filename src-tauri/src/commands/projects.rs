use super::*;
use agent_app::project::{ProjectService, ProjectUseCaseError};

pub(crate) fn parse_project_uuid(state: &AppState, project_id: &str) -> Result<ProjectId, UiError> {
    Uuid::parse_str(project_id.trim())
        .map(ProjectId::from)
        .map_err(|_| invalid_input(state))
}

fn project_error(state: &AppState, error: ProjectUseCaseError<HostError>) -> UiError {
    match error {
        ProjectUseCaseError::InvalidInput => invalid_input(state),
        ProjectUseCaseError::Executor(error) => ui_error(state, &error),
    }
}

#[tauri::command]
pub async fn projects_overview(state: State<'_, AppState>) -> Result<ProjectOverviewView, UiError> {
    let host = state.host();
    let overview = ProjectService::overview(host.as_ref())
        .await
        .map_err(|error| project_error(&state, error))?;
    Ok(ProjectOverviewView {
        projects: overview
            .projects
            .into_iter()
            .map(|project| project_view(project, overview.default_project_id))
            .collect(),
        default_project_id: overview
            .default_project_id
            .map(|id| Uuid::from(id).to_string()),
    })
}

#[tauri::command]
pub async fn project_session(
    state: State<'_, AppState>,
    project_id: Option<String>,
) -> Result<ProjectSessionView, UiError> {
    let project_id = project_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| parse_project_uuid(&state, value))
        .transpose()?;
    let scope = state
        .host()
        .ensure_lead_session(project_id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(ProjectSessionView {
        project_id: project_id.map(|id| Uuid::from(id).to_string()),
        session_id: Uuid::from(scope.conversation_id).to_string(),
    })
}

#[tauri::command]
pub async fn create_project(
    state: State<'_, AppState>,
    name: String,
    summary: Option<String>,
    aliases: Option<Vec<String>>,
) -> Result<ProjectView, UiError> {
    let host = state.host();
    let created = ProjectService::create(
        host.as_ref(),
        name,
        summary.unwrap_or_default(),
        aliases.unwrap_or_default(),
    )
    .await
    .map_err(|error| project_error(&state, error))?;
    Ok(project_view(created.project, created.default_project_id))
}

#[tauri::command]
pub async fn update_project(
    state: State<'_, AppState>,
    project_id: String,
    name: String,
    summary: Option<String>,
    aliases: Option<Vec<String>>,
    status: Option<String>,
) -> Result<ProjectView, UiError> {
    let project_id = parse_project_uuid(&state, &project_id)?;
    let host = state.host();
    let updated = ProjectService::update(
        host.as_ref(),
        project_id,
        name,
        summary,
        aliases,
        status.as_deref(),
    )
    .await
    .map_err(|error| project_error(&state, error))?;
    Ok(project_view(updated.project, updated.default_project_id))
}

#[tauri::command]
pub async fn delete_project(state: State<'_, AppState>, project_id: String) -> Result<(), UiError> {
    let project_id = parse_project_uuid(&state, &project_id)?;
    let host = state.host();
    ProjectService::delete(host.as_ref(), project_id)
        .await
        .map_err(|error| project_error(&state, error))
}

#[tauri::command]
pub async fn duplicate_project(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<ProjectView, UiError> {
    let project_id = parse_project_uuid(&state, &project_id)?;
    let host = state.host();
    let created = ProjectService::duplicate(host.as_ref(), &state.translator, project_id)
        .await
        .map_err(|error| project_error(&state, error))?;
    Ok(project_view(created.project, created.default_project_id))
}

#[tauri::command]
pub async fn merge_projects(
    state: State<'_, AppState>,
    source_id: String,
    target_id: String,
) -> Result<ProjectView, UiError> {
    let source_id = parse_project_uuid(&state, &source_id)?;
    let target_id = parse_project_uuid(&state, &target_id)?;
    let host = state.host();
    let merged = ProjectService::merge(host.as_ref(), source_id, target_id)
        .await
        .map_err(|error| project_error(&state, error))?;
    Ok(project_view(merged.project, merged.default_project_id))
}
