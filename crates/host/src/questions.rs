use std::sync::Arc;

use agent_app::agent::AgentLoopConfig;
use agent_app::{Invocation, ToolContext, ToolExecutor, INVALID_ARGUMENTS, TOOL_FAILED};
use agent_core::conversation::ToolOutcome;
use agent_core::model::ModelToolDefinition;
use agent_core::project::{ProjectStore, SessionRole};
use agent_core::question::{
    QuestionKind, QuestionOption, QuestionSource, QuestionStore, UserQuestion,
    MAX_QUESTION_OPTIONS, MAX_QUESTION_OPTION_DESCRIPTION_BYTES, MAX_QUESTION_OPTION_ID_BYTES,
    MAX_QUESTION_OPTION_LABEL_BYTES, MAX_QUESTION_PROMPT_BYTES,
};
use agent_core::skill::SkillMetadata;
use agent_infra::local::SqliteAgentStore;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

pub(crate) const ASK_QUESTION_TOOL: &str = "ask_question";
pub(crate) const ASK_QUESTION_ACTION: &str = "question.ask";
pub(crate) const ASK_QUESTION_RESOURCE: &str = "question/pending";

pub(crate) fn ask_question_definition() -> ModelToolDefinition {
    ModelToolDefinition {
        name: ASK_QUESTION_TOOL.to_owned(),
        description: "Ask the user a clarification or choice question in this conversation. Use this when you need a preference, missing detail, or decision before continuing. The question is saved and shown to the user; after calling it, wait for the user's answer instead of guessing. Options are optional for free-text clarification questions; choice questions require at least one option. Never ask for secrets or credentials.".to_owned(),
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["prompt"],
            "properties": {
                "prompt": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": MAX_QUESTION_PROMPT_BYTES,
                    "description": "The question shown to the user."
                },
                "kind": {
                    "type": "string",
                    "enum": ["clarification", "choice"],
                    "description": "Defaults to choice when options are present, otherwise clarification."
                },
                "options": {
                    "type": "array",
                    "maxItems": MAX_QUESTION_OPTIONS,
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "required": ["id", "label"],
                        "properties": {
                            "id": {"type": "string", "minLength": 1, "maxLength": MAX_QUESTION_OPTION_ID_BYTES},
                            "label": {"type": "string", "minLength": 1, "maxLength": MAX_QUESTION_OPTION_LABEL_BYTES},
                            "description": {"type": "string", "maxLength": MAX_QUESTION_OPTION_DESCRIPTION_BYTES}
                        }
                    }
                },
                "allow_free_text": {
                    "type": "boolean",
                    "description": "Whether the user may enter text in addition to options. Defaults to true."
                },
                "blocking": {
                    "type": "boolean",
                    "description": "Whether the question should block normal composition until answered or skipped. Defaults to true."
                }
            }
        }),
    }
}

struct ParsedQuestion {
    kind: QuestionKind,
    prompt: String,
    options: Vec<QuestionOption>,
    allow_free_text: bool,
    blocking: bool,
}

