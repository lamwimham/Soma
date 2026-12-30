use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::conversation::ConversationScope;
use crate::identity::{AgentDid, ConversationId, ProjectId, QuestionId, TaskId};

pub const MAX_QUESTION_PROMPT_BYTES: usize = 4096;
pub const MAX_QUESTION_OPTIONS: usize = 8;
pub const MAX_QUESTION_OPTION_ID_BYTES: usize = 64;
pub const MAX_QUESTION_OPTION_LABEL_BYTES: usize = 160;
pub const MAX_QUESTION_OPTION_DESCRIPTION_BYTES: usize = 512;
pub const MAX_QUESTION_ANSWER_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionSource {
    Lead,
    Worker,
    System,
}

impl QuestionSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lead => "lead",
            Self::Worker => "worker",
            Self::System => "system",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "lead" => Some(Self::Lead),
            "worker" => Some(Self::Worker),
            "system" => Some(Self::System),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionKind {
    Clarification,
    Choice,
}

impl QuestionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clarification => "clarification",
            Self::Choice => "choice",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "clarification" => Some(Self::Clarification),
            "choice" => Some(Self::Choice),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionStatus {
    Pending,
    Answered,
    Declined,
    Expired,
    Cancelled,
}

impl QuestionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Answered => "answered",
            Self::Declined => "declined",
            Self::Expired => "expired",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "answered" => Some(Self::Answered),
            "declined" => Some(Self::Declined),
            "expired" => Some(Self::Expired),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl QuestionOption {
    pub(crate) fn normalize(&mut self) {
        self.id = self.id.trim().to_owned();
        self.label = self.label.trim().to_owned();
        self.description = self
            .description
            .take()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
    }
}

