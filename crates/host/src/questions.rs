use std::sync::Arc;

use agent_app::agent::AgentLoopConfig;
use agent_app::{
    Invocation, ToolContext, ToolExecutor, INVALID_ARGUMENTS, PERMISSION_DENIED, TOOL_FAILED,
};
use agent_core::conversation::ToolOutcome;
use agent_core::model::ModelToolDefinition;
use agent_core::project::{ProjectStore, SessionRole};
use agent_core::question::{
    QuestionKind, QuestionOption, QuestionSource, QuestionStore, UserQuestion,
    MAX_QUESTION_OPTIONS, MAX_QUESTION_OPTION_DESCRIPTION_BYTES, MAX_QUESTION_OPTION_ID_BYTES,
    MAX_QUESTION_OPTION_LABEL_BYTES, MAX_QUESTION_PROMPT_BYTES,
};
use agent_core::question_batch::{
    normalize_questions, BatchQuestion, QuestionBatch, QuestionBatchStore, MAX_BATCH_QUESTIONS,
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
    let id = json!({"type": "string", "minLength": 1, "maxLength": MAX_QUESTION_OPTION_ID_BYTES});
    let prompt = json!({"type": "string", "minLength": 1, "maxLength": MAX_QUESTION_PROMPT_BYTES});
    let options = json!({
        "type": "array",
        "maxItems": MAX_QUESTION_OPTIONS,
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["id", "label"],
            "properties": {
                "id": id,
                "label": {"type": "string", "minLength": 1, "maxLength": MAX_QUESTION_OPTION_LABEL_BYTES},
                "description": {"type": "string", "maxLength": MAX_QUESTION_OPTION_DESCRIPTION_BYTES}
            }
        }
    });
    ModelToolDefinition {
        name: ASK_QUESTION_TOOL.to_owned(),
        description: "Ask for needed user input. Use questions for independent details the user can answer separately, or prompt for a single question. After opening a card, wait for the user's submission. Never ask for secrets or credentials.".to_owned(),
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "oneOf": [{"required": ["prompt"]}, {"required": ["questions"]}],
            "properties": {
                "prompt": prompt,
                "kind": {"type": "string", "enum": ["clarification", "choice"]},
                "options": options,
                "allow_free_text": {"type": "boolean", "default": true},
                "blocking": {"type": "boolean", "default": true, "description": "Require the user to handle the card before composing a normal message."},
                "questions": {
                    "type": "array", "minItems": 1, "maxItems": MAX_BATCH_QUESTIONS,
                    "items": {
                        "type": "object", "additionalProperties": false, "required": ["id", "prompt"],
                        "properties": {
                            "id": {"type": "string", "minLength": 1, "maxLength": MAX_QUESTION_OPTION_ID_BYTES, "pattern": "^[A-Za-z0-9_-]+$"},
                            "prompt": prompt,
                            "required": {"type": "boolean", "default": true},
                            "options": options,
                            "multi_select": {"type": "boolean", "default": false},
                            "recommended_option_id": id,
                            "allow_free_text": {"type": "boolean", "default": true}
                        }
                    }
                }
            }
        }),
    }
}

struct BatchArguments {
    questions: Vec<BatchQuestion>,
    blocking: bool,
}

enum AskArguments {
    Single(ParsedQuestion),
    Batch(BatchArguments),
}

fn parse_arguments(arguments: &Value) -> Result<AskArguments, &'static str> {
    if let Some(value) = arguments.get("questions") {
        let object = arguments.as_object().ok_or(INVALID_ARGUMENTS)?;
        if object
            .keys()
            .any(|key| key != "questions" && key != "blocking")
        {
            return Err(INVALID_ARGUMENTS);
        }
        let mut questions: Vec<BatchQuestion> =
            serde_json::from_value(value.clone()).map_err(|_| INVALID_ARGUMENTS)?;
        normalize_questions(&mut questions).map_err(|_| INVALID_ARGUMENTS)?;
        let blocking = match object.get("blocking") {
            Some(value) => value.as_bool().ok_or(INVALID_ARGUMENTS)?,
            None => true,
        };
        Ok(AskArguments::Batch(BatchArguments {
            questions,
            blocking,
        }))
    } else {
        parse_single(arguments).map(AskArguments::Single)
    }
}

struct ParsedQuestion {
    kind: QuestionKind,
    prompt: String,
    options: Vec<QuestionOption>,
    allow_free_text: bool,
    blocking: bool,
}

fn parse_single(arguments: &Value) -> Result<ParsedQuestion, &'static str> {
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
    fn waits_for_user_input(&self, outcome: &ToolOutcome) -> bool {
        matches!(outcome, ToolOutcome::Result { value } if value.get("batch_id").is_some())
    }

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
        if assignment.is_some_and(|assignment| assignment.role == SessionRole::Worker) {
            return error(PERMISSION_DENIED);
        }
        let project_id = assignment.and_then(|assignment| assignment.project_id);
        let parsed = match parsed {
            AskArguments::Single(question) => question,
            AskArguments::Batch(arguments) => {
                let batch = match QuestionBatch::new(
                    context.scope.clone(),
                    project_id,
                    context.task_id,
                    arguments.blocking,
                    arguments.questions,
                    now,
                    None,
                ) {
                    Ok(batch) => batch,
                    Err(_) => return error(INVALID_ARGUMENTS),
                };
                return match self.store.create_batch(batch).await {
                    Ok(batch) => ToolOutcome::Result {
                        value: json!({
                            "batch_id": batch.batch_id,
                            "question_ids": batch.questions.iter().map(|question| &question.id).collect::<Vec<_>>(),
                            "status": "open",
                            "blocking": batch.blocking
                        }),
                    },
                    Err(_) => error(TOOL_FAILED),
                };
            }
        };
        let question = match UserQuestion::new(
            context.agent_did.clone(),
            project_id,
            context.scope.conversation_id,
            Some(context.task_id),
            QuestionSource::Lead,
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
