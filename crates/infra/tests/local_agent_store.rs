use std::path::{Path, PathBuf};

use agent_app::memory::{MemoryDraft, MemoryService};
use agent_core::conversation::{
    assistant_blocks, Admission, AssistantBlock, ConversationScope, ConversationStore,
    ConversationStoreError as StoreError, Execution, ExecutionState, ExecutionStop, MessageBody,
    ToolCallRecord, ToolOutcome, TurnInput, TurnUpdate, MAX_HISTORY_PAGE,
};
use agent_core::identity::AgentDid;
use agent_core::memory::{
    MemoryId, MemoryItem, MemoryKind, MemoryProvenance, MemoryQuery, MemoryQueryError,
    MemoryStatus, MemoryStore, MemoryStoreError,
};
use agent_infra::local::SqliteAgentStore;
use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::Connection;
use serde_json::json;
use uuid::Uuid;

struct Database(PathBuf);

impl Database {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("soma-local-test-{}", Uuid::now_v7()));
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
    DateTime::from_timestamp(1_800_000_000, 987_654_321).unwrap()
}

fn scope() -> ConversationScope {
    ConversationScope {
        agent_did: "did:example:agent".to_owned().try_into().unwrap(),
        conversation_id: Uuid::now_v7().into(),
    }
}

fn message() -> TurnInput {
    TurnInput::UserMessage("What is the saved preference?".into())
}

async fn start(store: &dyn ConversationStore, scope: &ConversationScope) -> Execution {
    match store
        .admit(scope, Uuid::now_v7(), message(), now())
        .await
        .unwrap()
    {
        Admission::Started(execution) => execution,
        Admission::Existing(_) => panic!("fresh request should start"),
    }
}

