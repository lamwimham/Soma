use agent_core::conversation::ConversationScope;
use agent_core::identity::{AgentDid, ConversationId, ProjectId, QuestionId, TaskId};
use agent_core::question::{
    QuestionAnswer, QuestionKind, QuestionOption, QuestionReply, QuestionReplyOutcome,
    QuestionResolution, QuestionSource, QuestionStatus, QuestionStore, QuestionStoreError,
    UserQuestion,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use uuid::Uuid;

use super::{question_batch, SqliteAgentStore};

const QUESTION_COLUMNS: &str = "agent_did, question_id, project_id, conversation_id, turn_id, source, kind, prompt, options, allow_free_text, blocking, status, answer, created_at, updated_at, answered_at, expires_at, consumed_at,
    (SELECT input_message_id FROM tasks t WHERE t.agent_did = user_questions.agent_did
      AND t.conversation_id = user_questions.conversation_id AND t.task_id = user_questions.turn_id)";

#[async_trait]
impl QuestionStore for SqliteAgentStore {
    async fn create_question(
        &self,
        question: UserQuestion,
    ) -> Result<UserQuestion, QuestionStoreError> {
        question.validate()?;
        let question = question.clone();
        self.run(unavailable, move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| unavailable())?;
            insert_question(&tx, &question)?;
            tx.commit().map_err(|_| unavailable())?;
            Ok(question)
        })
        .await
    }

    async fn get_question(
        &self,
        agent_did: &AgentDid,
        question_id: QuestionId,
    ) -> Result<UserQuestion, QuestionStoreError> {
        let agent_did = agent_did.clone();
        self.read(unavailable, move |connection| {
            get_question_in(connection, &agent_did, question_id)
        })
        .await
    }

    async fn list_questions(
        &self,
        scope: &ConversationScope,
        include_resolved: bool,
        now: DateTime<Utc>,
    ) -> Result<Vec<UserQuestion>, QuestionStoreError> {
        let scope = scope.clone();
        self.run(unavailable, move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| unavailable())?;
            expire_questions_in(&tx, &scope.agent_did, now)?;
            let mut statement = tx
                .prepare(&format!(
                    "SELECT {QUESTION_COLUMNS} FROM user_questions
                 WHERE agent_did = ?1 AND conversation_id = ?2 AND (?3 OR status = 'pending')
                 ORDER BY (status = 'pending') DESC, seq DESC LIMIT 100"
                ))
                .map_err(|_| unavailable())?;
            let rows = statement
                .query_map(
                    params![
                        scope.agent_did.as_str(),
                        Uuid::from(scope.conversation_id).to_string(),
                        include_resolved
                    ],
                    read_question,
                )
                .map_err(|_| unavailable())?;
            let questions = rows
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| unavailable())?;
            drop(statement);
            tx.commit().map_err(|_| unavailable())?;
            Ok(questions)
        })
        .await
    }

    async fn answer_question(
        &self,
        agent_did: &AgentDid,
        question_id: QuestionId,
        answer: QuestionAnswer,
        now: DateTime<Utc>,
    ) -> Result<UserQuestion, QuestionStoreError> {
        let agent_did = agent_did.clone();
        self.run(unavailable, move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| unavailable())?;
            let question = get_question_in(&tx, &agent_did, question_id)?;
            if question.status != QuestionStatus::Pending {
                return Err(QuestionStoreError::NotPending);
            }
            if question.is_expired(now) {
                let mut expired = question;
                expired.status = QuestionStatus::Expired;
                expired.updated_at = now;
                update_question(&tx, &expired)?;
                tx.commit().map_err(|_| unavailable())?;
                return Err(QuestionStoreError::Expired);
            }
            let mut answered = question;
            apply_resolution(&mut answered, QuestionResolution::Answer(answer), now)?;
            update_question(&tx, &answered)?;
            tx.commit().map_err(|_| unavailable())?;
            Ok(answered)
        })
        .await
    }

    async fn decline_question(
        &self,
        agent_did: &AgentDid,
        question_id: QuestionId,
        now: DateTime<Utc>,
    ) -> Result<UserQuestion, QuestionStoreError> {
        let agent_did = agent_did.clone();
        self.run(unavailable, move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| unavailable())?;
            let mut question = get_question_in(&tx, &agent_did, question_id)?;
            if question.status != QuestionStatus::Pending {
                return Err(QuestionStoreError::NotPending);
            }
            if question.is_expired(now) {
                question.status = QuestionStatus::Expired;
                question.updated_at = now;
                update_question(&tx, &question)?;
                tx.commit().map_err(|_| unavailable())?;
                return Err(QuestionStoreError::Expired);
            }
            apply_resolution(&mut question, QuestionResolution::Skip, now)?;
            update_question(&tx, &question)?;
            tx.commit().map_err(|_| unavailable())?;
            Ok(question)
        })
        .await
    }

    async fn cancel_question(
        &self,
        agent_did: &AgentDid,
        question_id: QuestionId,
        now: DateTime<Utc>,
    ) -> Result<UserQuestion, QuestionStoreError> {
        let agent_did = agent_did.clone();
        self.run(unavailable, move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| unavailable())?;
            let mut question = get_question_in(&tx, &agent_did, question_id)?;
            let cancellable = question.status == QuestionStatus::Pending
                || (question.status == QuestionStatus::Answered && question.consumed_at.is_none());
            if !cancellable {
                return Err(QuestionStoreError::NotPending);
            }
            question.status = QuestionStatus::Cancelled;
            question.updated_at = now;
            update_question(&tx, &question)?;
            tx.commit().map_err(|_| unavailable())?;
            Ok(question)
        })
        .await
    }

    async fn expire_questions(
        &self,
        agent_did: &AgentDid,
        now: DateTime<Utc>,
    ) -> Result<usize, QuestionStoreError> {
        let agent_did = agent_did.clone();
        self.run(unavailable, move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| unavailable())?;
            let count = expire_questions_in(&tx, &agent_did, now)?;
            tx.commit().map_err(|_| unavailable())?;
            Ok(count)
        })
        .await
    }

    async fn cancel_questions_for_scope(
        &self,
        scope: &ConversationScope,
        now: DateTime<Utc>,
    ) -> Result<usize, QuestionStoreError> {
        let scope = scope.clone();
        self.run(unavailable, move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| unavailable())?;
            let changed = tx
                .execute(
                    "UPDATE user_questions
                     SET status = 'cancelled', updated_at = ?1
                     WHERE agent_did = ?2 AND conversation_id = ?3
                       AND status IN ('pending', 'answered') AND consumed_at IS NULL",
                    params![
                        now.to_rfc3339(),
                        scope.agent_did.as_str(),
                        Uuid::from(scope.conversation_id).to_string()
                    ],
                )
                .map_err(|_| unavailable())?;
            let cancelled_batches = tx
                .execute(
                    "UPDATE question_batches SET status = 'cancelled'
                 WHERE agent_did = ?1 AND status = 'open' AND conversation_id = ?2",
                    params![
                        scope.agent_did.as_str(),
                        Uuid::from(scope.conversation_id).to_string()
                    ],
                )
                .map_err(|_| unavailable())?;
            tx.commit().map_err(|_| unavailable())?;
            Ok(changed + cancelled_batches)
        })
        .await
    }

    async fn cancel_questions_for_project(
        &self,
        agent_did: &AgentDid,
        project_id: ProjectId,
        now: DateTime<Utc>,
    ) -> Result<usize, QuestionStoreError> {
        let agent_did = agent_did.clone();
        self.run(unavailable, move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| unavailable())?;
            let count = cancel_project_questions(&tx, &agent_did, project_id, now)?;
            tx.commit().map_err(|_| unavailable())?;
            Ok(count)
        })
        .await
    }

    async fn consume_answered_questions(
        &self,
        scope: &ConversationScope,
        now: DateTime<Utc>,
    ) -> Result<Vec<UserQuestion>, QuestionStoreError> {
        let scope = scope.clone();
        self.run(unavailable, move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| unavailable())?;
            let questions = consume_answered_in(&tx, &scope, now, i64::MAX)?;
            tx.commit().map_err(|_| unavailable())?;
            Ok(questions)
        })
        .await
    }
}

