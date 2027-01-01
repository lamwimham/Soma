use super::*;

#[tauri::command]
pub fn list_skills(state: State<'_, AppState>) -> Vec<SkillView> {
    skill_views(&state)
}

#[tauri::command]
pub fn refresh_skills(state: State<'_, AppState>) -> Result<Vec<SkillView>, UiError> {
    state
        .host()
        .refresh_skills()
        .map_err(|error| skill_error(&state, &error))?;
    Ok(skill_views(&state))
}

/// 仅按调用者指定技能读取正文；目录中的来源校验与摘要比对由宿主完成。
#[tauri::command]
pub async fn skill_content(
    state: State<'_, AppState>,
    skill_id: String,
    scope: Option<String>,
) -> Result<SkillContentView, UiError> {
    let id = SkillId::try_from(skill_id).map_err(|_| {
        skill_error(
            &state,
            &HostError::SkillResolve(SkillResolveError::NotFound),
        )
    })?;
    let scope = match scope.as_deref() {
        Some("user") => Some(SkillScope::User),
        Some("project") => Some(SkillScope::Project),
        None => None,
        Some(_) => return Err(invalid_input(&state)),
    };
    let loaded = state
        .host()
        .load_skill(&id, scope)
        .await
        .map_err(|error| skill_error(&state, &error))?;
    Ok(SkillContentView {
        id: loaded.metadata.id.as_str().to_owned(),
        name: loaded.metadata.name,
        description: loaded.metadata.description,
        version: loaded.metadata.version,
        scope: skill_scope_label(loaded.metadata.scope).to_owned(),
        content_digest: loaded.metadata.content_digest,
        content: loaded.content,
    })
}
