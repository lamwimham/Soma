use super::*;

#[tauri::command]
pub async fn memory_search(
    state: State<'_, AppState>,
    query: String,
    limit: Option<usize>,
    scope_kind: Option<String>,
    scope_id: Option<String>,
) -> Result<Vec<MemoryView>, UiError> {
    let limit = limit.unwrap_or(5).clamp(1, 100);
    let mut query = MemoryQuery::new(query.trim().to_owned(), limit).map_err(|_| UiError {
        code: "invalid_input".to_owned(),
        message: state.translator.translate("error.invalid_input", &[]),
    })?;
    let (scope_kind, scope_id) = parse_memory_scope(&state, scope_kind, scope_id)?;
    if let Some(scope_kind) = scope_kind {
        query = query.with_scope(scope_kind, scope_id);
    }
    let matches = state
        .host()
        .search_memory(query)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(matches
        .into_iter()
        .map(|matched| memory_view(matched.item))
        .collect())
}

#[tauri::command]
pub async fn memory_scope_options(
    state: State<'_, AppState>,
) -> Result<Vec<MemoryScopeOptionView>, UiError> {
    let options = state
        .host()
        .memory_scope_options()
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(options
        .into_iter()
        .map(|option| MemoryScopeOptionView {
            scope_kind: option.scope_kind.map(|kind| kind.as_str().to_owned()),
            scope_id: option.scope_id,
            name: option.name,
        })
        .collect())
}

#[tauri::command]
pub async fn memory_capture(
    state: State<'_, AppState>,
    content: String,
    kind: Option<String>,
    scope_kind: Option<String>,
    scope_id: Option<String>,
    sensitivity: Option<String>,
    source_ref: Option<String>,
) -> Result<MemoryView, UiError> {
    let kind = match kind.as_deref() {
        None => MemoryKind::Fact,
        Some(value) => MemoryKind::parse(value.trim()).ok_or_else(|| invalid_input(&state))?,
    };
    let sensitivity = match sensitivity.as_deref() {
        None => MemorySensitivity::Normal,
        Some(value) => {
            MemorySensitivity::parse(value.trim()).ok_or_else(|| invalid_input(&state))?
        }
    };
    let (scope_kind, scope_id) = parse_memory_scope(&state, scope_kind, scope_id)?;
    let scope_kind = scope_kind.unwrap_or(MemoryScopeKind::Global);
    let source_ref = source_ref
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let now = state
        .host()
        .current_time()
        .map_err(|error| ui_error(&state, &error))?;
    let draft = MemoryDraft::new(
        state.host().agent_did().clone(),
        kind,
        content.trim().to_owned(),
        MemoryProvenance::UserAuthored,
        now,
    )
    .with_scope(scope_kind, scope_id)
    .with_sensitivity(sensitivity)
    .with_source_ref(source_ref);
    let item = state
        .host()
        .capture_memory(draft)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(memory_view(item))
}