pub(crate) fn validate_question_content(
    prompt: &str,
    options: &[QuestionOption],
    allow_free_text: bool,
) -> Result<(), QuestionStoreError> {
    let prompt = prompt.trim();
    if prompt.is_empty()
        || prompt.len() > MAX_QUESTION_PROMPT_BYTES
        || prompt.chars().any(char::is_control)
    {
        return Err(QuestionStoreError::InvalidInput);
    }
    if options.len() > MAX_QUESTION_OPTIONS {
        return Err(QuestionStoreError::InvalidInput);
    }
    let mut ids = std::collections::HashSet::new();
    for option in options {
        if option.id.is_empty()
            || option.id.len() > MAX_QUESTION_OPTION_ID_BYTES
            || option.id.chars().any(char::is_control)
            || !ids.insert(option.id.as_str())
        {
            return Err(QuestionStoreError::InvalidInput);
        }
        if option.label.trim().is_empty()
            || option.label.len() > MAX_QUESTION_OPTION_LABEL_BYTES
            || option.label.chars().any(char::is_control)
        {
            return Err(QuestionStoreError::InvalidInput);
        }
        if option.description.as_deref().is_some_and(|description| {
            description.len() > MAX_QUESTION_OPTION_DESCRIPTION_BYTES
                || description.chars().any(char::is_control)
        }) {
            return Err(QuestionStoreError::InvalidInput);
        }
    }
    if options.is_empty() && !allow_free_text {
        return Err(QuestionStoreError::InvalidInput);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionAnswer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestionResolution {
    Answer(QuestionAnswer),
    Skip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename = "user-question-reply")]
pub struct QuestionReply {
    pub question_id: QuestionId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin_turn_id: Option<TaskId>,
    pub prompt: String,
    #[serde(flatten)]
    pub outcome: QuestionReplyOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum QuestionReplyOutcome {
    Answered {
        answer: QuestionAnswer,
        #[serde(skip_serializing_if = "Option::is_none")]
        option_label: Option<String>,
    },
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserQuestion {
    pub question_id: QuestionId,
    pub agent_did: AgentDid,
    pub project_id: Option<ProjectId>,
    pub conversation_id: ConversationId,
    pub turn_id: Option<TaskId>,
    pub origin_message_id: Option<i64>,
    pub source: QuestionSource,
    pub kind: QuestionKind,
    pub prompt: String,
    pub options: Vec<QuestionOption>,
    pub allow_free_text: bool,
    pub blocking: bool,
    pub status: QuestionStatus,
    pub answer: Option<QuestionAnswer>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub answered_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub consumed_at: Option<DateTime<Utc>>,
}

impl UserQuestion {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        agent_did: AgentDid,
        project_id: Option<ProjectId>,
        conversation_id: ConversationId,
        turn_id: Option<TaskId>,
        source: QuestionSource,
        kind: QuestionKind,
        prompt: impl Into<String>,
        options: Vec<QuestionOption>,
        allow_free_text: bool,
        blocking: bool,
        expires_at: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Result<Self, QuestionStoreError> {
        let prompt = prompt.into().trim().to_owned();
        let mut options = options;
        for option in &mut options {
            option.normalize();
        }
        let question = Self {
            question_id: QuestionId::from(Uuid::now_v7()),
            agent_did,
            project_id,
            conversation_id,
            turn_id,
            origin_message_id: None,
            source,
            kind,
            prompt,
            options,
            allow_free_text,
            blocking,
            status: QuestionStatus::Pending,
            answer: None,
            created_at: now,
            updated_at: now,
            answered_at: None,
            expires_at,
            consumed_at: None,
        };
        question.validate()?;
        Ok(question)
    }

    pub fn validate(&self) -> Result<(), QuestionStoreError> {
        validate_question_content(&self.prompt, &self.options, self.allow_free_text)?;
        if self.kind == QuestionKind::Choice && self.options.is_empty() {
            return Err(QuestionStoreError::InvalidInput);
        }
        if self
            .expires_at
            .is_some_and(|expires| expires <= self.created_at)
        {
            return Err(QuestionStoreError::InvalidInput);
        }
        match self.status {
            QuestionStatus::Pending => {
                if self.answer.is_some() || self.answered_at.is_some() || self.consumed_at.is_some()
                {
                    return Err(QuestionStoreError::InvalidInput);
                }
            }
            QuestionStatus::Answered => {
                let Some(answer) = &self.answer else {
                    return Err(QuestionStoreError::InvalidInput);
                };
                self.validate_answer(answer)?;
                if self.answered_at.is_none() {
                    return Err(QuestionStoreError::InvalidInput);
                }
            }
            QuestionStatus::Declined | QuestionStatus::Expired | QuestionStatus::Cancelled => {
                if self.answered_at.is_some() && self.status == QuestionStatus::Declined {
                    return Err(QuestionStoreError::InvalidInput);
                }
            }
        }
        if self.consumed_at.is_some()
            && !matches!(
                self.status,
                QuestionStatus::Answered | QuestionStatus::Declined
            )
        {
            return Err(QuestionStoreError::InvalidInput);
        }
        Ok(())
    }

    pub fn validate_answer(&self, answer: &QuestionAnswer) -> Result<(), QuestionStoreError> {
        let option = answer
            .option_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if let Some(option_id) = option {
            if !self.options.iter().any(|option| option.id == option_id) {
                return Err(QuestionStoreError::InvalidInput);
            }
        }
        let text = answer
            .text
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if let Some(text) = text {
            if !self.allow_free_text
                || text.len() > MAX_QUESTION_ANSWER_BYTES
                || text.chars().any(char::is_control)
            {
                return Err(QuestionStoreError::InvalidInput);
            }
        }
        if option.is_none() && text.is_none() {
            return Err(QuestionStoreError::InvalidInput);
        }
        Ok(())
    }

    pub fn is_expired(&self, now: DateTime<Utc>) -> bool {
        self.status == QuestionStatus::Pending
            && self.expires_at.is_some_and(|expires| expires <= now)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum QuestionStoreError {
    #[error("question was not found")]
    NotFound,
    #[error("question input is invalid")]
    InvalidInput,
    #[error("question is no longer pending")]
    NotPending,
    #[error("question has expired")]
    Expired,
    #[error("question answers changed in another view")]
    Conflict,
    #[error("a required question is unresolved")]
    MissingRequired,
    #[error("local question storage is unavailable")]
    Unavailable,
}

#[async_trait]
pub trait QuestionStore: Send + Sync {
    async fn create_question(
        &self,
        question: UserQuestion,
    ) -> Result<UserQuestion, QuestionStoreError>;

    async fn get_question(
        &self,
        agent_did: &AgentDid,
        question_id: QuestionId,
    ) -> Result<UserQuestion, QuestionStoreError>;

    async fn list_questions(
        &self,
        scope: &ConversationScope,
        include_resolved: bool,
        now: DateTime<Utc>,
    ) -> Result<Vec<UserQuestion>, QuestionStoreError>;

    async fn answer_question(
        &self,
        agent_did: &AgentDid,
        question_id: QuestionId,
        answer: QuestionAnswer,
        now: DateTime<Utc>,
    ) -> Result<UserQuestion, QuestionStoreError>;

    async fn decline_question(
        &self,
        agent_did: &AgentDid,
        question_id: QuestionId,
        now: DateTime<Utc>,
    ) -> Result<UserQuestion, QuestionStoreError>;

    async fn cancel_question(
        &self,
        agent_did: &AgentDid,
        question_id: QuestionId,
        now: DateTime<Utc>,
    ) -> Result<UserQuestion, QuestionStoreError>;

    async fn expire_questions(
        &self,
        agent_did: &AgentDid,
        now: DateTime<Utc>,
    ) -> Result<usize, QuestionStoreError>;

    async fn cancel_questions_for_scope(
        &self,
        scope: &ConversationScope,
        now: DateTime<Utc>,
    ) -> Result<usize, QuestionStoreError>;

    async fn cancel_questions_for_project(
        &self,
        agent_did: &AgentDid,
        project_id: ProjectId,
        now: DateTime<Utc>,
    ) -> Result<usize, QuestionStoreError>;

    async fn consume_answered_questions(
        &self,
        scope: &ConversationScope,
        now: DateTime<Utc>,
    ) -> Result<Vec<UserQuestion>, QuestionStoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time() -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).unwrap()
    }

    fn agent() -> AgentDid {
        AgentDid::try_from("did:web:local.soma".to_owned()).unwrap()
    }

    fn option(id: &str, label: &str) -> QuestionOption {
        QuestionOption {
            id: id.to_owned(),
            label: label.to_owned(),
            description: None,
        }
    }

    #[test]
    fn validates_question_fields_and_answers() {
        let question = UserQuestion::new(
            agent(),
            None,
            ConversationId::from(Uuid::from_u128(1)),
            Some(TaskId::from(Uuid::from_u128(2))),
            QuestionSource::Lead,
            QuestionKind::Choice,
            " Which city? ",
            vec![option("tokyo", "Tokyo"), option("kyoto", "Kyoto")],
            true,
            true,
            None,
            time(),
        )
        .unwrap();
        assert_eq!(question.prompt, "Which city?");
        assert!(question
            .validate_answer(&QuestionAnswer {
                option_id: Some("kyoto".into()),
                text: None
            })
            .is_ok());
        assert!(question
            .validate_answer(&QuestionAnswer {
                option_id: Some("osaka".into()),
                text: None
            })
            .is_err());
        assert!(question
            .validate_answer(&QuestionAnswer {
                option_id: None,
                text: Some("Osaka".into())
            })
            .is_ok());
        assert!(question
            .validate_answer(&QuestionAnswer {
                option_id: None,
                text: None
            })
            .is_err());

        let no_free_text = UserQuestion::new(
            agent(),
            None,
            ConversationId::from(Uuid::from_u128(1)),
            None,
            QuestionSource::Lead,
            QuestionKind::Choice,
            "Pick one",
            vec![option("a", "A")],
            false,
            true,
            None,
            time(),
        )
        .unwrap();
        assert!(no_free_text
            .validate_answer(&QuestionAnswer {
                option_id: Some("a".into()),
                text: Some("extra".into())
            })
            .is_err());
        assert!(UserQuestion::new(
            agent(),
            None,
            ConversationId::from(Uuid::from_u128(1)),
            None,
            QuestionSource::Lead,
            QuestionKind::Choice,
            "No options",
            Vec::new(),
            true,
            true,
            None,
            time(),
        )
        .is_err());
        assert!(UserQuestion::new(
            agent(),
            None,
            ConversationId::from(Uuid::from_u128(1)),
            None,
            QuestionSource::Lead,
            QuestionKind::Clarification,
            "Expired",
            Vec::new(),
            true,
            true,
            Some(time()),
            time(),
        )
        .is_err());
    }

    #[test]
    fn question_parses_statuses_and_detects_expiry() {
        assert_eq!(
            QuestionStatus::parse("pending"),
            Some(QuestionStatus::Pending)
        );
        assert_eq!(
            QuestionStatus::parse("answered"),
            Some(QuestionStatus::Answered)
        );
        assert_eq!(
            QuestionStatus::parse("declined"),
            Some(QuestionStatus::Declined)
        );
        assert_eq!(
            QuestionStatus::parse("expired"),
            Some(QuestionStatus::Expired)
        );
        assert_eq!(
            QuestionStatus::parse("cancelled"),
            Some(QuestionStatus::Cancelled)
        );
        assert_eq!(QuestionStatus::parse("other"), None);
        let question = UserQuestion::new(
            agent(),
            Some(ProjectId::from(Uuid::from_u128(3))),
            ConversationId::from(Uuid::from_u128(1)),
            None,
            QuestionSource::Lead,
            QuestionKind::Clarification,
            "When?",
            Vec::new(),
            true,
            false,
            Some(time() + chrono::TimeDelta::seconds(10)),
            time(),
        )
        .unwrap();
        assert!(!question.is_expired(time()));
        assert!(question.is_expired(time() + chrono::TimeDelta::seconds(10)));
    }
}
