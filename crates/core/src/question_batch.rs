use std::collections::{BTreeMap, HashSet};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::conversation::ConversationScope;
use crate::identity::{ProjectId, QuestionBatchId, TaskId};
use crate::question::{
    validate_question_content, QuestionOption, QuestionStoreError, MAX_QUESTION_ANSWER_BYTES,
    MAX_QUESTION_OPTION_ID_BYTES,
};

pub const MAX_BATCH_QUESTIONS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchQuestion {
    pub id: String,
    pub prompt: String,
    #[serde(default = "enabled")]
    pub required: bool,
    #[serde(default)]
    pub options: Vec<QuestionOption>,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_option_id: Option<String>,
    #[serde(default = "enabled")]
    pub allow_free_text: bool,
}

fn enabled() -> bool {
    true
}

pub fn normalize_questions(questions: &mut [BatchQuestion]) -> Result<(), QuestionStoreError> {
    if !(1..=MAX_BATCH_QUESTIONS).contains(&questions.len()) {
        return Err(QuestionStoreError::InvalidInput);
    }
    let mut ids = HashSet::new();
    for question in questions {
        question.id = question.id.trim().to_owned();
        question.prompt = question.prompt.trim().to_owned();
        for option in &mut question.options {
            option.normalize();
        }
        validate_question_content(
            &question.prompt,
            &question.options,
            question.allow_free_text,
        )?;
        if let Some(recommended) = &mut question.recommended_option_id {
            *recommended = recommended.trim().to_owned();
            let index = question
                .options
                .iter()
                .position(|option| option.id == *recommended)
                .ok_or(QuestionStoreError::InvalidInput)?;
            question.options[..=index].rotate_right(1);
        }
        if question.id.is_empty()
            || question.id.len() > MAX_QUESTION_OPTION_ID_BYTES
            || !question
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || !ids.insert(question.id.as_str())
            || (question.multi_select && question.options.is_empty())
        {
            return Err(QuestionStoreError::InvalidInput);
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum BatchAnswer {
    Answered {
        #[serde(default)]
        selected: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        custom: Option<String>,
    },
    Skipped,
}

pub type BatchAnswers = BTreeMap<String, BatchAnswer>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchStatus {
    Open,
    Submitted,
    Expired,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionBatch {
    pub batch_id: QuestionBatchId,
    pub scope: ConversationScope,
    pub project_id: Option<ProjectId>,
    pub origin_turn_id: TaskId,
    pub origin_message_id: Option<i64>,
    pub blocking: bool,
    pub questions: Vec<BatchQuestion>,
    pub status: BatchStatus,
    pub revision: u32,
    pub answers: BatchAnswers,
    pub created_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
}

impl QuestionBatch {
    pub fn new(
        scope: ConversationScope,
        project_id: Option<ProjectId>,
        origin_turn_id: TaskId,
        blocking: bool,
        mut questions: Vec<BatchQuestion>,
        now: DateTime<Utc>,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<Self, QuestionStoreError> {
        normalize_questions(&mut questions)?;
        if expires_at.is_some_and(|time| time <= now) {
            return Err(QuestionStoreError::InvalidInput);
        }
        Ok(Self {
            batch_id: Uuid::now_v7().into(),
            scope,
            project_id,
            origin_turn_id,
            origin_message_id: None,
            blocking,
            questions,
            status: BatchStatus::Open,
            revision: 0,
            answers: BatchAnswers::new(),
            created_at: now,
            expires_at,
        })
    }

    pub fn ensure_open(&self, revision: u32, now: DateTime<Utc>) -> Result<(), QuestionStoreError> {
        if self.status == BatchStatus::Expired
            || (self.status == BatchStatus::Open && self.expires_at.is_some_and(|time| time <= now))
        {
            return Err(QuestionStoreError::Expired);
        }
        if self.status != BatchStatus::Open {
            return Err(QuestionStoreError::NotPending);
        }
        if self.revision != revision {
            return Err(QuestionStoreError::Conflict);
        }
        Ok(())
    }

    pub fn normalize_answers(&self, answers: &mut BatchAnswers) -> Result<(), QuestionStoreError> {
        if answers.len() > self.questions.len() {
            return Err(QuestionStoreError::InvalidInput);
        }
        for (id, answer) in answers {
            let question = self
                .questions
                .iter()
                .find(|question| question.id == *id)
                .ok_or(QuestionStoreError::InvalidInput)?;
            let BatchAnswer::Answered { selected, custom } = answer else {
                continue;
            };
            if selected.len() > question.options.len()
                || (!question.multi_select && selected.len() > 1)
            {
                return Err(QuestionStoreError::InvalidInput);
            }
            let mut seen = HashSet::new();
            for id in selected.iter_mut() {
                *id = id.trim().to_owned();
                if !question.options.iter().any(|option| option.id == *id)
                    || !seen.insert(id.clone())
                {
                    return Err(QuestionStoreError::InvalidInput);
                }
            }
            *selected = question
                .options
                .iter()
                .filter(|option| seen.contains(&option.id))
                .map(|option| option.id.clone())
                .collect();
            *custom = custom
                .take()
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty());
            if (selected.is_empty() && custom.is_none())
                || custom.as_ref().is_some_and(|text| {
                    !question.allow_free_text
                        || text.len() > MAX_QUESTION_ANSWER_BYTES
                        || text.chars().any(char::is_control)
                })
            {
                return Err(QuestionStoreError::InvalidInput);
            }
        }
        Ok(())
    }

    pub fn reply(
        &self,
        mut answers: BatchAnswers,
    ) -> Result<QuestionBatchReply, QuestionStoreError> {
        self.normalize_answers(&mut answers)?;
        let items = self
            .questions
            .iter()
            .map(|question| {
                let answer = match answers.remove(&question.id) {
                    Some(answer) => answer,
                    None if question.required => return Err(QuestionStoreError::MissingRequired),
                    None => BatchAnswer::Skipped,
                };
                let labels = match &answer {
                    BatchAnswer::Answered { selected, .. } => question
                        .options
                        .iter()
                        .filter(|option| selected.contains(&option.id))
                        .map(|option| option.label.clone())
                        .collect(),
                    BatchAnswer::Skipped => Vec::new(),
                };
                Ok(BatchReplyItem {
                    id: question.id.clone(),
                    prompt: question.prompt.clone(),
                    answer,
                    option_labels: labels,
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(QuestionBatchReply {
            batch_id: self.batch_id,
            origin_turn_id: self.origin_turn_id,
            items,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchReplyItem {
    pub id: String,
    pub prompt: String,
    #[serde(flatten)]
    pub answer: BatchAnswer,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub option_labels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename = "user-question-reply")]
pub struct QuestionBatchReply {
    pub batch_id: QuestionBatchId,
    pub origin_turn_id: TaskId,
    pub items: Vec<BatchReplyItem>,
}

#[async_trait]
pub trait QuestionBatchStore: Send + Sync {
    async fn create_batch(&self, batch: QuestionBatch)
        -> Result<QuestionBatch, QuestionStoreError>;
    async fn list_batches(
        &self,
        scope: &ConversationScope,
        now: DateTime<Utc>,
    ) -> Result<Vec<QuestionBatch>, QuestionStoreError>;
    async fn save_batch(
        &self,
        scope: &ConversationScope,
        batch_id: QuestionBatchId,
        revision: u32,
        answers: BatchAnswers,
        now: DateTime<Utc>,
    ) -> Result<QuestionBatch, QuestionStoreError>;
}
