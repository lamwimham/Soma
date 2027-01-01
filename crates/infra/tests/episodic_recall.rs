use std::path::PathBuf;

use agent_app::session_recall::SessionRecallService;
use agent_core::conversation::{
    Admission, CompactionDraft, ConversationScope, ConversationStore, ConversationStoreError,
    TurnInput, TurnUpdate,
};
use agent_core::identity::AgentDid;
use agent_core::project::{Project, ProjectStatus, ProjectStore, SessionRole};
use agent_core::recall::SessionRecallStore;
use agent_infra::local::{
    SessionHitKind, SessionSearchQuery, SqliteAgentStore, MAX_SESSION_SEARCH_LIMIT,
};
use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::Connection;
use uuid::Uuid;

struct Database(PathBuf);

impl Database {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("soma-episodic-test-{}", Uuid::now_v7()));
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

fn did(value: &str) -> AgentDid {
    AgentDid::try_from(value.to_owned()).unwrap()
}

fn new_scope(agent: &AgentDid) -> ConversationScope {
    ConversationScope {
        agent_did: agent.clone(),
        conversation_id: Uuid::now_v7().into(),
    }
}

async fn add_turn(
    store: &SqliteAgentStore,
    scope: &ConversationScope,
    user: &str,
    reply: &str,
    at: DateTime<Utc>,
) -> (i64, i64) {
    let execution = match store
        .admit(
            scope,
            Uuid::now_v7(),
            TurnInput::UserMessage(user.to_owned()),
            at,
        )
        .await
        .unwrap()
    {
        Admission::Started(execution) => execution,
        Admission::Existing(_) => panic!("fresh request should start"),
    };
    store
        .commit(
            scope,
            execution.execution_id,
            execution.revision,
            TurnUpdate::Complete {
                reply: reply.to_owned(),
                reasoning: Some("PRIVATE_REASONING_DO_NOT_INDEX".to_owned()),
            },
            at,
        )
        .await
        .unwrap();
    let mut ids = store
        .history(scope, None, 10)
        .await
        .unwrap()
        .into_iter()
        .filter(|message| message.execution_id == execution.execution_id)
        .map(|message| message.message_id)
        .collect::<Vec<_>>();
    ids.sort_unstable();
    (ids[0], ids[1])
}

#[tokio::test]
async fn searches_messages_and_checkpoints_with_filters_shadowing_and_agent_scope() {
    let db = Database::new();
    let store = db.open();
    let owner = did("did:example:agent");
    let other = did("did:example:other");
    let scope = new_scope(&owner);
    let other_scope = new_scope(&owner);
    let project = Project::new(
        owner.clone(),
        "Kyoto trip",
        None,
        Vec::new(),
        None,
        ProjectStatus::Active,
        now(),
    )
    .unwrap();
    let project = store.create_project(project).await.unwrap();
    store
        .assign_session(&scope, Some(project.project_id), SessionRole::Lead, now())
        .await
        .unwrap();

    let (user_id, assistant_id) = add_turn(
        &store,
        &scope,
        "Plan Kyoto temples and green tea 绿茶",
        "Visit Fushimi Inari and try matcha",
        now(),
    )
    .await;
    let (other_user_id, _) = add_turn(
        &store,
        &other_scope,
        "Dinner window seat note",
        "Book a window table",
        now() + TimeDelta::seconds(1),
    )
    .await;
    let checkpoint = store
        .commit_compaction(
            &scope,
            None,
            CompactionDraft {
                execution_id: None,
                shadowed_from_message_id: user_id,
                shadowed_to_message_id: assistant_id,
                summary: "Earlier Kyoto temple discussion".to_owned(),
                model: "test".to_owned(),
                prompt_version: 1,
                input_tokens: None,
                output_tokens: None,
            },
            now() + TimeDelta::seconds(2),
        )
        .await
        .unwrap();

    let query = |text: &str| SessionSearchQuery {
        text: text.to_owned(),
        limit: 10,
        conversation_id: None,
        project_id: None,
    };
    let hits = store.search_sessions(&owner, query("Kyoto")).await.unwrap();
    assert!(hits.iter().any(|hit| hit.kind == SessionHitKind::Checkpoint
        && hit.checkpoint_id == Some(checkpoint.checkpoint_id)
        && hit.snippet.contains("Kyoto")));
    let shadowed_user = hits
        .iter()
        .find(|hit| hit.message_id == Some(user_id))
        .expect("shadowed message remains searchable");
    assert!(shadowed_user.shadowed);
    assert_eq!(shadowed_user.role.as_deref(), Some("user"));
    assert!(!hits.iter().any(|hit| hit.message_id == Some(other_user_id)));

    // provider reasoning 不进入索引。
    assert!(store
        .search_sessions(&owner, query("PRIVATE_REASONING"))
        .await
        .unwrap()
        .is_empty());
    // Unicode 字面回退与 FTS 词项乱序都能命中。
    assert!(store
        .search_sessions(&owner, query("绿茶"))
        .await
        .unwrap()
        .iter()
        .any(|hit| hit.message_id == Some(user_id)));
    let reordered = store
        .search_sessions(&owner, query("seat window"))
        .await
        .unwrap();
    assert!(reordered
        .iter()
        .any(|hit| hit.message_id == Some(other_user_id)));

    // conversation/project 过滤与跨 Agent 隔离。
    let by_conversation = store
        .search_sessions(
            &owner,
            SessionSearchQuery {
                conversation_id: Some(other_scope.conversation_id),
                ..query("window")
            },
        )
        .await
        .unwrap();
    assert!(by_conversation
        .iter()
        .all(|hit| hit.conversation_id == other_scope.conversation_id));
    let by_project = store
        .search_sessions(
            &owner,
            SessionSearchQuery {
                project_id: Some(project.project_id),
                ..query("Kyoto")
            },
        )
        .await
        .unwrap();
    assert!(by_project
        .iter()
        .all(|hit| hit.conversation_id == scope.conversation_id));
    assert!(store
        .search_sessions(&other, query("Kyoto"))
        .await
        .unwrap()
        .is_empty());
    assert!(store
        .search_sessions(&other, query("window"))
        .await
        .unwrap()
        .is_empty());

    let limited = store
        .search_sessions(
            &owner,
            SessionSearchQuery {
                limit: 1,
                ..query("Kyoto")
            },
        )
        .await
        .unwrap();
    assert_eq!(limited.len(), 1);
    assert!(matches!(
        store
            .search_sessions(
                &owner,
                SessionSearchQuery {
                    limit: MAX_SESSION_SEARCH_LIMIT + 1,
                    ..query("Kyoto")
                }
            )
            .await,
        Err(ConversationStoreError::InvalidInput)
    ));
    assert!(matches!(
        store.search_sessions(&owner, query("  ")).await,
        Err(ConversationStoreError::InvalidInput)
    ));

    let entry = store
        .session_entry(&owner, scope.conversation_id, Some(user_id), None)
        .await
        .unwrap();
    assert_eq!(entry.content, "Plan Kyoto temples and green tea 绿茶");
    assert!(entry.shadowed);
    let checkpoint_entry = store
        .session_entry(
            &owner,
            scope.conversation_id,
            None,
            Some(checkpoint.checkpoint_id),
        )
        .await
        .unwrap();
    assert_eq!(checkpoint_entry.kind, SessionHitKind::Checkpoint);
    assert_eq!(checkpoint_entry.content, "Earlier Kyoto temple discussion");
    assert!(matches!(
        store
            .session_entry(&other, scope.conversation_id, Some(user_id), None)
            .await,
        Err(ConversationStoreError::NotFound)
    ));
    assert!(matches!(
        store
            .session_entry(&owner, scope.conversation_id, Some(i64::MAX), None)
            .await,
        Err(ConversationStoreError::NotFound)
    ));
    assert!(matches!(
        store
            .session_entry(&owner, scope.conversation_id, None, None)
            .await,
        Err(ConversationStoreError::InvalidInput)
    ));
}

