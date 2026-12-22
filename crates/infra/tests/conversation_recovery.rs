use std::path::PathBuf;

use agent_core::conversation::{
    Admission, ConversationScope, ConversationStore, ExecutionState, ExecutionStop, TurnInput,
};
use agent_core::identity::{AgentDid, ConversationId};
use agent_infra::local::SqliteAgentStore;
use chrono::{DateTime, Utc};
use uuid::Uuid;

struct Database(PathBuf);

impl Database {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("soma-recovery-{}", Uuid::new_v4()));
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

#[tokio::test]
async fn reopening_marks_a_running_execution_interrupted_and_allows_retry() {
    let db = Database::new();
    let execution_id;
    {
        let store = db.store();
        let Admission::Started(execution) = store
            .admit(
                &scope(),
                Uuid::now_v7(),
                TurnInput::UserMessage("Run.".to_owned()),
                now(),
            )
            .await
            .unwrap()
        else {
            panic!("fresh admission should start");
        };
        execution_id = execution.execution_id;
    }
    let reopened = db.store();
    assert_eq!(reopened.recover_interrupted(now()).await.unwrap(), 1);
    let latest = reopened.latest_execution(&scope()).await.unwrap();
    assert_eq!(
        latest.state,
        ExecutionState::Stopped(ExecutionStop::Interrupted)
    );
    let retried = reopened
        .admit(
            &scope(),
            Uuid::now_v7(),
            TurnInput::Retry(execution_id),
            now(),
        )
        .await
        .unwrap();
    assert!(matches!(retried, Admission::Started(_)));
}
