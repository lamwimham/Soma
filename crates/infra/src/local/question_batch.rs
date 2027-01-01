use agent_core::conversation::ConversationScope;
use agent_core::identity::{AgentDid, ProjectId, QuestionBatchId};
use agent_core::question::QuestionStoreError;
use agent_core::question_batch::{
    BatchAnswers, BatchStatus, QuestionBatch, QuestionBatchReply, QuestionBatchStore,
};
use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use uuid::Uuid;

use super::{question::ensure_lead_assignment, SqliteAgentStore};

type Error = QuestionStoreError;

const SELECT: &str = "SELECT b.batch_id, b.project_id, b.origin_turn_id, b.blocking,
    b.status, b.revision, b.questions, b.answers, b.created_at, b.expires_at, t.input_message_id
    FROM question_batches b JOIN tasks t
      ON t.agent_did = b.agent_did AND t.conversation_id = b.conversation_id
        AND t.task_id = b.origin_turn_id";

#[async_trait]
impl QuestionBatchStore for SqliteAgentStore {
    async fn create_batch(&self, batch: QuestionBatch) -> Result<QuestionBatch, Error> {
        let batch_id = batch.batch_id;
        self.run(unavailable, move |connection| {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(storage)?;
            ensure_lead_assignment(&tx, &batch.scope, batch.project_id)?;
            tx.execute(
                "INSERT INTO question_batches (agent_did, conversation_id, project_id, batch_id,
                    origin_turn_id, blocking, status, revision, questions, answers, created_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'open', 0, ?7, '{}', ?8, ?9)",
                params![
                    batch.scope.agent_did.as_str(),
                    Uuid::from(batch.scope.conversation_id).to_string(),
                    batch.project_id.map(|id| Uuid::from(id).to_string()),
                    Uuid::from(batch_id).to_string(),
                    Uuid::from(batch.origin_turn_id).to_string(),
                    batch.blocking,
                    serde_json::to_string(&batch.questions).map_err(storage)?,
                    timestamp(batch.created_at),
                    batch.expires_at.map(timestamp),
                ],
            ).map_err(storage)?;
            let stored = get_batch(&tx, &batch.scope, batch_id)?;
            tx.commit().map_err(storage)?;
            Ok(stored)
        }).await
    }

    async fn list_batches(
        &self,
        scope: &ConversationScope,
        now: DateTime<Utc>,
    ) -> Result<Vec<QuestionBatch>, Error> {
        let scope = scope.clone();
        self.run(unavailable, move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(storage)?;
            tx.execute(
                "UPDATE question_batches SET status = 'expired'
                 WHERE agent_did = ?1 AND conversation_id = ?2 AND status = 'open'
                   AND expires_at <= ?3",
                params![
                    scope.agent_did.as_str(),
                    Uuid::from(scope.conversation_id).to_string(),
                    timestamp(now)
                ],
            )
            .map_err(storage)?;
            let batches = {
                let mut query = tx
                    .prepare(&format!(
                        "{SELECT} WHERE b.agent_did = ?1 AND b.conversation_id = ?2
                     ORDER BY (b.status = 'open') DESC, b.seq DESC LIMIT 100"
                    ))
                    .map_err(storage)?;
                let batches = query
                    .query_map(
                        params![
                            scope.agent_did.as_str(),
                            Uuid::from(scope.conversation_id).to_string()
                        ],
                        |row| read_batch(row, &scope),
                    )
                    .map_err(storage)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(storage)?;
                batches
            };
            tx.commit().map_err(storage)?;
            Ok(batches)
        })
        .await
    }

    async fn save_batch(
        &self,
        scope: &ConversationScope,
        batch_id: QuestionBatchId,
        revision: u32,
        mut answers: BatchAnswers,
        now: DateTime<Utc>,
    ) -> Result<QuestionBatch, Error> {
        let scope = scope.clone();
        self.run(unavailable, move |connection| {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(storage)?;
            let mut batch = open_batch(&tx, &scope, batch_id, revision, now)?;
            batch.normalize_answers(&mut answers)?;
            batch.answers = answers;
            batch.revision = revision.checked_add(1).ok_or(Error::Unavailable)?;
            persist_answers(&tx, &batch)?;
            tx.commit().map_err(storage)?;
            Ok(batch)
        })
        .await
    }
}

pub(super) fn resolve_for_turn(
    tx: &Connection,
    scope: &ConversationScope,
    batch_id: QuestionBatchId,
    revision: u32,
    answers: &BatchAnswers,
    now: DateTime<Utc>,
) -> Result<QuestionBatchReply, Error> {
    let mut batch = open_batch(tx, scope, batch_id, revision, now)?;
    let reply = batch.reply(answers.clone())?;
    batch.answers = reply
        .items
        .iter()
        .map(|item| (item.id.clone(), item.answer.clone()))
        .collect();
    batch.status = BatchStatus::Submitted;
    persist_answers(tx, &batch)?;
    Ok(reply)
}