#[tokio::test]
async fn schema_v11_migration_backfills_existing_messages_and_checkpoints() {
    let db = Database::new();
    let owner = did("did:example:agent");
    let scope = new_scope(&owner);
    let message_id;
    let checkpoint_id;
    {
        let store = db.open();
        let (user_id, assistant_id) = add_turn(
            &store,
            &scope,
            "Harbor ferry schedule",
            "Ferry leaves at noon",
            now(),
        )
        .await;
        message_id = user_id;
        let checkpoint = store
            .commit_compaction(
                &scope,
                None,
                CompactionDraft {
                    execution_id: None,
                    shadowed_from_message_id: user_id,
                    shadowed_to_message_id: assistant_id,
                    summary: "Earlier ferry planning summary".to_owned(),
                    model: "test".to_owned(),
                    prompt_version: 1,
                    input_tokens: None,
                    output_tokens: None,
                },
                now() + TimeDelta::seconds(1),
            )
            .await
            .unwrap();
        checkpoint_id = checkpoint.checkpoint_id;
    }
    {
        let connection = Connection::open(db.path()).unwrap();
        connection
            .execute_batch(
                "DROP TRIGGER conversation_messages_session_fts_insert;
                 DROP TRIGGER conversation_messages_session_fts_delete;
                 DROP TRIGGER compaction_checkpoints_session_fts_insert;
                 DROP TRIGGER compaction_checkpoints_session_fts_delete;
                 DROP TABLE session_fts;
                 PRAGMA user_version = 10;",
            )
            .unwrap();
    }
    let store = db.open();
    let hits = store
        .search_sessions(
            &owner,
            SessionSearchQuery {
                text: "ferry".to_owned(),
                limit: 10,
                conversation_id: None,
                project_id: None,
            },
        )
        .await
        .unwrap();
    assert!(hits.iter().any(|hit| hit.message_id == Some(message_id)));
    assert!(hits
        .iter()
        .any(|hit| hit.checkpoint_id == Some(checkpoint_id)));
    let connection = Connection::open(db.path()).unwrap();
    let version: u32 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 15);
}

#[tokio::test]
async fn session_recall_service_uses_core_port_and_validates_queries() {
    let db = Database::new();
    let store = db.open();
    let owner = did("did:example:agent");
    let scope = new_scope(&owner);
    let (user_id, _assistant_id) = add_turn(
        &store,
        &scope,
        "Harbor ferry schedule",
        "Ferry leaves at noon",
        now(),
    )
    .await;
    let service = SessionRecallService::new(&store);
    let hits = service
        .search(
            &owner,
            SessionSearchQuery {
                text: "ferry".to_owned(),
                limit: 5,
                conversation_id: None,
                project_id: None,
            },
        )
        .await
        .unwrap();
    assert!(hits.iter().any(|hit| hit.message_id == Some(user_id)));
    let entry = service
        .entry(&owner, scope.conversation_id, Some(user_id), None)
        .await
        .unwrap();
    assert_eq!(entry.content, "Harbor ferry schedule");
    assert_eq!(
        service
            .search(
                &owner,
                SessionSearchQuery {
                    text: " ".to_owned(),
                    limit: 0,
                    conversation_id: None,
                    project_id: None,
                },
            )
            .await,
        Err(ConversationStoreError::InvalidInput)
    );
    assert_eq!(
        service
            .entry(&owner, scope.conversation_id, None, None)
            .await,
        Err(ConversationStoreError::InvalidInput)
    );
}
