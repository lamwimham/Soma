use std::path::PathBuf;

use agent_core::conversation::{
    Admission, ConversationScope, ConversationStore, ConversationStoreError, ExecutionState,
    MessageBody, TurnInput, TurnUpdate,
};
use agent_core::identity::{AgentDid, ConversationId};
use agent_core::project::{
    Project, ProjectStatus, ProjectStore, ProjectStoreError, SessionFilter, SessionRole,
    SessionWorkspace,
};
use agent_infra::local::SqliteAgentStore;
use chrono::{DateTime, Utc};
use rusqlite::Connection;
use uuid::Uuid;

struct Database(PathBuf);

impl Database {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("soma-project-store-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> PathBuf {
        self.0.join("conversation.sqlite")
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

fn agent() -> AgentDid {
    AgentDid::try_from("did:web:local.soma".to_owned()).unwrap()
}

fn scope(id: u128) -> ConversationScope {
    ConversationScope {
        agent_did: agent(),
        conversation_id: ConversationId::from(Uuid::from_u128(id)),
    }
}

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp(1_800_000_000, 0).unwrap()
}

#[tokio::test]
async fn persists_projects_and_isolates_project_and_inbox_sessions() {
    let db = Database::new();
    let store = db.open();
    let trip = Project::new(
        agent(),
        "Tokyo Trip",
        Some("family itinerary"),
        vec!["tokyo".into(), "japan trip".into()],
        Some("/tmp/tokyo"),
        ProjectStatus::Active,
        now(),
    )
    .unwrap();
    let deck = Project::new(
        agent(),
        "Q4 Deck",
        None,
        Vec::new(),
        Some("/tmp/deck"),
        ProjectStatus::Draft,
        now(),
    )
    .unwrap();
    store.create_project(trip.clone()).await.unwrap();
    store.create_project(deck.clone()).await.unwrap();

    let loaded_trip = store.get_project(&agent(), trip.project_id).await.unwrap();
    assert_eq!(loaded_trip, trip);
    assert_eq!(loaded_trip.aliases, vec!["tokyo", "japan trip"]);
    assert_eq!(store.list_projects(&agent()).await.unwrap().len(), 2);

    let trip_lead = scope(1);
    let trip_worker = scope(2);
    let deck_lead = scope(3);
    let inbox = scope(4);
    store
        .assign_session(&trip_lead, Some(trip.project_id), SessionRole::Lead, now())
        .await
        .unwrap();
    store
        .assign_session(
            &trip_worker,
            Some(trip.project_id),
            SessionRole::Worker,
            now(),
        )
        .await
        .unwrap();
    store
        .assign_session(&deck_lead, Some(deck.project_id), SessionRole::Lead, now())
        .await
        .unwrap();
    store
        .assign_session(&inbox, None, SessionRole::Lead, now())
        .await
        .unwrap();

    let trip_sessions = store
        .list_sessions(&agent(), SessionFilter::Project(trip.project_id))
        .await
        .unwrap();
    assert_eq!(trip_sessions.len(), 2);
    assert!(trip_sessions
        .iter()
        .all(|session| session.project_id == Some(trip.project_id)));
    assert!(trip_sessions.iter().any(|session| session.conversation_id
        == trip_lead.conversation_id
        && session.role == SessionRole::Lead));
    assert!(trip_sessions.iter().any(|session| session.conversation_id
        == trip_worker.conversation_id
        && session.role == SessionRole::Worker));

    let deck_sessions = store
        .list_sessions(&agent(), SessionFilter::Project(deck.project_id))
        .await
        .unwrap();
    assert_eq!(deck_sessions.len(), 1);
    assert_eq!(deck_sessions[0].conversation_id, deck_lead.conversation_id);

    let inbox_sessions = store
        .list_sessions(&agent(), SessionFilter::Inbox)
        .await
        .unwrap();
    assert_eq!(inbox_sessions.len(), 1);
    assert_eq!(inbox_sessions[0].conversation_id, inbox.conversation_id);
    assert_eq!(
        store.session_assignment(&inbox).await.unwrap(),
        Some(agent_core::project::SessionAssignment {
            project_id: None,
            role: SessionRole::Lead,
        })
    );

    // 升级 Inbox 会话为项目归属。
    store
        .assign_session(&inbox, Some(trip.project_id), SessionRole::Lead, now())
        .await
        .unwrap();
    assert_eq!(
        store
            .session_assignment(&inbox)
            .await
            .unwrap()
            .unwrap()
            .project_id,
        Some(trip.project_id)
    );
    assert!(store
        .list_sessions(&agent(), SessionFilter::Inbox)
        .await
        .unwrap()
        .is_empty());

    // 归档项目拒绝新的绑定；更新保留已有会话。
    let mut archived = trip.clone();
    archived.status = ProjectStatus::Archived;
    archived.updated_at = now() + chrono::TimeDelta::seconds(1);
    store.update_project(archived).await.unwrap();
    assert_eq!(
        store
            .assign_session(&scope(5), Some(trip.project_id), SessionRole::Lead, now())
            .await,
        Err(ProjectStoreError::Archived)
    );

    // 删除项目将会话解绑到 Inbox，而不是删除历史。
    store
        .delete_project(&agent(), deck.project_id)
        .await
        .unwrap();
    assert_eq!(
        store.get_project(&agent(), deck.project_id).await,
        Err(ProjectStoreError::NotFound)
    );
    assert_eq!(
        store.session_assignment(&deck_lead).await.unwrap(),
        Some(agent_core::project::SessionAssignment {
            project_id: None,
            role: SessionRole::Lead,
        })
    );
    let inbox_sessions = store
        .list_sessions(&agent(), SessionFilter::Inbox)
        .await
        .unwrap();
    assert_eq!(inbox_sessions.len(), 1);
    assert_eq!(inbox_sessions[0].conversation_id, deck_lead.conversation_id);
}

#[tokio::test]
async fn default_project_is_idempotent_and_updates_workspace_root() {
    let db = Database::new();
    let store = db.open();
    assert_eq!(store.default_project(&agent()).await.unwrap(), None);

    let created = store
        .ensure_default_project(&agent(), Some("/tmp/initial"), now())
        .await
        .unwrap();
    assert_eq!(created.name, "Default Project");
    assert_eq!(created.status, ProjectStatus::Active);
    assert_eq!(created.workspace_root.as_deref(), Some("/tmp/initial"));

    let same = store
        .ensure_default_project(&agent(), None, now())
        .await
        .unwrap();
    assert_eq!(same.project_id, created.project_id);
    assert_eq!(same.workspace_root.as_deref(), Some("/tmp/initial"));

    let updated = store
        .ensure_default_project(
            &agent(),
            Some("/tmp/changed"),
            now() + chrono::TimeDelta::seconds(5),
        )
        .await
        .unwrap();
    assert_eq!(updated.project_id, created.project_id);
    assert_eq!(updated.workspace_root.as_deref(), Some("/tmp/changed"));
    assert_eq!(
        store.default_project(&agent()).await.unwrap().unwrap(),
        updated
    );
    let sync = store
        .ensure_default_project_blocking(
            &agent(),
            Some("/tmp/sync"),
            now() + chrono::TimeDelta::seconds(9),
        )
        .unwrap();
    assert_eq!(sync.project_id, created.project_id);
    assert_eq!(sync.workspace_root.as_deref(), Some("/tmp/sync"));
}

#[tokio::test]
async fn migrates_v4_conversations_into_a_default_project_without_losing_history() {
    let db = Database::new();
    let scope = scope(99);
    {
        let store = db.open();
        let request = Uuid::now_v7();
        let Admission::Started(execution) = store
            .admit(
                &scope,
                request,
                TurnInput::UserMessage("legacy plan".into()),
                now(),
            )
            .await
            .unwrap()
        else {
            panic!("expected started execution");
        };
        store
            .commit(
                &scope,
                execution.execution_id,
                0,
                TurnUpdate::Complete {
                    reply: "legacy reply".into(),
                    reasoning: None,
                },
                now(),
            )
            .await
            .unwrap();
    }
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
                 ALTER TABLE conversations DROP COLUMN project_id;",
            )
            .unwrap();
        connection
            .pragma_update(None, "user_version", 4u32)
            .unwrap();
    }

    let store = db.open();
    let version: u32 = Connection::open(db.path())
        .unwrap()
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 12);

    let default = store
        .default_project(&agent())
        .await
        .unwrap()
        .expect("legacy default project");
    assert_eq!(default.name, "Default Project");
    assert_eq!(default.status, ProjectStatus::Active);
    assert_eq!(
        store.session_assignment(&scope).await.unwrap(),
        Some(agent_core::project::SessionAssignment {
            project_id: Some(default.project_id),
            role: SessionRole::Lead,
        })
    );

    let history = store.history(&scope, None, 10).await.unwrap();
    assert_eq!(history.len(), 2);
    assert!(matches!(&history[0].body, MessageBody::User(text) if text == "legacy plan"));
    assert!(
        matches!(&history[1].body, MessageBody::Assistant { text: Some(text), .. } if text == "legacy reply")
    );
    let latest = store.latest_execution(&scope).await.unwrap();
    assert_eq!(latest.state, ExecutionState::Completed);

    let rebound = store
        .ensure_default_project(&agent(), Some("/tmp/legacy-workspace"), now())
        .await
        .unwrap();
    assert_eq!(rebound.project_id, default.project_id);
    assert_eq!(
        rebound.workspace_root.as_deref(),
        Some("/tmp/legacy-workspace")
    );
}

