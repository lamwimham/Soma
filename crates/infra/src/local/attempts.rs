//! 副作用派发日志：派发前写 pending，确认后写 outcome；重启后可发现未决调用。

use rusqlite::{params, OptionalExtension, TransactionBehavior};

use agent_core::conversation::{
    ConversationScope, ConversationStoreError, DispatchJournal, DispatchRecord, ToolAttempt,
    ToolOutcome,
};
use agent_core::identity::ExecutionId;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::SqliteAgentStore;

#[async_trait]
impl DispatchJournal for SqliteAgentStore {
    async fn begin_dispatch(
        &self,
        scope: &ConversationScope,
        attempt: &ToolAttempt,
    ) -> Result<(), ConversationStoreError> {
        let agent = scope.agent_did.as_str().to_owned();
        let conversation = Uuid::from(scope.conversation_id).to_string();
        let attempt = attempt.clone();
        self.run(
            || ConversationStoreError::Unavailable,
            move |connection| {
                let tx = connection
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|_| ConversationStoreError::Unavailable)?;
                let existing: Option<(String, String)> = tx
                    .query_row(
                        "SELECT state, tool_name FROM tool_attempts \
                     WHERE agent_did = ?1 AND conversation_id = ?2 AND execution_id = ?3 \
                     AND call_id = ?4",
                        params![
                            agent,
                            conversation,
                            Uuid::from(attempt.execution_id).to_string(),
                            attempt.call_id,
                        ],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()
                    .map_err(|_| ConversationStoreError::Unavailable)?;
                match existing {
                    None => {
                        tx.execute(
                            "INSERT INTO tool_attempts \
                         (agent_did, conversation_id, execution_id, call_id, tool_name, \
                          started_at, state, outcome) \
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', NULL)",
                            params![
                                agent,
                                conversation,
                                Uuid::from(attempt.execution_id).to_string(),
                                attempt.call_id,
                                attempt.tool_name,
                                attempt.started_at.to_rfc3339(),
                            ],
                        )
                        .map_err(|_| ConversationStoreError::Unavailable)?;
                    }
                    Some((state, tool_name)) => {
                        if state != "pending" || tool_name != attempt.tool_name {
                            return Err(ConversationStoreError::StaleExecution);
                        }
                    }
                }
                tx.commit().map_err(|_| ConversationStoreError::Unavailable)
            },
        )
        .await
    }

    async fn finish_dispatch(
        &self,
        scope: &ConversationScope,
        attempt: &ToolAttempt,
        outcome: &ToolOutcome,
    ) -> Result<(), ConversationStoreError> {
        let agent = scope.agent_did.as_str().to_owned();
        let conversation = Uuid::from(scope.conversation_id).to_string();
        let execution = Uuid::from(attempt.execution_id).to_string();
        let call_id = attempt.call_id.clone();
        let outcome =
            serde_json::to_string(outcome).map_err(|_| ConversationStoreError::Unavailable)?;
        self.run(
            || ConversationStoreError::Unavailable,
            move |connection| {
                let changed = connection
                    .execute(
                        "UPDATE tool_attempts SET state = 'confirmed', outcome = ?5 \
                     WHERE agent_did = ?1 AND conversation_id = ?2 AND execution_id = ?3 \
                     AND call_id = ?4 AND state = 'pending'",
                        params![agent, conversation, execution, call_id, outcome],
                    )
                    .map_err(|error| {
                        eprintln!("attempts insert: {error:?}");
                        ConversationStoreError::Unavailable
                    })?;
                if changed == 1 {
                    Ok(())
                } else {
                    Err(ConversationStoreError::StaleExecution)
                }
            },
        )
        .await
    }

    async fn dispatches(
        &self,
        scope: &ConversationScope,
        execution_id: ExecutionId,
    ) -> Result<Vec<DispatchRecord>, ConversationStoreError> {
        let agent = scope.agent_did.as_str().to_owned();
        let conversation = Uuid::from(scope.conversation_id).to_string();
        let execution = Uuid::from(execution_id).to_string();
        self.read(
            || ConversationStoreError::Unavailable,
            move |connection| {
                let mut statement = connection
                    .prepare(
                        "SELECT call_id, tool_name, started_at, state, outcome FROM tool_attempts \
                         WHERE agent_did = ?1 AND conversation_id = ?2 AND execution_id = ?3 \
                         ORDER BY started_at, call_id",
                    )
                    .map_err(|_| ConversationStoreError::Unavailable)?;
                let rows = statement
                    .query_map(params![agent, conversation, execution], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, String>(3)?,
                            row.get::<_, Option<String>>(4)?,
                        ))
                    })
                    .map_err(|_| ConversationStoreError::Unavailable)?;
                let mut records = Vec::new();
                for row in rows {
                    let (call_id, tool_name, started_at, state, outcome) =
                        row.map_err(|_| ConversationStoreError::Unavailable)?;
                    let started_at = DateTime::parse_from_rfc3339(&started_at)
                        .map_err(|_| ConversationStoreError::Unavailable)?
                        .with_timezone(&Utc);
                    let outcome = match (state.as_str(), outcome) {
                        ("confirmed", Some(text)) => Some(
                            serde_json::from_str::<ToolOutcome>(&text)
                                .map_err(|_| ConversationStoreError::Unavailable)?,
                        ),
                        ("pending", None) => None,
                        _ => return Err(ConversationStoreError::Unavailable),
                    };
                    records.push(DispatchRecord {
                        attempt: ToolAttempt {
                            execution_id,
                            call_id,
                            tool_name,
                            started_at,
                        },
                        outcome,
                    });
                }
                Ok(records)
            },
        )
        .await
    }
}