/// 在调用方事务内取消项目关联会话的待处理/未交付提问与开放批次。
pub(super) fn cancel_project_questions(
    connection: &Connection,
    agent_did: &AgentDid,
    project_id: ProjectId,
    now: DateTime<Utc>,
) -> Result<usize, QuestionStoreError> {
    let project = Uuid::from(project_id).to_string();
    let changed = connection
        .execute(
            "UPDATE user_questions
             SET status = 'cancelled', updated_at = ?1
             WHERE agent_did = ?2
               AND status IN ('pending', 'answered') AND consumed_at IS NULL
               AND (
                   project_id = ?3 OR conversation_id IN (
                       SELECT conversation_id FROM conversations
                       WHERE agent_did = ?2 AND project_id = ?3
                   )
               )",
            params![now.to_rfc3339(), agent_did.as_str(), project],
        )
        .map_err(|_| unavailable())?;
    let cancelled_batches = question_batch::cancel_for_project(connection, agent_did, project_id)?;
    Ok(changed + cancelled_batches)
}

pub(super) fn resolve_for_turn(
    tx: &Connection,
    scope: &ConversationScope,
    question_id: QuestionId,
    resolution: &QuestionResolution,
    now: DateTime<Utc>,
) -> Result<QuestionReply, QuestionStoreError> {
    let mut question = get_question_in(tx, &scope.agent_did, question_id)?;
    if question.conversation_id != scope.conversation_id
        || question.source == QuestionSource::Worker
    {
        return Err(QuestionStoreError::NotFound);
    }
    ensure_lead_assignment(tx, scope, question.project_id)?;
    match question.status {
        QuestionStatus::Expired => return Err(QuestionStoreError::Expired),
        QuestionStatus::Pending if question.is_expired(now) => {
            return Err(QuestionStoreError::Expired)
        }
        QuestionStatus::Pending => {}
        _ => return Err(QuestionStoreError::NotPending),
    }

    apply_resolution(&mut question, resolution.clone(), now)?;
    question.consumed_at = Some(now);
    update_question(tx, &question)?;
    reply_for(question)
}

