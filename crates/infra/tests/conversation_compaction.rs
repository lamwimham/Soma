use std::path::PathBuf;

use agent_core::conversation::{
    Admission, CompactionDraft, ConversationScope, ConversationStore,
    ConversationStoreError as StoreError, Execution, TurnInput, TurnUpdate,
};
use agent_infra::local::SqliteAgentStore;
use chrono::{DateTime, Utc};
use rusqlite::Connection;
use uuid::Uuid;

struct Database(PathBuf);

impl Database {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("soma-compaction-test-{}", Uuid::now_v7()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> PathBuf {
        self.0.join("agent.db")
    }

    fn open(&self) -> SqliteAgentStore {
        SqliteAgentStore::open(&self.path()).unwrap()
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
        agent_did: "did:example:agent".to_owned().try_into().unwrap(),
        conversation_id: Uuid::now_v7().into(),
    }
}

async fn started(store: &SqliteAgentStore, scope: &ConversationScope, text: &str) -> Execution {
    match store
        .admit(
            scope,
            Uuid::now_v7(),
            TurnInput::UserMessage(text.to_owned()),
            now(),
        )
        .await
        .unwrap()
    {
        Admission::Started(execution) => execution,
        Admission::Existing(_) => panic!("fresh request should start"),
    }
}

async fn complete(
    store: &SqliteAgentStore,
    scope: &ConversationScope,
    execution: &Execution,
    reply: &str,
) {
    store
        .commit(
            scope,
            execution.execution_id,
            execution.revision,
            TurnUpdate::Complete {
                reasoning: None,
                reply: reply.to_owned(),
            },
            now(),
        )
        .await
        .unwrap();
}

fn draft(
    from: i64,
    to: i64,
    summary: &str,
    execution_id: Option<agent_core::identity::ExecutionId>,
) -> CompactionDraft {
    CompactionDraft {
        execution_id,
        shadowed_from_message_id: from,
        shadowed_to_message_id: to,
        summary: summary.to_owned(),
        model: "deepseek-chat".to_owned(),
        prompt_version: 1,
        input_tokens: Some(120),
        output_tokens: Some(30),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn commits_checkpoints_with_optimistic_concurrency_and_serves_active_history() {
    let db = Database::new();
    let store = db.open();
    let scope = scope();

    let first = started(&store, &scope, "first question").await;
    complete(&store, &scope, &first, "first reply").await;
    let second = started(&store, &scope, "second question").await;
    complete(&store, &scope, &second, "second reply").await;
    let running = started(&store, &scope, "current question").await;

    assert_eq!(store.latest_checkpoint(&scope).await.unwrap(), None);

    let raw = store.history(&scope, None, 10).await.unwrap();
    assert_eq!(raw.len(), 5);
    let first_active_message = raw[0].message_id;
    let last_completed_message = raw[3].message_id;
    let current_message = raw[4].message_id;

    // 运行中的执行消息（当前问题）不可被遮蔽；已完成历史可以压缩。
    let blocked = draft(
        current_message,
        current_message,
        "cannot shadow current",
        Some(running.execution_id),
    );
    assert_eq!(
        store.commit_compaction(&scope, None, blocked, now()).await,
        Err(StoreError::InvalidCompaction)
    );

    let first_checkpoint = store
        .commit_compaction(
            &scope,
            None,
            draft(
                first_active_message,
                last_completed_message,
                "Earlier: the user asked two questions.",
                Some(second.execution_id),
            ),
            now(),
        )
        .await
        .unwrap();
    assert_eq!(first_checkpoint.previous_checkpoint_id, None);
    assert_eq!(
        first_checkpoint.shadowed_from_message_id,
        first_active_message
    );
    assert_eq!(
        first_checkpoint.shadowed_to_message_id,
        last_completed_message
    );
    assert_eq!(
        first_checkpoint.summary_bytes,
        first_checkpoint.summary.len() as u32
    );
    assert_eq!(
        store.latest_checkpoint(&scope).await.unwrap(),
        Some(first_checkpoint.clone())
    );

    let active = store.active_history(&scope, 10).await.unwrap();
    assert_eq!(
        active.checkpoint.as_ref().map(|c| c.checkpoint_id),
        Some(first_checkpoint.checkpoint_id)
    );
    assert_eq!(
        active
            .messages
            .iter()
            .map(|message| message.message_id)
            .collect::<Vec<_>>(),
        vec![current_message]
    );
    // 原始消息日志保持完整且不可变。
    assert_eq!(store.history(&scope, None, 10).await.unwrap(), raw);

    // 乐观并发：过期 expected_previous 被拒绝。
    assert_eq!(
        store
            .commit_compaction(
                &scope,
                None,
                draft(current_message, current_message, "stale", None),
                now(),
            )
            .await,
        Err(StoreError::InvalidCompaction)
    );
    // 运行中执行已包含在当前活动区间内，仍不可被遮蔽。
    assert_eq!(
        store
            .commit_compaction(
                &scope,
                Some(first_checkpoint.checkpoint_id),
                draft(current_message, current_message, "running", None),
                now(),
            )
            .await,
        Err(StoreError::InvalidCompaction)
    );

    complete(&store, &scope, &running, "current reply").await;
    let raw_after = store.history(&scope, None, 10).await.unwrap();
    assert_eq!(raw_after.len(), 6);
    let second_checkpoint = store
        .commit_compaction(
            &scope,
            Some(first_checkpoint.checkpoint_id),
            draft(
                current_message,
                raw_after[5].message_id,
                "Latest: the user asked a current question.",
                Some(running.execution_id),
            ),
            now(),
        )
        .await
        .unwrap();
    assert_eq!(
        second_checkpoint.previous_checkpoint_id,
        Some(first_checkpoint.checkpoint_id)
    );
    assert_eq!(
        store.latest_checkpoint(&scope).await.unwrap(),
        Some(second_checkpoint.clone())
    );

    let active = store.active_history(&scope, 10).await.unwrap();
    assert_eq!(
        active.checkpoint.as_ref().map(|c| c.checkpoint_id),
        Some(second_checkpoint.checkpoint_id)
    );
    assert!(active.messages.is_empty());
    assert_eq!(store.history(&scope, None, 10).await.unwrap().len(), 6);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejects_invalid_checkpoint_drafts() {
    let db = Database::new();
    let store = db.open();
    let scope = scope();
    let execution = started(&store, &scope, "question").await;
    complete(&store, &scope, &execution, "reply").await;
    let raw = store.history(&scope, None, 10).await.unwrap();

    // 空摘要被拒绝。
    let empty = draft(raw[0].message_id, raw[1].message_id, " ", None);
    assert_eq!(
        store.commit_compaction(&scope, None, empty, now()).await,
        Err(StoreError::InvalidCompaction)
    );
    // 起点不是当前第一条活动消息。
    let wrong_start = draft(raw[1].message_id, raw[1].message_id, "wrong start", None);
    assert_eq!(
        store
            .commit_compaction(&scope, None, wrong_start, now())
            .await,
        Err(StoreError::InvalidCompaction)
    );
    // 终点不存在。
    let wrong_end = draft(
        raw[0].message_id,
        raw[1].message_id + 100,
        "wrong end",
        None,
    );
    assert_eq!(
        store
            .commit_compaction(&scope, None, wrong_end, now())
            .await,
        Err(StoreError::InvalidCompaction)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn migrates_a_v2_database_to_checkpoint_schema() {
    let db = Database::new();
    drop(db.open());
    {
        let connection = Connection::open(db.path()).unwrap();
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
            .pragma_update(None, "user_version", 2u32)
            .unwrap();
    }
    let store = db.open();
    let scope = scope();
    let execution = started(&store, &scope, "after migration").await;
    complete(&store, &scope, &execution, "ok").await;
    assert_eq!(
        store.active_history(&scope, 10).await.unwrap().checkpoint,
        None
    );
    drop(store);

    let connection = Connection::open(db.path()).unwrap();
    let version: u32 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 10);
    let exists: i64 = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'compaction_checkpoints')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(exists, 1);
}