#[tokio::test]
async fn rolls_back_a_failed_v4_to_v5_migration() {
    let db = Database::new();
    let scope = scope(100);
    {
        let store = db.open();
        let Admission::Started(execution) = store
            .admit(
                &scope,
                Uuid::now_v7(),
                TurnInput::UserMessage("legacy plan".into()),
                now(),
            )
            .await
            .unwrap()
        else {
            panic!("expected started execution");
        };
        store
            .commit(
                &scope,
                execution.execution_id,
                0,
                TurnUpdate::Complete {
                    reply: "legacy reply".into(),
                    reasoning: None,
                },
                now(),
            )
            .await
            .unwrap();
    }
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
                 CREATE VIEW projects AS SELECT 1 AS blocked;
                 PRAGMA user_version = 4;",
            )
            .unwrap();
    }

    assert_eq!(
        SqliteAgentStore::open(&db.path()).err(),
        Some(ConversationStoreError::Unavailable)
    );

    let connection = Connection::open(db.path()).unwrap();
    let version: u32 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 4);
    let mut statement = connection
        .prepare("PRAGMA table_info(conversations)")
        .unwrap();
    let columns = statement
        .query_map([], |row| row.get::<_, String>(1))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(!columns.iter().any(|column| column == "project_id"));
    assert!(!columns.iter().any(|column| column == "role"));
    let messages: i64 = connection
        .query_row("SELECT COUNT(*) FROM conversation_messages", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(messages, 2);
}