pub(super) fn ensure_lead_assignment(
    connection: &Connection,
    scope: &ConversationScope,
    project_id: Option<ProjectId>,
) -> Result<(), QuestionStoreError> {
    let available: bool = connection
        .query_row(
            "SELECT EXISTS(
            SELECT 1 FROM conversations c
            LEFT JOIN projects p ON p.agent_did = c.agent_did AND p.project_id = c.project_id
            WHERE c.agent_did = ?1 AND c.conversation_id = ?2 AND c.role = 'lead'
              AND c.project_id IS ?3 AND (c.project_id IS NULL OR p.status <> 'archived')
        )",
            params![
                scope.agent_did.as_str(),
                Uuid::from(scope.conversation_id).to_string(),
                project_id.map(|id| Uuid::from(id).to_string())
            ],
            |row| row.get(0),
        )
        .map_err(|_| unavailable())?;
    if !available {
        return Err(QuestionStoreError::NotFound);
    }
    Ok(())
}

pub(super) fn consume_answered_in(
    tx: &Connection,
    scope: &ConversationScope,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<UserQuestion>, QuestionStoreError> {
    let mut statement = tx
        .prepare(&format!(
            "SELECT {QUESTION_COLUMNS} FROM user_questions
             WHERE agent_did = ?1 AND conversation_id = ?2
               AND status = 'answered' AND consumed_at IS NULL
             ORDER BY created_at, seq LIMIT ?3"
        ))
        .map_err(|_| unavailable())?;
    let mut questions = statement
        .query_map(
            params![
                scope.agent_did.as_str(),
                Uuid::from(scope.conversation_id).to_string(),
                limit
            ],
            read_question,
        )
        .map_err(|_| unavailable())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| unavailable())?;
    for question in &mut questions {
        question.consumed_at = Some(now);
        question.updated_at = now;
        update_question(tx, question)?;
    }
    Ok(questions)
}