fn parse_arguments(arguments: &Value) -> Result<ParsedQuestion, &'static str> {
    let object = arguments.as_object().ok_or(INVALID_ARGUMENTS)?;
    if object.keys().any(|key| {
        !["prompt", "kind", "options", "allow_free_text", "blocking"].contains(&key.as_str())
    }) {
        return Err(INVALID_ARGUMENTS);
    }
    let prompt = object
        .get("prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty())
        .ok_or(INVALID_ARGUMENTS)?;
    if prompt.len() > MAX_QUESTION_PROMPT_BYTES || prompt.chars().any(char::is_control) {
        return Err(INVALID_ARGUMENTS);
    }
    let mut options = Vec::new();
    if let Some(value) = object.get("options") {
        let values = value.as_array().ok_or(INVALID_ARGUMENTS)?;
        if values.len() > MAX_QUESTION_OPTIONS {
            return Err(INVALID_ARGUMENTS);
        }
        for value in values {
            let item = value.as_object().ok_or(INVALID_ARGUMENTS)?;
            if item
                .keys()
                .any(|key| !["id", "label", "description"].contains(&key.as_str()))
            {
                return Err(INVALID_ARGUMENTS);
            }
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .ok_or(INVALID_ARGUMENTS)?;
            let label = item
                .get("label")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|label| !label.is_empty())
                .ok_or(INVALID_ARGUMENTS)?;
            if id.len() > MAX_QUESTION_OPTION_ID_BYTES
                || label.len() > MAX_QUESTION_OPTION_LABEL_BYTES
                || id.chars().any(char::is_control)
                || label.chars().any(char::is_control)
            {
                return Err(INVALID_ARGUMENTS);
            }
            let description = match item.get("description") {
                Some(Value::String(text)) => {
                    let text = text.trim();
                    if text.len() > MAX_QUESTION_OPTION_DESCRIPTION_BYTES
                        || text.chars().any(char::is_control)
                    {
                        return Err(INVALID_ARGUMENTS);
                    }
                    (!text.is_empty()).then(|| text.to_owned())
                }
                Some(_) => return Err(INVALID_ARGUMENTS),
                None => None,
            };
            options.push(QuestionOption {
                id: id.to_owned(),
                label: label.to_owned(),
                description,
            });
        }
    }
    let kind = match object.get("kind") {
        Some(value) => QuestionKind::parse(value.as_str().ok_or(INVALID_ARGUMENTS)?)
            .ok_or(INVALID_ARGUMENTS)?,
        None if options.is_empty() => QuestionKind::Clarification,
        None => QuestionKind::Choice,
    };
    let allow_free_text = match object.get("allow_free_text") {
        Some(value) => value.as_bool().ok_or(INVALID_ARGUMENTS)?,
        None => true,
    };
    let blocking = match object.get("blocking") {
        Some(value) => value.as_bool().ok_or(INVALID_ARGUMENTS)?,
        None => true,
    };
    if options.is_empty() && !allow_free_text {
        return Err(INVALID_ARGUMENTS);
    }
    Ok(ParsedQuestion {
        kind,
        prompt: prompt.to_owned(),
        options,
        allow_free_text,
        blocking,
    })
}

pub(crate) struct AskQuestionExecutor {
    store: SqliteAgentStore,
    clock: Arc<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync>,
}

impl AskQuestionExecutor {
    pub(crate) fn new(
        store: SqliteAgentStore,
        clock: Arc<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync>,
    ) -> Self {
        Self { store, clock }
    }
}

#[async_trait]
impl ToolExecutor for AskQuestionExecutor {
    fn prepare(
        &self,
        arguments: &Value,
        _config: &AgentLoopConfig,
    ) -> Result<Invocation, &'static str> {
        parse_arguments(arguments)?;
        Ok(Invocation::External {
            name: ASK_QUESTION_TOOL.to_owned(),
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
        if name != ASK_QUESTION_TOOL {
            return error(TOOL_FAILED);
        }
        let parsed = match parse_arguments(arguments) {
            Ok(parsed) => parsed,
            Err(code) => return error(code),
        };
        let Some(now) = (self.clock)() else {
            return error(TOOL_FAILED);
        };
        let assignment = match self.store.session_assignment(context.scope).await {
            Ok(assignment) => assignment,
            Err(_) => return error(TOOL_FAILED),
        };
        let project_id = assignment.and_then(|assignment| assignment.project_id);
        let source = match assignment.map(|assignment| assignment.role) {
            Some(SessionRole::Worker) => QuestionSource::Worker,
            _ => QuestionSource::Lead,
        };
        let question = match UserQuestion::new(
            context.agent_did.clone(),
            project_id,
            context.scope.conversation_id,
            Some(context.task_id),
            source,
            parsed.kind,
            parsed.prompt,
            parsed.options,
            parsed.allow_free_text,
            parsed.blocking,
            None,
            now,
        ) {
            Ok(question) => question,
            Err(_) => return error(INVALID_ARGUMENTS),
        };
        match self.store.create_question(question).await {
            Ok(question) => ToolOutcome::Result {
                value: json!({
                    "question_id": Uuid::from(question.question_id).to_string(),
                    "status": question.status.as_str(),
                    "blocking": question.blocking,
                }),
            },
            Err(_) => error(TOOL_FAILED),
        }
    }
}

fn error(code: &'static str) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.to_owned(),
    }
}
