use std::str::FromStr;

use agent_core::conversation::{
    assistant_blocks, ActiveHistory, Admission, AssistantBlock, CompactionCheckpoint,
    CompactionDraft, ConversationMessage, ConversationScope, ConversationStore,
    ConversationStoreError, Execution, ExecutionState, ExecutionStop, MessageBody, ToolCallRecord,
    TurnInput, TurnUpdate, MAX_COMPACTION_SUMMARY_BYTES, MAX_HISTORY_PAGE,
};
use agent_core::identity::ExecutionId;
use agent_core::question::{QuestionReply, QuestionReplyOutcome, QuestionResolution};
use agent_core::question_batch::QuestionBatchReply;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Params, Row, TransactionBehavior};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{conversation_unavailable, question, question_batch, SqliteAgentStore};

type StoreError = ConversationStoreError;

#[async_trait]
impl ConversationStore for SqliteAgentStore {
    async fn admit(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        input: TurnInput,
        now: DateTime<Utc>,
    ) -> Result<Admission, StoreError> {
        if matches!(&input, TurnInput::UserMessage(text) if text.trim().is_empty()) {
            return Err(StoreError::InvalidInput);
        }
        let scope = scope.clone();
        self.run(unavailable, move |connection| {
            write(connection, |tx| admit(tx, &scope, request_id, &input, now))
        })
        .await
    }

    async fn latest_execution(&self, scope: &ConversationScope) -> Result<Execution, StoreError> {
        let scope = scope.clone();
        self.read(unavailable, move |connection| {
            latest(connection, &Keys::from(&scope))?.ok_or(StoreError::NotFound)
        })
        .await
    }

    async fn commit(
        &self,
        scope: &ConversationScope,
        execution_id: ExecutionId,
        expected_revision: u32,
        update: TurnUpdate,
        now: DateTime<Utc>,
    ) -> Result<Execution, StoreError> {
        let scope = scope.clone();
        self.run(unavailable, move |connection| {
            write(connection, |tx| {
                commit(tx, &scope, execution_id, expected_revision, update, now)
            })
        })
        .await
    }

    async fn history(
        &self,
        scope: &ConversationScope,
        before: Option<i64>,
        limit: u32,
    ) -> Result<Vec<ConversationMessage>, StoreError> {
        if !(1..=MAX_HISTORY_PAGE).contains(&limit) {
            return Err(StoreError::InvalidInput);
        }
        let scope = scope.clone();
        self.read(unavailable, move |connection| {
            let last = before.map_or(i64::MAX, |id| id.saturating_sub(1));
            history(connection, &Keys::from(&scope), last, limit)
        })
        .await
    }

    async fn latest_checkpoint(
        &self,
        scope: &ConversationScope,
    ) -> Result<Option<CompactionCheckpoint>, StoreError> {
        let scope = scope.clone();
        self.read(unavailable, move |connection| {
            latest_checkpoint(connection, &Keys::from(&scope))
        })
        .await
    }

    async fn active_history(
        &self,
        scope: &ConversationScope,
        limit: u32,
    ) -> Result<ActiveHistory, StoreError> {
        if !(1..=MAX_HISTORY_PAGE).contains(&limit) {
            return Err(StoreError::InvalidInput);
        }
        let scope = scope.clone();
        self.read(unavailable, move |connection| {
            load_active_history(connection, &Keys::from(&scope), limit)
        })
        .await
    }

    async fn commit_compaction(
        &self,
        scope: &ConversationScope,
        expected_previous: Option<Uuid>,
        draft: CompactionDraft,
        now: DateTime<Utc>,
    ) -> Result<CompactionCheckpoint, StoreError> {
        let scope = scope.clone();
        self.run(unavailable, move |connection| {
            write(connection, |tx| {
                commit_compaction(tx, &Keys::from(&scope), expected_previous, draft, now)
            })
        })
        .await
    }
}

fn unavailable() -> StoreError {
    StoreError::Unavailable
}

fn write<T>(
    connection: &mut Connection,
    operation: impl FnOnce(&Connection) -> Result<T, StoreError>,
) -> Result<T, StoreError> {
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(conversation_unavailable)?;
    let output = operation(&tx)?;
    tx.commit().map_err(conversation_unavailable)?;
    Ok(output)
}

