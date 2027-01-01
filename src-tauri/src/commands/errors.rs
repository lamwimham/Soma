use super::*;

pub(crate) fn open_unavailable_error(state: &AppState) -> UiError {
    UiError {
        code: "workspace_open_unavailable".to_owned(),
        message: state
            .translator
            .translate("error.workspace_open_unavailable", &[]),
    }
}

pub(crate) fn target_error(state: &AppState, error: TargetError) -> UiError {
    match error {
        TargetError::InvalidInput => invalid_input(state),
        TargetError::Project(error) => ui_error(state, &HostError::Project(error)),
    }
}

pub(crate) fn retry_error(state: &AppState, error: RetryError) -> UiError {
    match error {
        RetryError::InvalidInput => invalid_input(state),
        RetryError::Conversation(error) => ui_error(state, &HostError::Conversation(error)),
    }
}

pub(crate) fn execution_in_progress(state: &AppState) -> UiError {
    UiError {
        code: "execution_in_progress".to_owned(),
        message: state
            .translator
            .translate("error.execution_in_progress", &[]),
    }
}

pub(crate) fn session_error(state: &AppState, error: SessionError<HostError>) -> UiError {
    match error {
        SessionError::ExecutionInProgress => execution_in_progress(state),
        SessionError::Executor(error) => ui_error(state, &error),
    }
}

pub(crate) fn mcp_command_error(state: &AppState) -> UiError {
    UiError {
        code: "mcp_error".to_owned(),
        message: state.translator.translate("ui.mcp.error", &[]),
    }
}

pub(crate) fn skill_error(state: &AppState, error: &HostError) -> UiError {
    let (code, key) = match error {
        HostError::SkillResolve(SkillResolveError::NotFound) => {
            ("skill_not_found", "skill.not_found")
        }
        HostError::SkillResolve(SkillResolveError::Ambiguous) => {
            ("skill_duplicate", "skill.duplicate")
        }
        HostError::SkillLoad(SkillLoadError::SourceChanged) => ("skill_changed", "skill.changed"),
        HostError::SkillLoad(_) => ("skill_unavailable", "ui.skills.load_failed"),
        _ => ("skill_unavailable", "ui.skills.refresh_failed"),
    };
    UiError {
        code: code.to_owned(),
        message: state.translator.translate(key, &[]),
    }
}