fn tool_step(ids: &[&str]) -> TurnUpdate {
    TurnUpdate::ToolStep {
        awaiting_input: false,
        reasoning: None,
        assistant_text: Some("I'll look that up.".into()),
        calls: ids
            .iter()
            .map(|id| ToolCallRecord {
                duration_ms: None,
                call_id: (*id).into(),
                name: "memory_search".into(),
                arguments: json!({"query": "preference"}),
                outcome: ToolOutcome::Result {
                    value: json!({"source": "message:4"}),
                },
            })
            .collect(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admission_is_atomic_across_connections_and_idempotent_after_restart() {
    let db = Database::new();
    let first = db.open();
    let second = db.open();
    let scope = scope();
    let identifier = Uuid::now_v7();
    let (one, two) = tokio::join!(
        first.admit(&scope, identifier, message(), now()),
        second.admit(&scope, identifier, message(), now()),
    );
    let ((Ok(Admission::Started(execution)), Ok(Admission::Existing(same)))
    | (Ok(Admission::Existing(same)), Ok(Admission::Started(execution)))) = (one, two)
    else {
        panic!("exactly one new execution is required");
    };
    assert_eq!(same, execution);
    assert_eq!(first.history(&scope, None, 10).await.unwrap().len(), 1);

    let independent = ConversationScope {
        conversation_id: Uuid::now_v7().into(),
        ..scope.clone()
    };
    assert_ne!(
        start(&second, &independent).await.execution_id,
        execution.execution_id
    );
    assert_eq!(
        second.admit(&scope, Uuid::now_v7(), message(), now()).await,
        Err(StoreError::ActiveExecution)
    );
    assert_eq!(
        second
            .admit(&independent, identifier, message(), now())
            .await,
        Err(StoreError::RequestConflict)
    );
    assert_eq!(
        second
            .admit(
                &scope,
                identifier,
                TurnInput::UserMessage("other".into()),
                now()
            )
            .await,
        Err(StoreError::RequestConflict)
    );

    let contested = ConversationScope {
        conversation_id: Uuid::now_v7().into(),
        ..scope.clone()
    };
    let (one, two) = tokio::join!(
        first.admit(&contested, Uuid::now_v7(), message(), now()),
        second.admit(&contested, Uuid::now_v7(), message(), now()),
    );
    assert!(matches!(
        (one, two),
        (Ok(Admission::Started(_)), Err(StoreError::ActiveExecution))
            | (Err(StoreError::ActiveExecution), Ok(Admission::Started(_)))
    ));

    drop((first, second));
    let reopened = db.open();
    assert_eq!(reopened.latest_execution(&scope).await.unwrap(), execution);
    assert_eq!(
        reopened.admit(&scope, identifier, message(), now()).await,
        Ok(Admission::Existing(execution))
    );
}

#[tokio::test]
async fn recovery_returns_only_committed_scoped_steps_and_retry_fences_stale_updates() {
    let db = Database::new();
    let initial = db.open();
    let scope = scope();
    let first = start(&initial, &scope).await;
    let update = tool_step(&["model-call-2", "model-call-1"]);
    let checkpoint = initial
        .commit(&scope, first.execution_id, 0, update.clone(), now())
        .await
        .unwrap();
    assert_eq!(checkpoint.revision, 1);

    assert_eq!(
        initial
            .commit(
                &scope,
                first.execution_id,
                1,
                tool_step(&["new-call", "model-call-1"]),
                now()
            )
            .await,
        Err(StoreError::InvalidInput)
    );
    assert_eq!(initial.latest_execution(&scope).await.unwrap(), checkpoint);
    drop(initial);

    let reopened = db.open();
    assert_eq!(reopened.latest_execution(&scope).await.unwrap(), checkpoint);
    let page = reopened.history(&scope, None, 1).await.unwrap();
    let TurnUpdate::ToolStep {
        assistant_text,
        calls,
        ..
    } = update
    else {
        unreachable!()
    };
    let expected_blocks = assistant_blocks(None, assistant_text.as_deref(), &calls);
    assert_eq!(
        page[0].body,
        MessageBody::Assistant {
            text: assistant_text,
            tool_calls: calls,
            blocks: expected_blocks,
        }
    );
    let earlier = reopened
        .history(&scope, Some(page[0].message_id), 1)
        .await
        .unwrap();
    assert_eq!(earlier[0].message_id, first.input_message_id);
    assert!(matches!(earlier[0].body, MessageBody::User(_)));
    assert_eq!(
        reopened.history(&scope, None, MAX_HISTORY_PAGE + 1).await,
        Err(StoreError::InvalidInput)
    );

    let outsider = ConversationScope {
        agent_did: "did:example:other".to_owned().try_into().unwrap(),
        ..scope.clone()
    };
    assert!(reopened
        .history(&outsider, None, 10)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        reopened.latest_execution(&outsider).await,
        Err(StoreError::NotFound)
    );
    let interrupted = TurnUpdate::Stop(ExecutionStop::Interrupted);
    assert_eq!(
        reopened
            .commit(&outsider, first.execution_id, 1, interrupted.clone(), now())
            .await,
        Err(StoreError::NotFound)
    );
    assert_eq!(
        reopened
            .commit(&scope, first.execution_id, 0, interrupted.clone(), now())
            .await,
        Err(StoreError::StaleExecution)
    );
    assert_eq!(
        reopened
            .commit(&scope, first.execution_id, 1, interrupted, now())
            .await
            .unwrap()
            .state,
        ExecutionState::Stopped(ExecutionStop::Interrupted)
    );
    let retry_id = Uuid::now_v7();
    let retry = TurnInput::Retry(first.execution_id);
    let Admission::Started(second) = reopened
        .admit(&scope, retry_id, retry.clone(), now())
        .await
        .unwrap()
    else {
        panic!("retry should start a new execution");
    };
    assert_eq!(second.task_id, first.task_id);
    assert_eq!(second.input_message_id, first.input_message_id);
    assert_ne!(second.execution_id, first.execution_id);
    assert_eq!(second.previous_execution_id, Some(first.execution_id));
    assert_eq!(
        reopened.admit(&scope, retry_id, retry, now()).await,
        Ok(Admission::Existing(second.clone()))
    );

    let reply = TurnUpdate::Complete {
        reasoning: None,
        reply: "Preference found".into(),
    };
    assert_eq!(
        reopened
            .commit(&scope, first.execution_id, 2, reply.clone(), now())
            .await,
        Err(StoreError::StaleExecution)
    );
    let completed = reopened
        .commit(&scope, second.execution_id, 0, reply, now())
        .await
        .unwrap();
    assert_eq!(completed.state, ExecutionState::Completed);
    assert_eq!(completed.ended_at, Some(now()));
    drop(reopened);

    let reopened = db.open();
    assert_eq!(reopened.latest_execution(&scope).await.unwrap(), completed);
    let history = reopened.history(&scope, None, 10).await.unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(
        history[2].body,
        MessageBody::Assistant {
            text: Some("Preference found".into()),
            tool_calls: vec![],
            blocks: vec![AssistantBlock::Text {
                text: "Preference found".into(),
            }],
        }
    );
    assert_eq!(
        reopened
            .admit(
                &scope,
                Uuid::now_v7(),
                TurnInput::Retry(first.execution_id),
                now()
            )
            .await,
        Err(StoreError::InvalidRetry)
    );
}

#[tokio::test]
async fn confirmed_memory_reopens_searches_in_stable_order_and_deletes_in_scope() {
    let db = Database::new();
    let store = db.open();
    let scope = scope();
    let source = start(&store, &scope).await;
    let memory = MemoryService::new(&store);
    let retained = memory
        .capture(
            MemoryDraft::new(
                scope.agent_did.clone(),
                MemoryKind::Preference,
                "Green TEA 绿茶 %_".into(),
                MemoryProvenance::AgentConfirmed,
                now(),
            )
            .with_source_ref(Some(format!("message:{}", source.input_message_id))),
        )
        .await
        .unwrap();
    let mut tie = retained.clone();
    tie.memory_id = MemoryId::from(Uuid::from_u128(1));
    store.upsert(tie.clone()).await.unwrap();
    let mut older = retained.clone();
    older.memory_id = MemoryId::from(Uuid::from_u128(2));
    older.updated_at = now() - TimeDelta::nanoseconds(1);
    store.upsert(older).await.unwrap();
    let other_agent = "did:example:other".to_owned().try_into().unwrap();
    assert!(matches!(
        store.get(&other_agent, retained.memory_id).await,
        Err(MemoryStoreError::NotFound)
    ));
    assert!(matches!(
        store.delete(&other_agent, retained.memory_id).await,
        Err(MemoryStoreError::NotFound)
    ));
    let mut private = retained.clone();
    private.agent_did = other_agent.clone();
    private.content = "Private tea".into();
    store.upsert(private.clone()).await.unwrap();
    drop(store);

    let reopened = db.open();
    let later = ConversationScope {
        conversation_id: Uuid::now_v7().into(),
        ..scope.clone()
    };
    let later_turn = start(&reopened, &later).await;
    assert_ne!(later_turn.input_message_id, source.input_message_id);
    let memory = MemoryService::new(&reopened);
    let query = MemoryQuery::new(" tea ".into(), 2).unwrap();
    let hits = memory
        .search(&later.agent_did, query.clone())
        .await
        .unwrap();
    assert_eq!(
        hits.iter().map(|hit| &hit.item).collect::<Vec<_>>(),
        vec![&tie, &retained]
    );
    assert_eq!(
        reopened.search(&other_agent, &query).await.unwrap()[0].item,
        private
    );
    for literal in ["绿茶", "%_"] {
        let query = MemoryQuery::new(literal.into(), 5).unwrap();
        assert_eq!(
            reopened
                .search(&scope.agent_did, &query)
                .await
                .unwrap()
                .len(),
            3
        );
        assert!(reopened
            .search(&other_agent, &query)
            .await
            .unwrap()
            .is_empty());
    }
    assert!(matches!(
        reopened
            .search(
                &scope.agent_did,
                &MemoryQuery {
                    text: "tea".into(),
                    limit: 0,
                    as_of: None,
                    scope_kind: None,
                    scope_id: None,
                    kind: None,
                    status: None,
                }
            )
            .await,
        Err(MemoryStoreError::InvalidQuery(
            MemoryQueryError::InvalidLimit
        ))
    ));
    assert_eq!(
        memory
            .inspect(&scope.agent_did, retained.memory_id)
            .await
            .unwrap(),
        retained
    );
    memory
        .delete(&scope.agent_did, retained.memory_id)
        .await
        .unwrap();
    assert!(matches!(
        reopened.get(&scope.agent_did, retained.memory_id).await,
        Err(MemoryStoreError::NotFound)
    ));
    assert_eq!(
        reopened
            .get(&other_agent, retained.memory_id)
            .await
            .unwrap(),
        private
    );
}

#[tokio::test]
async fn failed_admission_leaves_no_partial_input_and_the_request_can_be_retried() {
    let db = Database::new();
    let store = db.open();
    let connection = Connection::open(db.path()).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER fail_execution BEFORE INSERT ON executions
         BEGIN SELECT RAISE(ABORT, 'simulated write failure'); END;",
        )
        .unwrap();
    let scope = scope();
    let id = Uuid::now_v7();
    assert_eq!(
        store.admit(&scope, id, message(), now()).await,
        Err(StoreError::Unavailable)
    );
    drop(store);

    for table in [
        "conversations",
        "conversation_messages",
        "tasks",
        "executions",
    ] {
        let count: u32 = connection
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
    connection
        .execute_batch("DROP TRIGGER fail_execution")
        .unwrap();
    drop(connection);
    let reopened = db.open();
    assert!(matches!(
        reopened.admit(&scope, id, message(), now()).await,
        Ok(Admission::Started(_))
    ));
}

#[test]
fn rejects_foreign_future_corrupt_and_unavailable_databases() {
    fn unavailable(path: &Path) {
        assert!(matches!(
            SqliteAgentStore::open(path),
            Err(StoreError::Unavailable)
        ));
    }

    let db = Database::new();
    unavailable(&db.0.join("missing/agent.db"));

    let foreign = db.0.join("foreign.db");
    let connection = Connection::open(&foreign).unwrap();
    connection
        .execute_batch("CREATE TABLE unrelated (id INTEGER)")
        .unwrap();
    unavailable(&foreign);
    assert_eq!(
        connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        0
    );

    let path = db.path();
    std::fs::write(&path, b"not a sqlite database").unwrap();
    unavailable(&path);

    let future = db.0.join("future.db");
    drop(SqliteAgentStore::open(&future).unwrap());
    let connection = Connection::open(&future).unwrap();
    connection.pragma_update(None, "user_version", 15).unwrap();
    unavailable(&future);
    assert_eq!(
        connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        15
    );
}

#[tokio::test]
async fn persists_ordered_blocks_and_tool_durations_and_migrates_v3_legacy_rows() {
    let db = Database::new();
    let store = db.open();
    let scope = scope();
    let execution = start(&store, &scope).await;
    store
        .commit(
            &scope,
            execution.execution_id,
            0,
            TurnUpdate::ToolStep {
                awaiting_input: false,
                assistant_text: Some("Narration.".into()),
                reasoning: Some("Plan the lookup.".into()),
                calls: vec![ToolCallRecord {
                    call_id: "call_1".into(),
                    name: "memory_search".into(),
                    arguments: json!({"query": "tea"}),
                    outcome: ToolOutcome::Result {
                        value: json!({"matches": []}),
                    },
                    duration_ms: Some(42),
                }],
            },
            now(),
        )
        .await
        .unwrap();
    store
        .commit(
            &scope,
            execution.execution_id,
            1,
            TurnUpdate::Complete {
                reply: "Final answer.".into(),
                reasoning: Some("Summarize the result.".into()),
            },
            now(),
        )
        .await
        .unwrap();
    drop(store);

    let reopened = db.open();
    let history = reopened.history(&scope, None, 10).await.unwrap();
    assert_eq!(history.len(), 3);
    let MessageBody::Assistant {
        text,
        tool_calls,
        blocks,
    } = &history[1].body
    else {
        panic!("expected assistant tool step");
    };
    assert_eq!(text.as_deref(), Some("Narration."));
    assert_eq!(tool_calls[0].duration_ms, Some(42));
    assert_eq!(
        blocks,
        &vec![
            AssistantBlock::Reasoning {
                text: "Plan the lookup.".into(),
            },
            AssistantBlock::Text {
                text: "Narration.".into(),
            },
            AssistantBlock::ToolCall {
                call_id: "call_1".into(),
            },
        ]
    );
    let MessageBody::Assistant {
        text,
        tool_calls,
        blocks,
    } = &history[2].body
    else {
        panic!("expected assistant final step");
    };
    assert_eq!(text.as_deref(), Some("Final answer."));
    assert!(tool_calls.is_empty());
    assert_eq!(
        blocks,
        &vec![
            AssistantBlock::Reasoning {
                text: "Summarize the result.".into(),
            },
            AssistantBlock::Text {
                text: "Final answer.".into(),
            },
        ]
    );
    drop(reopened);

    // 模拟 v3 数据库：移除 v4 新增列后重新打开，迁移应保留旧消息并合成兼容块。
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
                 DROP TABLE projects;
                 DROP INDEX conversations_by_project;
                 ALTER TABLE conversations DROP COLUMN role;
                 ALTER TABLE conversations DROP COLUMN project_id;
                 ALTER TABLE conversation_messages DROP COLUMN blocks;
                 ALTER TABLE tool_calls DROP COLUMN duration_ms;",
            )
            .unwrap();
        connection
            .pragma_update(None, "user_version", 3u32)
            .unwrap();
    }
    let migrated = db.open();
    let legacy = migrated.history(&scope, None, 10).await.unwrap();
    assert_eq!(legacy.len(), 3);
    let MessageBody::Assistant {
        tool_calls, blocks, ..
    } = &legacy[1].body
    else {
        panic!("expected migrated assistant step");
    };
    assert_eq!(tool_calls[0].duration_ms, None);
    assert_eq!(
        blocks,
        &vec![
            AssistantBlock::Text {
                text: "Narration.".into(),
            },
            AssistantBlock::ToolCall {
                call_id: "call_1".into(),
            },
        ]
    );
    let MessageBody::Assistant { blocks, .. } = &legacy[2].body else {
        panic!("expected migrated final step");
    };
    assert_eq!(
        blocks,
        &vec![AssistantBlock::Text {
            text: "Final answer.".into(),
        }]
    );
    drop(migrated);
    let connection = Connection::open(db.path()).unwrap();
    let version: u32 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 14);
    let blocks_column: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('conversation_messages') WHERE name = 'blocks'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let duration_column: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('tool_calls') WHERE name = 'duration_ms'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!((blocks_column, duration_column), (1, 1));
}