pub(super) fn matches_reply(
    connection: &Connection,
    scope: &ConversationScope,
    batch_id: QuestionBatchId,
    revision: u32,
    answers: &BatchAnswers,
    reply: &QuestionBatchReply,
) -> Result<bool, Error> {
    if batch_id != reply.batch_id {
        return Ok(false);
    }
    let batch = get_batch(connection, scope, batch_id)?;
    Ok(batch.revision == revision
        && batch
            .reply(answers.clone())
            .is_ok_and(|candidate| candidate == *reply))
}

pub(super) fn cancel_for_project(
    connection: &Connection,
    agent_did: &AgentDid,
    project_id: ProjectId,
) -> Result<usize, Error> {
    connection
        .execute(
            "UPDATE question_batches SET status = 'cancelled'
             WHERE agent_did = ?1 AND status = 'open'
               AND (
                   project_id = ?2 OR conversation_id IN (
                       SELECT conversation_id FROM conversations
                       WHERE agent_did = ?1 AND project_id = ?2
                   )
               )",
            params![agent_did.as_str(), Uuid::from(project_id).to_string()],
        )
        .map_err(storage)
}

pub(super) fn cancel_for_changed_assignment(
    connection: &Connection,
    scope: &ConversationScope,
    project_id: Option<ProjectId>,
    lead: bool,
) -> Result<(), Error> {
    connection
        .execute(
            "UPDATE question_batches SET status = 'cancelled'
             WHERE agent_did = ?1 AND conversation_id = ?2 AND status = 'open'
               AND (project_id IS NOT ?3 OR NOT ?4)",
            params![
                scope.agent_did.as_str(),
                Uuid::from(scope.conversation_id).to_string(),
                project_id.map(|id| Uuid::from(id).to_string()),
                lead,
            ],
        )
        .map_err(storage)?;
    Ok(())
}

fn persist_answers(connection: &Connection, batch: &QuestionBatch) -> Result<(), Error> {
    let status = match batch.status {
        BatchStatus::Open => "open",
        BatchStatus::Submitted => "submitted",
        _ => return Err(Error::NotPending),
    };
    connection
        .execute(
            "UPDATE question_batches SET status = ?4, revision = ?5, answers = ?6
         WHERE agent_did = ?1 AND conversation_id = ?2 AND batch_id = ?3",
            params![
                batch.scope.agent_did.as_str(),
                Uuid::from(batch.scope.conversation_id).to_string(),
                Uuid::from(batch.batch_id).to_string(),
                status,
                batch.revision,
                serde_json::to_string(&batch.answers).map_err(storage)?,
            ],
        )
        .map_err(storage)?;
    Ok(())
}

fn open_batch(
    connection: &Connection,
    scope: &ConversationScope,
    batch_id: QuestionBatchId,
    revision: u32,
    now: DateTime<Utc>,
) -> Result<QuestionBatch, Error> {
    let batch = get_batch(connection, scope, batch_id)?;
    batch.ensure_open(revision, now)?;
    ensure_lead_assignment(connection, scope, batch.project_id)?;
    Ok(batch)
}

fn get_batch(
    connection: &Connection,
    scope: &ConversationScope,
    batch_id: QuestionBatchId,
) -> Result<QuestionBatch, Error> {
    connection
        .query_row(
            &format!(
                "{SELECT} WHERE b.agent_did = ?1 AND b.conversation_id = ?2 AND b.batch_id = ?3"
            ),
            params![
                scope.agent_did.as_str(),
                Uuid::from(scope.conversation_id).to_string(),
                Uuid::from(batch_id).to_string()
            ],
            |row| read_batch(row, scope),
        )
        .optional()
        .map_err(storage)?
        .ok_or(Error::NotFound)
}

fn read_batch(row: &Row<'_>, scope: &ConversationScope) -> rusqlite::Result<QuestionBatch> {
    let invalid = |_| rusqlite::Error::InvalidQuery;
    Ok(QuestionBatch {
        batch_id: row
            .get::<_, String>(0)?
            .parse::<Uuid>()
            .map_err(invalid)?
            .into(),
        scope: scope.clone(),
        project_id: row
            .get::<_, Option<String>>(1)?
            .as_deref()
            .map(str::parse::<Uuid>)
            .transpose()
            .map_err(invalid)?
            .map(ProjectId::from),
        origin_turn_id: row
            .get::<_, String>(2)?
            .parse::<Uuid>()
            .map_err(invalid)?
            .into(),
        origin_message_id: row.get(10)?,
        blocking: row.get(3)?,
        status: match row.get::<_, String>(4)?.as_str() {
            "open" => BatchStatus::Open,
            "submitted" => BatchStatus::Submitted,
            "expired" => BatchStatus::Expired,
            "cancelled" => BatchStatus::Cancelled,
            _ => return Err(rusqlite::Error::InvalidQuery),
        },
        revision: row.get(5)?,
        questions: serde_json::from_str(&row.get::<_, String>(6)?)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        answers: serde_json::from_str(&row.get::<_, String>(7)?)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        created_at: row
            .get::<_, String>(8)?
            .parse()
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        expires_at: row
            .get::<_, Option<String>>(9)?
            .as_deref()
            .map(str::parse)
            .transpose()
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
    })
}

fn timestamp(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Nanos, true)
}

fn storage(_: impl std::fmt::Debug) -> Error {
    unavailable()
}

fn unavailable() -> Error {
    Error::Unavailable
}