pub(super) fn reply_for(question: UserQuestion) -> Result<QuestionReply, QuestionStoreError> {
    let outcome = match (question.status, question.answer) {
        (QuestionStatus::Answered, Some(answer)) => {
            let option_label = answer.option_id.as_deref().and_then(|id| {
                question
                    .options
                    .iter()
                    .find(|option| option.id == id)
                    .map(|option| option.label.clone())
            });
            QuestionReplyOutcome::Answered {
                answer,
                option_label,
            }
        }
        (QuestionStatus::Declined, None) => QuestionReplyOutcome::Skipped,
        _ => return Err(QuestionStoreError::Unavailable),
    };
    Ok(QuestionReply {
        question_id: question.question_id,
        origin_turn_id: question.turn_id,
        prompt: question.prompt,
        outcome,
    })
}

fn apply_resolution(
    question: &mut UserQuestion,
    resolution: QuestionResolution,
    now: DateTime<Utc>,
) -> Result<(), QuestionStoreError> {
    match resolution {
        QuestionResolution::Answer(answer) => {
            let answer = normalize_answer(answer);
            question.validate_answer(&answer)?;
            question.status = QuestionStatus::Answered;
            question.answer = Some(answer);
            question.answered_at = Some(now);
        }
        QuestionResolution::Skip => question.status = QuestionStatus::Declined,
    }
    question.updated_at = now;
    Ok(())
}

pub(super) fn normalize_answer(mut answer: QuestionAnswer) -> QuestionAnswer {
    answer.option_id = answer
        .option_id
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    answer.text = answer
        .text
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    answer
}

fn insert_question(
    connection: &Connection,
    question: &UserQuestion,
) -> Result<(), QuestionStoreError> {
    let options =
        serde_json::to_string(&question.options).map_err(|_| QuestionStoreError::InvalidInput)?;
    let answer = question
        .answer
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|_| QuestionStoreError::InvalidInput)?;
    connection
        .execute(
            "INSERT INTO user_questions
                 (agent_did, question_id, project_id, conversation_id, turn_id, source, kind, prompt, options, allow_free_text, blocking, status, answer, created_at, updated_at, answered_at, expires_at, consumed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
            params![
                question.agent_did.as_str(),
                Uuid::from(question.question_id).to_string(),
                question.project_id.map(|id| Uuid::from(id).to_string()),
                Uuid::from(question.conversation_id).to_string(),
                question.turn_id.map(|id| Uuid::from(id).to_string()),
                question.source.as_str(),
                question.kind.as_str(),
                question.prompt,
                options,
                i64::from(question.allow_free_text),
                i64::from(question.blocking),
                question.status.as_str(),
                answer,
                question.created_at.to_rfc3339(),
                question.updated_at.to_rfc3339(),
                question.answered_at.map(|time| time.to_rfc3339()),
                question.expires_at.map(|time| time.to_rfc3339()),
                question.consumed_at.map(|time| time.to_rfc3339()),
            ],
        )
        .map_err(|_| QuestionStoreError::Unavailable)?;
    Ok(())
}

fn update_question(
    connection: &Connection,
    question: &UserQuestion,
) -> Result<(), QuestionStoreError> {
    let answer = question
        .answer
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|_| QuestionStoreError::InvalidInput)?;
    let changed = connection
        .execute(
            "UPDATE user_questions
             SET status = ?3, answer = ?4, updated_at = ?5, answered_at = ?6, consumed_at = ?7
             WHERE agent_did = ?1 AND question_id = ?2",
            params![
                question.agent_did.as_str(),
                Uuid::from(question.question_id).to_string(),
                question.status.as_str(),
                answer,
                question.updated_at.to_rfc3339(),
                question.answered_at.map(|time| time.to_rfc3339()),
                question.consumed_at.map(|time| time.to_rfc3339()),
            ],
        )
        .map_err(|_| QuestionStoreError::Unavailable)?;
    if changed == 0 {
        return Err(QuestionStoreError::NotFound);
    }
    Ok(())
}