#[tauri::command]
pub async fn memory_inspect(
    state: State<'_, AppState>,
    memory_id: String,
) -> Result<MemoryView, UiError> {
    let id = parse_memory_id(&state, &memory_id)?;
    let item = state
        .host()
        .inspect_memory(id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(memory_view(item))
}

#[tauri::command]
pub async fn memory_update(
    state: State<'_, AppState>,
    memory_id: String,
    content: String,
    sensitivity: Option<String>,
) -> Result<MemoryView, UiError> {
    let id = parse_memory_id(&state, &memory_id)?;
    let sensitivity = match sensitivity.as_deref() {
        None | Some("normal") => MemorySensitivity::Normal,
        Some("sensitive") => MemorySensitivity::Sensitive,
        Some(_) => return Err(invalid_input(&state)),
    };
    let item = state
        .host()
        .update_memory(id, content.trim().to_owned(), sensitivity)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(memory_view(item))
}

#[tauri::command]
pub async fn memory_delete(state: State<'_, AppState>, memory_id: String) -> Result<(), UiError> {
    let id = parse_memory_id(&state, &memory_id)?;
    state
        .host()
        .delete_memory(id)
        .await
        .map_err(|error| ui_error(&state, &error))
}

#[tauri::command]
pub async fn memory_candidates(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<Vec<MemoryView>, UiError> {
    let limit = limit.unwrap_or(20).clamp(1, 100);
    let items = state
        .host()
        .list_memory_candidates(limit)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(items.into_iter().map(memory_view).collect())
}

#[tauri::command]
pub async fn memory_confirm(
    state: State<'_, AppState>,
    memory_id: String,
) -> Result<MemoryView, UiError> {
    let id = parse_memory_id(&state, &memory_id)?;
    let item = state
        .host()
        .confirm_memory(id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(memory_view(item))
}

#[tauri::command]
pub async fn memory_dismiss(
    state: State<'_, AppState>,
    memory_id: String,
) -> Result<MemoryView, UiError> {
    let id = parse_memory_id(&state, &memory_id)?;
    let item = state
        .host()
        .dismiss_memory(id)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(memory_view(item))
}

#[tauri::command]
pub async fn trip_contract() -> TripContract {
    agent_host::trip_contract()
}

#[tauri::command]
pub async fn trips_list(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<Vec<Trip>, UiError> {
    let limit = limit
        .unwrap_or(DEFAULT_TRIP_QUERY_LIMIT)
        .clamp(1, MAX_TRIP_QUERY_LIMIT);
    state
        .host()
        .list_trips(limit)
        .await
        .map_err(|error| ui_error(&state, &error))
}

#[tauri::command]
pub async fn trip_dossier(
    state: State<'_, AppState>,
    trip_id: String,
    limit: Option<usize>,
) -> Result<TripDossier, UiError> {
    let trip_id = parse_trip_id(&state, &trip_id)?;
    let limit = limit
        .unwrap_or(DEFAULT_TRIP_QUERY_LIMIT)
        .clamp(1, MAX_TRIP_QUERY_LIMIT);
    state
        .host()
        .trip_dossier(trip_id, limit)
        .await
        .map_err(|error| ui_error(&state, &error))
}

#[tauri::command]
pub async fn trip_update(
    state: State<'_, AppState>,
    input: TripOperation,
) -> Result<serde_json::Value, UiError> {
    state
        .host()
        .apply_trip_operation(input)
        .await
        .map(agent_app::trip::TripOperationResult::into_value)
        .map_err(|error| ui_error(&state, &error))
}

#[tauri::command]
pub async fn memory_export(
    state: State<'_, AppState>,
    scope_kind: Option<String>,
    scope_id: Option<String>,
) -> Result<Vec<MemoryView>, UiError> {
    let (scope_kind, scope_id) = parse_memory_scope(&state, scope_kind, scope_id)?;
    let items = state
        .host()
        .export_memory(scope_kind, scope_id, 100)
        .await
        .map_err(|error| ui_error(&state, &error))?;
    Ok(items.into_iter().map(memory_view).collect())
}

#[tauri::command]
pub async fn memory_forget(
    state: State<'_, AppState>,
    scope_kind: Option<String>,
    scope_id: Option<String>,
) -> Result<usize, UiError> {
    let (scope_kind, scope_id) = parse_memory_scope(&state, scope_kind, scope_id)?;
    state
        .host()
        .forget_memory(scope_kind, scope_id)
        .await
        .map_err(|error| ui_error(&state, &error))
}

pub(crate) fn parse_trip_id(state: &AppState, value: &str) -> Result<TripId, UiError> {
    Uuid::parse_str(value.trim())
        .map(TripId::from)
        .map_err(|_| invalid_input(state))
}

pub(crate) fn parse_memory_scope(
    state: &AppState,
    scope_kind: Option<String>,
    scope_id: Option<String>,
) -> Result<(Option<MemoryScopeKind>, Option<String>), UiError> {
    match (scope_kind, scope_id) {
        (None, None) => Ok((None, None)),
        (None, Some(_)) => Err(invalid_input(state)),
        (Some(kind), scope_id) => {
            let kind = MemoryScopeKind::parse(kind.trim())
                .filter(|kind| kind.is_addressable())
                .ok_or_else(|| invalid_input(state))?;
            let scope_id = scope_id
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty());
            match (kind, scope_id) {
                (MemoryScopeKind::Global, None) => Ok((Some(kind), None)),
                (MemoryScopeKind::Global, Some(_)) => Err(invalid_input(state)),
                (_, Some(id)) => Ok((Some(kind), Some(id))),
                (_, None) => Err(invalid_input(state)),
            }
        }
    }
}

pub(crate) fn parse_memory_id(state: &AppState, value: &str) -> Result<MemoryId, UiError> {
    Uuid::parse_str(value)
        .map(MemoryId::from)
        .map_err(|_| UiError {
            code: "invalid_input".to_owned(),
            message: state.translator.translate("error.invalid_input", &[]),
        })
}