struct Keys<'a> {
    agent: &'a str,
    conversation: String,
}

impl<'a> From<&'a ConversationScope> for Keys<'a> {
    fn from(scope: &'a ConversationScope) -> Self {
        Self {
            agent: scope.agent_did.as_str(),
            conversation: Uuid::from(scope.conversation_id).to_string(),
        }
    }
}

fn admit(
    tx: &Connection,
    scope: &ConversationScope,
    request_id: Uuid,
    input: &TurnInput,
    now: DateTime<Utc>,
) -> Result<Admission, StoreError> {
    let keys = &Keys::from(scope);
    let agent = keys.agent;
    let conversation = &keys.conversation;
    let request = request_id.to_string();
    let existing = tx
        .query_row(
            "SELECT conversation_id FROM executions WHERE agent_did = ?1 AND request_id = ?2",
            params![agent, request],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(conversation_unavailable)?;
    if let Some(existing_conversation) = existing {
        if existing_conversation != *conversation {
            return Err(StoreError::RequestConflict);
        }
        let execution = find_execution(
            tx,
            "WHERE e.agent_did = ?1 AND e.request_id = ?2",
            params![agent, request],
        )?
        .ok_or(StoreError::Unavailable)?;
        return if matches_input(tx, scope, keys, &execution, input)? {
            Ok(Admission::Existing(execution))
        } else {
            Err(StoreError::RequestConflict)
        };
    }

    let previous = latest(tx, keys)?;
    if previous
        .as_ref()
        .is_some_and(|execution| execution.state == ExecutionState::Running)
    {
        return Err(StoreError::ActiveExecution);
    }
    let execution_id = Uuid::now_v7();
    let execution_key = execution_id.to_string();
    let created_at = now.to_rfc3339();
    let (task, input_message_id, previous_execution_id) = match input {
        TurnInput::UserMessage(_)
        | TurnInput::QuestionReply { .. }
        | TurnInput::QuestionBatchReply { .. } => {
            tx.execute(
                "INSERT INTO conversations (agent_did, conversation_id, started_at)
                 VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING",
                params![agent, conversation, created_at],
            )
            .map_err(conversation_unavailable)?;
            // 旧版已保存的回答也在接纳事务中交付，避免失败时丢失回答。
            for answered in question::consume_answered_in(tx, scope, now, 8)? {
                insert_question_reply(
                    tx,
                    keys,
                    &execution_key,
                    question::reply_for(answered)?,
                    &created_at,
                )?;
            }
            let message_id = match input {
                TurnInput::UserMessage(text) => insert_message(
                    tx,
                    keys,
                    &execution_key,
                    MessageKind::User,
                    Some(text),
                    None,
                    &created_at,
                )?,
                TurnInput::QuestionReply {
                    question_id,
                    resolution,
                } => {
                    let reply =
                        question::resolve_for_turn(tx, scope, *question_id, resolution, now)?;
                    insert_question_reply(tx, keys, &execution_key, reply, &created_at)?
                }
                TurnInput::QuestionBatchReply {
                    batch_id,
                    revision,
                    answers,
                } => {
                    let reply = question_batch::resolve_for_turn(
                        tx, scope, *batch_id, *revision, answers, now,
                    )?;
                    insert_question_reply(tx, keys, &execution_key, reply, &created_at)?
                }
                TurnInput::Retry(_) => unreachable!(),
            };
            let task = Uuid::now_v7();
            tx.execute(
                "INSERT INTO tasks (agent_did, conversation_id, task_id, input_message_id)
                 VALUES (?1, ?2, ?3, ?4)",
                params![agent, conversation, task.to_string(), message_id],
            )
            .map_err(conversation_unavailable)?;
            (task, message_id, None)
        }
        TurnInput::Retry(id) => {
            let execution = previous
                .filter(|execution| {
                    execution.execution_id == *id
                        && matches!(
                            execution.state,
                            ExecutionState::Stopped(
                                ExecutionStop::Interrupted | ExecutionStop::Failed
                            )
                        )
                })
                .ok_or(StoreError::InvalidRetry)?;
            (
                Uuid::from(execution.task_id),
                execution.input_message_id,
                Some(*id),
            )
        }
    };

    tx.execute(
        "INSERT INTO executions
            (agent_did, conversation_id, execution_id, task_id, request_id, previous_execution_id,
             revision, state, started_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 'running', ?7)",
        params![
            agent,
            conversation,
            execution_key,
            task.to_string(),
            request,
            previous_execution_id.map(|id| Uuid::from(id).to_string()),
            created_at,
        ],
    )
    .map_err(conversation_unavailable)?;
    Ok(Admission::Started(Execution {
        execution_id: execution_id.into(),
        task_id: task.into(),
        request_id,
        input_message_id,
        previous_execution_id,
        revision: 0,
        state: ExecutionState::Running,
        started_at: now,
        ended_at: None,
    }))
}

fn matches_input(
    connection: &Connection,
    scope: &ConversationScope,
    keys: &Keys<'_>,
    execution: &Execution,
    input: &TurnInput,
) -> Result<bool, StoreError> {
    match input {
        TurnInput::Retry(id) => Ok(execution.previous_execution_id == Some(*id)),
        _ if execution.previous_execution_id.is_some() => Ok(false),
        TurnInput::UserMessage(text) => connection
            .query_row(
                "SELECT source IS NULL AND text = ?4 FROM conversation_messages
                 WHERE agent_did = ?1 AND conversation_id = ?2 AND message_id = ?3",
                params![
                    keys.agent,
                    keys.conversation,
                    execution.input_message_id,
                    text
                ],
                |row| row.get(0),
            )
            .map_err(conversation_unavailable),
        TurnInput::QuestionReply { .. } | TurnInput::QuestionBatchReply { .. } => {
            let raw: Option<String> = connection
                .query_row(
                    "SELECT text FROM conversation_messages
                     WHERE agent_did = ?1 AND conversation_id = ?2 AND message_id = ?3
                       AND source = 'user-question-reply'",
                    params![keys.agent, keys.conversation, execution.input_message_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(conversation_unavailable)?;
            let Some(raw) = raw else {
                return Ok(false);
            };
            let reply: StoredQuestionReply =
                serde_json::from_str(&raw).map_err(conversation_unavailable)?;
            match (input, reply) {
                (
                    TurnInput::QuestionReply {
                        question_id,
                        resolution,
                    },
                    StoredQuestionReply::Single(reply),
                ) => Ok(reply.question_id == *question_id
                    && match (reply.outcome, resolution) {
                        (
                            QuestionReplyOutcome::Answered { answer, .. },
                            QuestionResolution::Answer(expected),
                        ) => answer == question::normalize_answer(expected.clone()),
                        (QuestionReplyOutcome::Skipped, QuestionResolution::Skip) => true,
                        _ => false,
                    }),
                (
                    TurnInput::QuestionBatchReply {
                        batch_id,
                        revision,
                        answers,
                    },
                    StoredQuestionReply::Batch(reply),
                ) => Ok(question_batch::matches_reply(
                    connection, scope, *batch_id, *revision, answers, &reply,
                )?),
                _ => Ok(false),
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StoredQuestionReply {
    Single(QuestionReply),
    Batch(QuestionBatchReply),
}

fn latest(connection: &Connection, keys: &Keys<'_>) -> Result<Option<Execution>, StoreError> {
    find_execution(
        connection,
        "WHERE e.agent_did = ?1 AND e.conversation_id = ?2 ORDER BY e.seq DESC LIMIT 1",
        params![keys.agent, keys.conversation],
    )
}

fn find_execution(
    connection: &Connection,
    filter: &str,
    values: impl Params,
) -> Result<Option<Execution>, StoreError> {
    let sql = format!(
        "SELECT e.execution_id, e.task_id, e.request_id, t.input_message_id, e.previous_execution_id,
                e.revision, e.state, e.started_at, e.ended_at
         FROM executions e JOIN tasks t USING (agent_did, conversation_id, task_id) {filter}"
    );
    connection
        .prepare_cached(&sql)
        .and_then(|mut stmt| stmt.query_row(values, read_execution).optional())
        .map_err(conversation_unavailable)
}

fn read_execution(row: &Row<'_>) -> rusqlite::Result<Execution> {
    let previous: Option<String> = row.get(4)?;
    let ended_at: Option<String> = row.get(8)?;
    Ok(Execution {
        execution_id: parse::<Uuid>(row.get(0)?)?.into(),
        task_id: parse::<Uuid>(row.get(1)?)?.into(),
        request_id: parse(row.get(2)?)?,
        input_message_id: row.get(3)?,
        previous_execution_id: previous.map(parse::<Uuid>).transpose()?.map(Into::into),
        revision: row.get(5)?,
        state: match row.get::<_, String>(6)?.as_str() {
            "running" => ExecutionState::Running,
            "completed" => ExecutionState::Completed,
            "failed" => ExecutionState::Stopped(ExecutionStop::Failed),
            "cancelled" => ExecutionState::Stopped(ExecutionStop::Cancelled),
            "timed_out" => ExecutionState::Stopped(ExecutionStop::TimedOut),
            "interrupted" => ExecutionState::Stopped(ExecutionStop::Interrupted),
            _ => return Err(rusqlite::Error::InvalidQuery),
        },
        started_at: parse(row.get(7)?)?,
        ended_at: ended_at.map(parse).transpose()?,
    })
}

fn parse<T: FromStr>(text: String) -> rusqlite::Result<T> {
    text.parse().map_err(|_| rusqlite::Error::InvalidQuery)
}

fn commit(
    tx: &Connection,
    scope: &ConversationScope,
    id: ExecutionId,
    revision: u32,
    update: TurnUpdate,
    now: DateTime<Utc>,
) -> Result<Execution, StoreError> {
    let keys = &Keys::from(scope);
    let agent = keys.agent;
    let conversation = &keys.conversation;
    let execution_key = Uuid::from(id).to_string();
    let mut execution = find_execution(
        tx,
        "WHERE e.agent_did = ?1 AND e.conversation_id = ?2 AND e.execution_id = ?3",
        params![agent, conversation, execution_key],
    )?
    .ok_or(StoreError::NotFound)?;
    if execution.state != ExecutionState::Running || execution.revision != revision {
        return Err(StoreError::StaleExecution);
    }
    let created_at = now.to_rfc3339();
    let (state, key) = match update {
        TurnUpdate::ToolStep {
            assistant_text,
            reasoning,
            calls,
            awaiting_input,
        } => {
            if calls.is_empty()
                || calls.iter().any(|call| {
                    call.call_id.trim().is_empty()
                        || call.name.trim().is_empty()
                        || !call.arguments.is_object()
                })
            {
                return Err(StoreError::InvalidInput);
            }
            let blocks = assistant_blocks(reasoning.as_deref(), assistant_text.as_deref(), &calls);
            let message_id = insert_message(
                tx,
                keys,
                &execution_key,
                MessageKind::Assistant,
                assistant_text.as_deref(),
                Some(&blocks),
                &created_at,
            )?;
            insert_calls(tx, keys, &execution_key, message_id, calls)?;
            if awaiting_input {
                (ExecutionState::Completed, "completed")
            } else {
                (ExecutionState::Running, "running")
            }
        }
        TurnUpdate::Complete { reply, reasoning } => {
            if reply.trim().is_empty() {
                return Err(StoreError::InvalidInput);
            }
            let blocks = assistant_blocks(reasoning.as_deref(), Some(&reply), &[]);
            insert_message(
                tx,
                keys,
                &execution_key,
                MessageKind::Assistant,
                Some(&reply),
                Some(&blocks),
                &created_at,
            )?;
            (ExecutionState::Completed, "completed")
        }
        TurnUpdate::Stop(reason) => {
            let key = match reason {
                ExecutionStop::Failed => "failed",
                ExecutionStop::Cancelled => "cancelled",
                ExecutionStop::TimedOut => "timed_out",
                ExecutionStop::Interrupted => "interrupted",
            };
            (ExecutionState::Stopped(reason), key)
        }
    };

    let ended_at = (state != ExecutionState::Running).then_some(now);
    execution.revision = revision.checked_add(1).ok_or(StoreError::InvalidInput)?;
    tx.execute(
        "UPDATE executions SET state = ?4, revision = ?5, ended_at = ?6
         WHERE agent_did = ?1 AND conversation_id = ?2 AND execution_id = ?3",
        params![
            agent,
            conversation,
            execution_key,
            key,
            execution.revision,
            ended_at.map(|time| time.to_rfc3339()),
        ],
    )
    .map_err(conversation_unavailable)?;
    execution.state = state;
    execution.ended_at = ended_at;
    Ok(execution)
}

enum MessageKind {
    User,
    QuestionReply,
    Assistant,
}

fn insert_question_reply(
    connection: &Connection,
    keys: &Keys<'_>,
    execution: &str,
    reply: impl Serialize,
    created_at: &str,
) -> Result<i64, StoreError> {
    let text = serde_json::to_string(&reply).map_err(conversation_unavailable)?;
    insert_message(
        connection,
        keys,
        execution,
        MessageKind::QuestionReply,
        Some(&text),
        None,
        created_at,
    )
}

fn insert_message(
    connection: &Connection,
    keys: &Keys<'_>,
    execution: &str,
    kind: MessageKind,
    text: Option<&str>,
    blocks: Option<&[AssistantBlock]>,
    created_at: &str,
) -> Result<i64, StoreError> {
    let (role, source) = match kind {
        MessageKind::User => ("user", None),
        MessageKind::QuestionReply => ("user", Some("user-question-reply")),
        MessageKind::Assistant => ("assistant", None),
    };
    let blocks = blocks
        .map(serde_json::to_string)
        .transpose()
        .map_err(conversation_unavailable)?;
    connection
        .query_row(
            "INSERT INTO conversation_messages
                 (agent_did, conversation_id, execution_id, role, text, blocks, created_at, source)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             RETURNING message_id",
            params![
                keys.agent,
                keys.conversation,
                execution,
                role,
                text,
                blocks,
                created_at,
                source
            ],
            |row| row.get(0),
        )
        .map_err(conversation_unavailable)
}

fn insert_calls(
    connection: &Connection,
    keys: &Keys<'_>,
    execution: &str,
    message_id: i64,
    calls: Vec<ToolCallRecord>,
) -> Result<(), StoreError> {
    let mut statement = connection
        .prepare_cached(
            "INSERT INTO tool_calls
                 (agent_did, conversation_id, execution_id, message_id, position,
                  call_id, tool_name, arguments, outcome, duration_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT (agent_did, conversation_id, execution_id, call_id) DO NOTHING",
        )
        .map_err(conversation_unavailable)?;
    for (position, call) in calls.into_iter().enumerate() {
        let outcome = serde_json::to_string(&call.outcome).map_err(conversation_unavailable)?;
        let duration_ms = call
            .duration_ms
            .map(i64::try_from)
            .transpose()
            .map_err(|_| StoreError::InvalidInput)?;
        let changed = statement
            .execute(params![
                keys.agent,
                keys.conversation,
                execution,
                message_id,
                position,
                call.call_id,
                call.name,
                call.arguments.to_string(),
                outcome,
                duration_ms,
            ])
            .map_err(conversation_unavailable)?;
        if changed == 0 {
            return Err(StoreError::InvalidInput);
        }
    }
    Ok(())
}

fn history(
    connection: &Connection,
    keys: &Keys<'_>,
    last_message: i64,
    limit: u32,
) -> Result<Vec<ConversationMessage>, StoreError> {
    // 先分页消息，再关联工具结果，避免跨页截断同一条消息中的调用批次。
    let mut stmt = connection
        .prepare_cached(
            "WITH page AS (
                SELECT * FROM conversation_messages
                WHERE agent_did = ?1 AND conversation_id = ?2 AND message_id <= ?3
                ORDER BY message_id DESC LIMIT ?4
             )
             SELECT p.message_id, p.execution_id, p.role, p.text, p.created_at, p.blocks,
                    c.call_id, c.tool_name, c.arguments, c.outcome, c.duration_ms, p.source
             FROM page p LEFT JOIN tool_calls c USING (agent_did, conversation_id, message_id)
             ORDER BY p.message_id, c.position",
        )
        .map_err(conversation_unavailable)?;
    let rows = stmt
        .query(params![keys.agent, keys.conversation, last_message, limit])
        .map_err(conversation_unavailable)?;
    collect_messages(rows)
}

fn complete_assistant_blocks(message: &mut ConversationMessage) {
    if let MessageBody::Assistant {
        text,
        tool_calls,
        blocks,
    } = &mut message.body
    {
        if blocks.is_empty() {
            *blocks = assistant_blocks(None, text.as_deref(), tool_calls);
        }
    }
}

fn collect_messages(mut rows: rusqlite::Rows<'_>) -> Result<Vec<ConversationMessage>, StoreError> {
    let mut messages = Vec::<ConversationMessage>::new();
    while let Some(row) = rows.next().map_err(conversation_unavailable)? {
        let message_id = row.get(0).map_err(conversation_unavailable)?;
        if messages
            .last()
            .is_none_or(|message| message.message_id != message_id)
        {
            if let Some(previous) = messages.last_mut() {
                complete_assistant_blocks(previous);
            }
            messages.push(read_message(row, message_id).map_err(conversation_unavailable)?);
        }
        if let Some(call_id) = row.get(6).map_err(conversation_unavailable)? {
            let Some(MessageBody::Assistant { tool_calls, .. }) =
                messages.last_mut().map(|message| &mut message.body)
            else {
                return Err(StoreError::Unavailable);
            };
            let arguments: String = row.get(8).map_err(conversation_unavailable)?;
            let outcome: String = row.get(9).map_err(conversation_unavailable)?;
            let duration_ms = row
                .get::<_, Option<i64>>(10)
                .map_err(conversation_unavailable)?
                .map(|value| u64::try_from(value).map_err(conversation_unavailable))
                .transpose()?;
            tool_calls.push(ToolCallRecord {
                call_id,
                name: row.get(7).map_err(conversation_unavailable)?,
                arguments: serde_json::from_str(&arguments).map_err(conversation_unavailable)?,
                outcome: serde_json::from_str(&outcome).map_err(conversation_unavailable)?,
                duration_ms,
            });
        }
    }
    if let Some(last) = messages.last_mut() {
        complete_assistant_blocks(last);
    }
    Ok(messages)
}

fn load_active_history(
    connection: &Connection,
    keys: &Keys<'_>,
    limit: u32,
) -> Result<ActiveHistory, StoreError> {
    let checkpoint = latest_checkpoint(connection, keys)?;
    let cutoff = checkpoint
        .as_ref()
        .map_or(0, |checkpoint| checkpoint.shadowed_to_message_id);
    let mut stmt = connection
        .prepare_cached(
            "WITH page AS (
                SELECT * FROM conversation_messages
                WHERE agent_did = ?1 AND conversation_id = ?2 AND message_id > ?3
                ORDER BY message_id DESC LIMIT ?4
             )
             SELECT p.message_id, p.execution_id, p.role, p.text, p.created_at, p.blocks,
                    c.call_id, c.tool_name, c.arguments, c.outcome, c.duration_ms, p.source
             FROM page p LEFT JOIN tool_calls c USING (agent_did, conversation_id, message_id)
             ORDER BY p.message_id, c.position",
        )
        .map_err(conversation_unavailable)?;
    let rows = stmt
        .query(params![keys.agent, keys.conversation, cutoff, limit])
        .map_err(conversation_unavailable)?;
    Ok(ActiveHistory {
        checkpoint,
        messages: collect_messages(rows)?,
    })
}

fn latest_checkpoint(
    connection: &Connection,
    keys: &Keys<'_>,
) -> Result<Option<CompactionCheckpoint>, StoreError> {
    connection
        .query_row(
            "SELECT checkpoint_id, previous_checkpoint_id, execution_id,
                    shadowed_from_message_id, shadowed_to_message_id, summary, summary_bytes,
                    model, prompt_version, input_tokens, output_tokens, created_at
             FROM compaction_checkpoints
             WHERE agent_did = ?1 AND conversation_id = ?2
             ORDER BY seq DESC LIMIT 1",
            params![keys.agent, keys.conversation],
            read_checkpoint,
        )
        .optional()
        .map_err(conversation_unavailable)
}

fn read_checkpoint(row: &Row<'_>) -> rusqlite::Result<CompactionCheckpoint> {
    let checkpoint_id: String = row.get(0)?;
    let previous: Option<String> = row.get(1)?;
    let execution: Option<String> = row.get(2)?;
    let summary_bytes: i64 = row.get(6)?;
    let prompt_version: i64 = row.get(8)?;
    let input_tokens: Option<i64> = row.get(9)?;
    let output_tokens: Option<i64> = row.get(10)?;
    Ok(CompactionCheckpoint {
        checkpoint_id: parse::<Uuid>(checkpoint_id)?,
        previous_checkpoint_id: previous.map(parse::<Uuid>).transpose()?,
        execution_id: execution
            .map(|value| parse::<Uuid>(value).map(ExecutionId::from))
            .transpose()?,
        shadowed_from_message_id: row.get(3)?,
        shadowed_to_message_id: row.get(4)?,
        summary: row.get(5)?,
        summary_bytes: u32::try_from(summary_bytes).map_err(|_| rusqlite::Error::InvalidQuery)?,
        model: row.get(7)?,
        prompt_version: u32::try_from(prompt_version).map_err(|_| rusqlite::Error::InvalidQuery)?,
        input_tokens: input_tokens
            .map(|value| u32::try_from(value).map_err(|_| rusqlite::Error::InvalidQuery))
            .transpose()?,
        output_tokens: output_tokens
            .map(|value| u32::try_from(value).map_err(|_| rusqlite::Error::InvalidQuery))
            .transpose()?,
        created_at: parse(row.get(11)?)?,
    })
}

fn commit_compaction(
    tx: &Connection,
    keys: &Keys<'_>,
    expected_previous: Option<Uuid>,
    draft: CompactionDraft,
    now: DateTime<Utc>,
) -> Result<CompactionCheckpoint, StoreError> {
    let summary_bytes = draft.summary.len();
    if draft.summary.trim().is_empty()
        || summary_bytes > MAX_COMPACTION_SUMMARY_BYTES
        || draft.model.trim().is_empty()
        || draft.prompt_version == 0
        || draft.shadowed_from_message_id > draft.shadowed_to_message_id
    {
        return Err(StoreError::InvalidCompaction);
    }
    let summary_bytes = u32::try_from(summary_bytes).map_err(|_| StoreError::InvalidCompaction)?;

    let previous = latest_checkpoint(tx, keys)?;
    if previous.as_ref().map(|checkpoint| checkpoint.checkpoint_id) != expected_previous {
        return Err(StoreError::InvalidCompaction);
    }
    let cutoff = previous
        .as_ref()
        .map_or(0, |checkpoint| checkpoint.shadowed_to_message_id);

    let first_active: Option<i64> = tx
        .query_row(
            "SELECT MIN(message_id) FROM conversation_messages
             WHERE agent_did = ?1 AND conversation_id = ?2 AND message_id > ?3",
            params![keys.agent, keys.conversation, cutoff],
            |row| row.get(0),
        )
        .map_err(conversation_unavailable)?;
    if first_active != Some(draft.shadowed_from_message_id) {
        return Err(StoreError::InvalidCompaction);
    }

    let shadowed_exists: i64 = tx
        .query_row(
            "SELECT EXISTS(
                 SELECT 1 FROM conversation_messages
                 WHERE agent_did = ?1 AND conversation_id = ?2 AND message_id = ?3 AND message_id > ?4
             )",
            params![
                keys.agent,
                keys.conversation,
                draft.shadowed_to_message_id,
                cutoff
            ],
            |row| row.get(0),
        )
        .map_err(conversation_unavailable)?;
    if shadowed_exists == 0 {
        return Err(StoreError::InvalidCompaction);
    }

    if let Some(execution_id) = draft.execution_id {
        let exists: i64 = tx
            .query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM executions
                     WHERE agent_did = ?1 AND conversation_id = ?2 AND execution_id = ?3
                 )",
                params![
                    keys.agent,
                    keys.conversation,
                    Uuid::from(execution_id).to_string()
                ],
                |row| row.get(0),
            )
            .map_err(conversation_unavailable)?;
        if exists == 0 {
            return Err(StoreError::InvalidCompaction);
        }
    }

    // 运行中的执行（含本轮输入与已提交工具步骤）永远不能被压缩遮蔽。
    let running: Option<String> = tx
        .query_row(
            "SELECT execution_id FROM executions
             WHERE agent_did = ?1 AND conversation_id = ?2 AND state = 'running'
             LIMIT 1",
            params![keys.agent, keys.conversation],
            |row| row.get(0),
        )
        .optional()
        .map_err(conversation_unavailable)?;
    if let Some(running_id) = running {
        let overlaps: i64 = tx
            .query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM conversation_messages
                     WHERE agent_did = ?1 AND conversation_id = ?2 AND execution_id = ?3
                       AND message_id BETWEEN ?4 AND ?5
                 )",
                params![
                    keys.agent,
                    keys.conversation,
                    running_id,
                    draft.shadowed_from_message_id,
                    draft.shadowed_to_message_id
                ],
                |row| row.get(0),
            )
            .map_err(conversation_unavailable)?;
        if overlaps != 0 {
            return Err(StoreError::InvalidCompaction);
        }
    }

    let checkpoint_id = Uuid::now_v7();
    let previous_checkpoint_id = previous.as_ref().map(|checkpoint| checkpoint.checkpoint_id);
    let created_at = now.to_rfc3339();
    tx.execute(
        "INSERT INTO compaction_checkpoints
            (agent_did, conversation_id, checkpoint_id, previous_checkpoint_id, execution_id,
             shadowed_from_message_id, shadowed_to_message_id, summary, summary_bytes, model,
             prompt_version, input_tokens, output_tokens, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            keys.agent,
            keys.conversation,
            checkpoint_id.to_string(),
            previous_checkpoint_id.map(|id| id.to_string()),
            draft.execution_id.map(|id| Uuid::from(id).to_string()),
            draft.shadowed_from_message_id,
            draft.shadowed_to_message_id,
            draft.summary,
            summary_bytes,
            draft.model,
            draft.prompt_version,
            draft.input_tokens,
            draft.output_tokens,
            created_at,
        ],
    )
    .map_err(conversation_unavailable)?;

    Ok(CompactionCheckpoint {
        checkpoint_id,
        previous_checkpoint_id,
        execution_id: draft.execution_id,
        shadowed_from_message_id: draft.shadowed_from_message_id,
        shadowed_to_message_id: draft.shadowed_to_message_id,
        summary: draft.summary,
        summary_bytes,
        model: draft.model,
        prompt_version: draft.prompt_version,
        input_tokens: draft.input_tokens,
        output_tokens: draft.output_tokens,
        created_at: now,
    })
}

fn read_message(row: &Row<'_>, message_id: i64) -> rusqlite::Result<ConversationMessage> {
    let body = match row.get::<_, String>(2)?.as_str() {
        "user" => {
            let text: String = row.get(3)?;
            if row.get::<_, Option<String>>(11)?.is_some() {
                match serde_json::from_str(&text).map_err(|_| rusqlite::Error::InvalidQuery)? {
                    StoredQuestionReply::Single(reply) => MessageBody::QuestionReply(reply),
                    StoredQuestionReply::Batch(reply) => MessageBody::QuestionBatchReply(reply),
                }
            } else {
                MessageBody::User(text)
            }
        }
        "assistant" => {
            let blocks = match row.get::<_, Option<String>>(5)? {
                Some(raw) => {
                    serde_json::from_str(&raw).map_err(|_| rusqlite::Error::InvalidQuery)?
                }
                None => Vec::new(),
            };
            MessageBody::Assistant {
                text: row.get(3)?,
                tool_calls: Vec::new(),
                blocks,
            }
        }
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(ConversationMessage {
        message_id,
        execution_id: parse::<Uuid>(row.get(1)?)?.into(),
        body,
        created_at: parse(row.get(4)?)?,
    })
}