#[tokio::test]
async fn session_workspace_reads_assignment_role_and_root_together() {
    let db = Database::new();
    let store = db.open();
    let with_root = Project::new(
        agent(),
        "With Root",
        None,
        Vec::new(),
        Some("/tmp/soma-session-workspace-root"),
        ProjectStatus::Active,
        now(),
    )
    .unwrap();
    let without_root = Project::new(
        agent(),
        "Without Root",
        None,
        Vec::new(),
        None,
        ProjectStatus::Active,
        now(),
    )
    .unwrap();
    store.create_project(with_root.clone()).await.unwrap();
    store.create_project(without_root.clone()).await.unwrap();
    let unassigned = scope(21);
    let inbox = scope(22);
    let project_worker = scope(23);
    let project_lead = scope(24);
    store
        .assign_session(&inbox, None, SessionRole::Lead, now())
        .await
        .unwrap();
    store
        .assign_session(
            &project_worker,
            Some(with_root.project_id),
            SessionRole::Worker,
            now(),
        )
        .await
        .unwrap();
    store
        .assign_session(
            &project_lead,
            Some(without_root.project_id),
            SessionRole::Lead,
            now(),
        )
        .await
        .unwrap();

    // 尚无会话记录按 Inbox Lead 处理。
    assert_eq!(
        store.session_workspace(&unassigned).await.unwrap(),
        SessionWorkspace {
            project_id: None,
            role: SessionRole::Lead,
            workspace_root: None,
        }
    );
    assert_eq!(
        store.session_workspace(&inbox).await.unwrap(),
        SessionWorkspace {
            project_id: None,
            role: SessionRole::Lead,
            workspace_root: None,
        }
    );
    assert_eq!(
        store.session_workspace(&project_worker).await.unwrap(),
        SessionWorkspace {
            project_id: Some(with_root.project_id),
            role: SessionRole::Worker,
            workspace_root: Some("/tmp/soma-session-workspace-root".to_owned()),
        }
    );
    assert_eq!(
        store.session_workspace(&project_lead).await.unwrap(),
        SessionWorkspace {
            project_id: Some(without_root.project_id),
            role: SessionRole::Lead,
            workspace_root: None,
        }
    );

    // 删除项目后一次读取即可看到解绑后的 Inbox 归属，不会读到半旧的项目根。
    store
        .delete_project(&agent(), with_root.project_id)
        .await
        .unwrap();
    assert_eq!(
        store.session_workspace(&project_worker).await.unwrap(),
        SessionWorkspace {
            project_id: None,
            role: SessionRole::Worker,
            workspace_root: None,
        }
    );
}