#[tokio::test]
async fn candidates_stay_out_of_search_until_confirmed_and_validity_is_enforced_at_query_time() {
    let db = Database::new();
    let store = db.open();
    let agent: AgentDid = "did:example:agent".to_owned().try_into().unwrap();
    let memory = MemoryService::new(&store);
    let candidate = memory
        .propose(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Preference,
                "Prefers aisle seats near the window".to_owned(),
                MemoryProvenance::AgentInferred,
                now(),
            )
            .with_source_ref(Some("conversation:1".to_owned())),
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .search(
                &agent,
                &MemoryQuery::new("window".into(), 5).unwrap().at(now())
            )
            .await
            .unwrap(),
        Vec::new()
    );
    assert_eq!(
        store
            .list(&agent, MemoryStatus::Candidate, 5)
            .await
            .unwrap(),
        vec![candidate.clone()]
    );
    assert!(matches!(
        store.list(&agent, MemoryStatus::Active, 0).await,
        Err(MemoryStoreError::InvalidQuery(
            MemoryQueryError::InvalidLimit
        ))
    ));
    // FTS 词项 AND 匹配：词序与正文不同也能命中。
    let confirmed = memory
        .confirm(&agent, candidate.memory_id, now() + TimeDelta::seconds(1))
        .await
        .unwrap();
    assert_eq!(
        store
            .search(
                &agent,
                &MemoryQuery::new("window aisle".into(), 5)
                    .unwrap()
                    .at(now())
            )
            .await
            .unwrap()
            .into_iter()
            .map(|matched| matched.item)
            .collect::<Vec<_>>(),
        vec![confirmed.clone()]
    );
    assert!(store
        .list(&agent, MemoryStatus::Candidate, 5)
        .await
        .unwrap()
        .is_empty());

    let mut expiring = memory
        .capture(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Constraint,
                "Trip flight departs Friday".into(),
                MemoryProvenance::UserAuthored,
                now(),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    expiring.valid_from = Some(now());
    expiring.valid_to = Some(now() + TimeDelta::days(1));
    store.upsert(expiring.clone()).await.unwrap();
    let query = MemoryQuery::new("flight".into(), 5).unwrap();
    assert_eq!(
        store
            .search(&agent, &query.clone().at(now() + TimeDelta::hours(1)))
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(store
        .search(&agent, &query.at(now() + TimeDelta::days(2)))
        .await
        .unwrap()
        .is_empty());

    let mut replacement = memory
        .propose(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Preference,
                "Prefers exit row seats".into(),
                MemoryProvenance::AgentInferred,
                now(),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    replacement.supersedes_id = Some(confirmed.memory_id);
    store.upsert(replacement.clone()).await.unwrap();
    memory
        .confirm(&agent, replacement.memory_id, now() + TimeDelta::seconds(2))
        .await
        .unwrap();
    assert!(store
        .search(
            &agent,
            &MemoryQuery::new("window".into(), 5).unwrap().at(now())
        )
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        memory
            .inspect(&agent, confirmed.memory_id)
            .await
            .unwrap()
            .status,
        MemoryStatus::Superseded
    );
    // 特殊字符查询走字面回退，不会把 FTS 语法注入查询。
    assert!(store
        .search(
            &agent,
            &MemoryQuery::new("* OR \"window\"".into(), 5)
                .unwrap()
                .at(now())
        )
        .await
        .is_ok());
}

#[tokio::test]
async fn schema_v9_migration_backfills_existing_memory_into_fts() {
    let db = Database::new();
    let agent: AgentDid = "did:example:agent".to_owned().try_into().unwrap();
    {
        let store = db.open();
        let item = MemoryItem::new(
            agent.clone(),
            MemoryKind::Note,
            "Harbor ferry schedule 绿茶".to_owned(),
            MemoryProvenance::UserAuthored,
            None,
            now(),
        )
        .unwrap();
        store.upsert(item).await.unwrap();
    }
    {
        let connection = Connection::open(db.path()).unwrap();
        connection
            .execute_batch(
                "DROP TRIGGER memory_items_fts_insert;
                 DROP TRIGGER memory_items_fts_delete;
                 DROP TRIGGER memory_items_fts_update;
                 DROP TABLE memory_fts;
                 DROP TABLE trip_events;
                 DROP TABLE trip_tasks;
                 DROP TABLE trip_bookings;
                 DROP TABLE trip_itinerary_items;
                 DROP TABLE trip_travelers;
                 DROP TABLE trips;
                 PRAGMA user_version = 8;",
            )
            .unwrap();
    }
    let reopened = db.open();
    for text in ["ferry", "绿茶"] {
        let hits = reopened
            .search(&agent, &MemoryQuery::new(text.into(), 5).unwrap().at(now()))
            .await
            .unwrap();
        assert_eq!(hits.len(), 1, "{text}");
    }
    let connection = Connection::open(db.path()).unwrap();
    let version: u32 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 14);
    let indexed: i64 = connection
        .query_row("SELECT COUNT(*) FROM memory_fts", [], |row| row.get(0))
        .unwrap();
    assert_eq!(indexed, 1);
}