pub(crate) fn ui_error(state: &AppState, error: &HostError) -> UiError {
    let (code, key) = match error {
        HostError::Loop(AgentLoopError::Provider(provider)) => match provider {
            ModelProviderError::ProviderUnavailable => {
                ("provider_unavailable", "error.provider_unavailable")
            }
            ModelProviderError::CredentialUnavailable => {
                ("credential_unavailable", "error.credential_unavailable")
            }
            ModelProviderError::InvalidRequest(_) | ModelProviderError::InvalidResponse(_) => {
                ("invalid_input", "error.invalid_input")
            }
            ModelProviderError::UnsupportedCapability => ("invalid_input", "error.invalid_input"),
            ModelProviderError::ContextOverflow => ("context_overflow", "error.context_overflow"),
            ModelProviderError::ResponseTooLarge => ("response_limit", "error.response_limit"),
        },
        HostError::Loop(AgentLoopError::ExecutionInProgress)
        | HostError::Loop(AgentLoopError::Store(ConversationStoreError::ActiveExecution)) => {
            ("execution_in_progress", "error.execution_in_progress")
        }
        HostError::Loop(AgentLoopError::RoundLimit) => ("round_limit", "error.round_limit"),
        HostError::Loop(AgentLoopError::ResponseLimit) => {
            ("response_limit", "error.response_limit")
        }
        HostError::Loop(AgentLoopError::ContextBudget) => {
            ("context_budget", "error.context_budget")
        }
        HostError::Loop(AgentLoopError::EmptyReply) => ("empty_reply", "error.empty_reply"),
        HostError::Loop(AgentLoopError::Store(ConversationStoreError::Unavailable))
        | HostError::Conversation(ConversationStoreError::Unavailable) => {
            ("storage_unavailable", "error.storage_unavailable")
        }
        HostError::Loop(AgentLoopError::ModelDenied(_)) => ("model_denied", "error.model_denied"),
        HostError::Loop(AgentLoopError::HookDenied { code, .. }) => (*code, "error.hook_denied"),
        HostError::Denied => ("policy_denied", "error.policy_denied"),
        HostError::Terminal(error) => match error {
            TerminalError::PermissionDenied => ("permission_denied", "error.permission_denied"),
            TerminalError::NotFound => ("terminal_not_found", "error.terminal_not_found"),
            TerminalError::InvalidInput => ("invalid_input", "error.invalid_input"),
            TerminalError::LimitReached => {
                ("terminal_limit_reached", "error.terminal_limit_reached")
            }
            TerminalError::Closed => ("terminal_closed", "error.terminal_closed"),
            TerminalError::Unavailable => ("terminal_unavailable", "error.terminal_unavailable"),
        },
        HostError::Audit(_) => ("audit_unavailable", "error.audit_unavailable"),
        HostError::Mcp(_) => ("mcp_error", "ui.mcp.error"),
        HostError::Workspace(agent_host::WorkspaceError::InvalidPath) => {
            ("workspace_invalid_path", "error.workspace_invalid_path")
        }
        HostError::Workspace(agent_host::WorkspaceError::Overlap) => {
            ("workspace_overlap", "error.workspace_overlap")
        }
        HostError::Workspace(agent_host::WorkspaceError::NotFound) => {
            ("workspace_not_found", "error.workspace_not_found")
        }
        HostError::Workspace(agent_host::WorkspaceError::TooLarge) => {
            ("workspace_too_large", "error.workspace_too_large")
        }
        HostError::Workspace(agent_host::WorkspaceError::Unavailable) => {
            ("workspace_unavailable", "error.workspace_unavailable")
        }
        HostError::Workspace(agent_host::WorkspaceError::Changed) => {
            ("workspace_changed", "error.workspace_changed")
        }
        HostError::Question(QuestionStoreError::NotFound) => {
            ("question_not_found", "error.question_not_found")
        }
        HostError::Question(QuestionStoreError::NotPending) => {
            ("question_not_pending", "error.question_not_pending")
        }
        HostError::Question(QuestionStoreError::Expired) => {
            ("question_expired", "error.question_expired")
        }
        HostError::Question(QuestionStoreError::InvalidInput) => {
            ("invalid_input", "error.invalid_input")
        }
        HostError::Question(QuestionStoreError::Conflict) => {
            ("question_conflict", "error.question_conflict")
        }
        HostError::Question(QuestionStoreError::MissingRequired) => (
            "question_missing_required",
            "error.question_missing_required",
        ),
        HostError::Question(QuestionStoreError::Unavailable) => {
            ("storage_unavailable", "error.storage_unavailable")
        }
        HostError::Project(ProjectStoreError::NotFound) => {
            ("project_not_found", "error.project_not_found")
        }
        HostError::Project(ProjectStoreError::InvalidInput) => {
            ("project_invalid", "error.project_invalid")
        }
        HostError::Project(ProjectStoreError::Archived) => {
            ("project_archived", "error.project_archived")
        }
        HostError::Project(ProjectStoreError::Unavailable) => {
            ("project_unavailable", "error.project_unavailable")
        }
        HostError::Memory(MemoryServiceError::Store(MemoryStoreError::NotFound)) => {
            ("memory_not_found", "error.memory_not_found")
        }
        HostError::Memory(
            MemoryServiceError::InvalidTransition | MemoryServiceError::InvalidSupersession,
        ) => (
            "memory_invalid_transition",
            "error.memory_invalid_transition",
        ),
        HostError::Memory(MemoryServiceError::Item(_) | MemoryServiceError::Query(_)) => {
            ("invalid_input", "error.invalid_input")
        }
        HostError::Trip(error) => trip_error_ipc(error),
        _ => ("generic", "error.generic"),
    };
    UiError {
        code: code.to_owned(),
        message: state.translator.translate(key, &[]),
    }
}

pub(crate) fn invalid_input(state: &AppState) -> UiError {
    UiError {
        code: "invalid_input".to_owned(),
        message: state.translator.translate("error.invalid_input", &[]),
    }
}