fn expire_questions_in(
    connection: &Connection,
    agent_did: &AgentDid,
    now: DateTime<Utc>,
) -> Result<usize, QuestionStoreError> {
    connection
        .execute(
            "UPDATE user_questions
             SET status = 'expired', updated_at = ?1
             WHERE agent_did = ?2 AND status = 'pending'
               AND expires_at IS NOT NULL AND expires_at <= ?1",
            params![now.to_rfc3339(), agent_did.as_str()],
        )
        .map_err(|_| QuestionStoreError::Unavailable)
}

fn get_question_in(
    connection: &Connection,
    agent_did: &AgentDid,
    question_id: QuestionId,
) -> Result<UserQuestion, QuestionStoreError> {
    connection
        .query_row(
            &format!(
                "SELECT {QUESTION_COLUMNS} FROM user_questions WHERE agent_did = ?1 AND question_id = ?2"
            ),
            params![agent_did.as_str(), Uuid::from(question_id).to_string()],
            read_question,
        )
        .optional()
        .map_err(|_| QuestionStoreError::Unavailable)?
        .ok_or(QuestionStoreError::NotFound)
}

fn read_question(row: &Row<'_>) -> rusqlite::Result<UserQuestion> {
    let agent: String = row.get(0)?;
    let question_id: String = row.get(1)?;
    let project_id: Option<String> = row.get(2)?;
    let conversation_id: String = row.get(3)?;
    let turn_id: Option<String> = row.get(4)?;
    let source: String = row.get(5)?;
    let kind: String = row.get(6)?;
    let options: String = row.get(8)?;
    let status: String = row.get(11)?;
    let answer: Option<String> = row.get(12)?;
    let created_at: String = row.get(13)?;
    let updated_at: String = row.get(14)?;
    let answered_at: Option<String> = row.get(15)?;
    let expires_at: Option<String> = row.get(16)?;
    let consumed_at: Option<String> = row.get(17)?;
    Ok(UserQuestion {
        agent_did: AgentDid::try_from(agent).map_err(|_| rusqlite::Error::InvalidQuery)?,
        question_id: parse_uuid::<QuestionId>(&question_id)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        project_id: project_id
            .map(|value| parse_uuid::<ProjectId>(&value))
            .transpose()
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        conversation_id: parse_uuid::<ConversationId>(&conversation_id)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        turn_id: turn_id
            .map(|value| parse_uuid::<TaskId>(&value))
            .transpose()
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        origin_message_id: row.get(18)?,
        source: QuestionSource::parse(&source).ok_or(rusqlite::Error::InvalidQuery)?,
        kind: QuestionKind::parse(&kind).ok_or(rusqlite::Error::InvalidQuery)?,
        prompt: row.get(7)?,
        options: serde_json::from_str::<Vec<QuestionOption>>(&options)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        allow_free_text: row.get::<_, i64>(9)? != 0,
        blocking: row.get::<_, i64>(10)? != 0,
        status: QuestionStatus::parse(&status).ok_or(rusqlite::Error::InvalidQuery)?,
        answer: answer
            .map(|value| {
                serde_json::from_str::<QuestionAnswer>(&value)
                    .map_err(|_| rusqlite::Error::InvalidQuery)
            })
            .transpose()?,
        created_at: parse_time(&created_at).map_err(|_| rusqlite::Error::InvalidQuery)?,
        updated_at: parse_time(&updated_at).map_err(|_| rusqlite::Error::InvalidQuery)?,
        answered_at: answered_at
            .map(|value| parse_time(&value))
            .transpose()
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        expires_at: expires_at
            .map(|value| parse_time(&value))
            .transpose()
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        consumed_at: consumed_at
            .map(|value| parse_time(&value))
            .transpose()
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
    })
}

fn parse_time(value: &str) -> Result<DateTime<Utc>, QuestionStoreError> {
    DateTime::parse_from_rfc3339(value)
        .map(|value| value.with_timezone(&Utc))
        .map_err(|_| QuestionStoreError::Unavailable)
}

fn parse_uuid<T: From<Uuid>>(value: &str) -> Result<T, QuestionStoreError> {
    Uuid::parse_str(value)
        .map(T::from)
        .map_err(|_| QuestionStoreError::Unavailable)
}

fn unavailable() -> QuestionStoreError {
    QuestionStoreError::Unavailable
}
