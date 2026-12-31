use std::path::PathBuf;

use agent_core::conversation::{
    Admission, ConversationScope, ConversationStore, ConversationStoreError, DispatchJournal,
    ToolAttempt, ToolOutcome, TurnInput,
};
use agent_core::identity::{AgentDid, ConversationId, ExecutionId};
use agent_infra::local::SqliteAgentStore;
use chrono::{DateTime, Utc};
use uuid::Uuid;

struct Database(PathBuf);

impl Database {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("soma-attempts-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn store(&self) -> SqliteAgentStore {
        SqliteAgentStore::open(&self.0.join("conversation.sqlite")).unwrap()
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp(1_800_000_000, 0).unwrap()
}

fn scope() -> ConversationScope {
    ConversationScope {
        agent_did: AgentDid::try_from("did:web:agent.example".to_owned()).unwrap(),
        conversation_id: ConversationId::from(Uuid::from_u128(10)),
    }
}

async fn running_execution(store: &SqliteAgentStore) -> ExecutionId {
    let execution = match store
        .admit(
            &scope(),
            Uuid::now_v7(),
            TurnInput::UserMessage("Run a tool.".to_owned()),
            now(),
        )
        .await
        .unwrap()
    {
        Admission::Started(execution) => execution,
        Admission::Existing(_) => panic!("fresh request should start"),
    };
    execution.execution_id
}

fn attempt(execution_id: ExecutionId, call_id: &str) -> ToolAttempt {
    ToolAttempt {
        execution_id,
        call_id: call_id.to_owned(),
        tool_name: "echo".to_owned(),
        started_at: now(),
    }
}

#[tokio::test]
async fn begin_is_idempotent_and_finish_confirms_exactly_once() {
    let db = Database::new();
    let store = db.store();
    let execution = running_execution(&store).await;
    let first = attempt(execution, "call_1");

    store.begin_dispatch(&scope(), &first).await.unwrap();
    store.begin_dispatch(&scope(), &first).await.unwrap();
    let records = store.dispatches(&scope(), execution).await.unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].attempt, first.clone());
    assert!(records[0].outcome.is_none());

    let outcome = ToolOutcome::Result {
        value: serde_json::json!({"ok": true}),
    };
    store
        .finish_dispatch(&scope(), &first, &outcome)
        .await
        .unwrap();
    let records = store.dispatches(&scope(), execution).await.unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].outcome, Some(outcome.clone()));
    assert_eq!(
        store.finish_dispatch(&scope(), &first, &outcome).await,
        Err(ConversationStoreError::StaleExecution)
    );
    assert_eq!(
        store.begin_dispatch(&scope(), &first).await,
        Err(ConversationStoreError::StaleExecution)
    );
}

#[tokio::test]
async fn pending_attempts_survive_reopening_the_store() {
    let db = Database::new();
    let execution;
    let pending_attempt;
    {
        let store = db.store();
        execution = running_execution(&store).await;
        pending_attempt = attempt(execution, "call_1");
        store
            .begin_dispatch(&scope(), &pending_attempt)
            .await
            .unwrap();
    }
    let reopened = db.store();
    let records = reopened.dispatches(&scope(), execution).await.unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].attempt, pending_attempt.clone());
    assert!(records[0].outcome.is_none());
    let outcome = ToolOutcome::Error {
        code: "unknown_outcome".to_owned(),
    };
    reopened
        .finish_dispatch(&scope(), &pending_attempt, &outcome)
        .await
        .unwrap();
    let confirmed = reopened.dispatches(&scope(), execution).await.unwrap();
    assert_eq!(confirmed.len(), 1);
    assert_eq!(confirmed[0].outcome, Some(outcome));
    drop(reopened);
    // 已确认的结果在重启后仍可读取，供恢复流程核对。
    let reopened = db.store();
    let confirmed = reopened.dispatches(&scope(), execution).await.unwrap();
    assert_eq!(confirmed.len(), 1);
    assert_eq!(
        confirmed[0].outcome,
        Some(ToolOutcome::Error {
            code: "unknown_outcome".to_owned()
        })
    );
}

#[test]
fn migrates_a_v1_database_to_the_dispatch_journal_schema() {
    let db = Database::new();
    let path = db.0.join("conversation.sqlite");
    drop(db.store());
    {
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "DROP TABLE trip_events;
                 DROP TABLE trip_tasks;
                 DROP TABLE trip_bookings;
                 DROP TABLE trip_itinerary_items;
                 DROP TABLE trip_travelers;
                 DROP TABLE trips;
                 ALTER TABLE conversation_messages DROP COLUMN source;
                 DROP TABLE question_batches;
                 DROP TABLE user_questions;
                 DROP TABLE tool_attempts;
                 DROP TABLE compaction_checkpoints;
                 DROP TABLE projects;
                 DROP INDEX conversations_by_project;
                 ALTER TABLE conversations DROP COLUMN role;
                 ALTER TABLE conversations DROP COLUMN project_id;
                 ALTER TABLE conversation_messages DROP COLUMN blocks;
                 ALTER TABLE tool_calls DROP COLUMN duration_ms;",
            )
            .unwrap();
        connection
            .pragma_update(None, "user_version", 1u32)
            .unwrap();
    }
    drop(db.store());
    let connection = rusqlite::Connection::open(&path).unwrap();
    let version: u32 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 12);
}
