use std::path::PathBuf;

use agent_core::conversation::{
    Admission, ConversationScope, ConversationStore, ConversationStoreError, ExecutionStop,
    MessageBody, TurnInput, TurnUpdate,
};
use agent_core::identity::{AgentDid, ConversationId, QuestionId, TaskId};
use agent_core::project::{Project, ProjectStatus, ProjectStore, SessionRole};
use agent_core::question::{
    QuestionAnswer, QuestionKind, QuestionOption, QuestionResolution, QuestionSource,
    QuestionStatus, QuestionStore, QuestionStoreError, UserQuestion,
};
use agent_infra::local::SqliteAgentStore;
use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::Connection;
use uuid::Uuid;

struct Database(PathBuf);

impl Database {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("soma-questions-{}", Uuid::now_v7()));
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

fn option(id: &str, label: &str) -> QuestionOption {
    QuestionOption {
        id: id.to_owned(),
        label: label.to_owned(),
        description: None,
    }
}

fn question(
    scope: &ConversationScope,
    prompt: &str,
    expires_at: Option<DateTime<Utc>>,
) -> UserQuestion {
    UserQuestion::new(
        agent(),
        None,
        scope.conversation_id,
        Some(TaskId::from(Uuid::from_u128(9))),
        QuestionSource::Lead,
        QuestionKind::Choice,
        prompt,
        vec![option("tokyo", "Tokyo"), option("kyoto", "Kyoto")],
        true,
        true,
        expires_at,
        now(),
    )
    .unwrap()
}

async fn session(store: &SqliteAgentStore, scope: &ConversationScope) {
    store
        .assign_session(scope, None, SessionRole::Lead, now())
        .await
        .unwrap();
}

#[tokio::test]
async fn reply_admission_is_atomic_and_replayable_across_connections() {
    let db = Database::new();
    let store = db.open();
    let other = db.open();
    let scope = scope(42);
    session(&store, &scope).await;
    let question = store
        .create_question(question(&scope, "Which city?", None))
        .await
        .unwrap();
    let input = TurnInput::QuestionReply {
        question_id: question.question_id,
        resolution: QuestionResolution::Skip,
    };
    let first_id = Uuid::from_u128(1);
    let second_id = Uuid::from_u128(2);
    let (first, second) = tokio::join!(
        store.admit(&scope, first_id, input.clone(), now()),
        other.admit(&scope, second_id, input.clone(), now()),
    );
    let (admission, request_id) = match (first, second) {
        (Ok(admission), Err(ConversationStoreError::ActiveExecution)) => (admission, first_id),
        (Err(ConversationStoreError::ActiveExecution), Ok(admission)) => (admission, second_id),
        result => panic!("expected exactly one admission: {result:?}"),
    };
    let Admission::Started(execution) = admission else {
        panic!("expected a new turn");
    };
    let reopened = db.open();
    let messages = reopened.history(&scope, None, 10).await.unwrap();
    assert_eq!(messages.len(), 1);
    assert!(
        matches!(&messages[0].body, MessageBody::QuestionReply(reply) if reply.question_id == question.question_id)
    );
    assert_eq!(
        reopened
            .admit(&scope, request_id, input.clone(), now())
            .await
            .unwrap(),
        Admission::Existing(execution.clone())
    );
    reopened
        .commit(
            &scope,
            execution.execution_id,
            execution.revision,
            TurnUpdate::Stop(ExecutionStop::Interrupted),
            now(),
        )
        .await
        .unwrap();
    assert_eq!(
        reopened
            .admit(&scope, Uuid::from_u128(3), input, now())
            .await,
        Err(ConversationStoreError::Question(
            QuestionStoreError::NotPending
        ))
    );
}

#[tokio::test]
async fn v6_migration_preserves_pending_questions_and_old_messages() {
    let db = Database::new();
    let scope = scope(43);
    let store = db.open();
    session(&store, &scope).await;
    let question = store
        .create_question(question(&scope, "Still answerable?", None))
        .await
        .unwrap();
    let Admission::Started(execution) = store
        .admit(
            &scope,
            Uuid::from_u128(1),
            TurnInput::UserMessage("Original user text".to_owned()),
            now(),
        )
        .await
        .unwrap()
    else {
        panic!("expected a new turn");
    };
    store
        .commit(
            &scope,
            execution.execution_id,
            execution.revision,
            TurnUpdate::Stop(ExecutionStop::Interrupted),
            now(),
        )
        .await
        .unwrap();
    drop(store);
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
        PRAGMA user_version = 6;",
        )
        .unwrap();
    drop(connection);

    let reopened = db.open();
    assert_eq!(
        reopened.history(&scope, None, 10).await.unwrap()[0].body,
        MessageBody::User("Original user text".to_owned())
    );
    let result = reopened
        .admit(
            &scope,
            Uuid::from_u128(2),
            TurnInput::QuestionReply {
                question_id: question.question_id,
                resolution: QuestionResolution::Skip,
            },
            now(),
        )
        .await
        .unwrap();
    assert!(matches!(result, Admission::Started(_)));
}

#[tokio::test]
async fn persists_questions_and_consumes_answers_exactly_once_per_session() {
    let db = Database::new();
    let scope_a = scope(1);
    let scope_b = scope(2);
    let question_a;
    let question_b;
    {
        let store = db.open();
        session(&store, &scope_a).await;
        session(&store, &scope_b).await;
        question_a = store
            .create_question(question(&scope_a, "Where in Japan?", None))
            .await
            .unwrap();
        question_b = store
            .create_question(question(&scope_b, "Other session?", None))
            .await
            .unwrap();
    }

    let store = db.open();
    let persisted = store.list_questions(&scope_a, true, now()).await.unwrap();
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].question_id, question_a.question_id);
    assert_eq!(persisted[0].status, QuestionStatus::Pending);
    assert_eq!(persisted[0].options.len(), 2);

    let answered = store
        .answer_question(
            &agent(),
            question_a.question_id,
            QuestionAnswer {
                option_id: Some("kyoto".into()),
                text: Some("with tea".into()),
            },
            now() + TimeDelta::seconds(1),
        )
        .await
        .unwrap();
    assert_eq!(answered.status, QuestionStatus::Answered);
    assert_eq!(
        answered.answer,
        Some(QuestionAnswer {
            option_id: Some("kyoto".into()),
            text: Some("with tea".into()),
        })
    );
    assert_eq!(
        store
            .answer_question(
                &agent(),
                question_a.question_id,
                QuestionAnswer {
                    option_id: Some("tokyo".into()),
                    text: None,
                },
                now() + TimeDelta::seconds(2),
            )
            .await,
        Err(QuestionStoreError::NotPending)
    );

    let consumed = store
        .consume_answered_questions(&scope_a, now() + TimeDelta::seconds(3))
        .await
        .unwrap();
    assert_eq!(consumed.len(), 1);
    assert_eq!(consumed[0].question_id, question_a.question_id);
    assert!(consumed[0].consumed_at.is_some());
    assert!(store
        .consume_answered_questions(&scope_a, now() + TimeDelta::seconds(4))
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        store
            .get_question(&agent(), question_a.question_id)
            .await
            .unwrap()
            .consumed_at,
        Some(now() + TimeDelta::seconds(3))
    );
    // 其他 Session 的问题和回答互不可见。
    assert!(store
        .list_questions(&scope_b, false, now())
        .await
        .unwrap()
        .iter()
        .all(|item| item.question_id != question_a.question_id));
    assert_eq!(
        store
            .get_question(&agent(), question_b.question_id)
            .await
            .unwrap()
            .status,
        QuestionStatus::Pending
    );
}

#[tokio::test]
async fn resolves_declined_expired_cancelled_and_project_archived_questions() {
    let db = Database::new();
    let store = db.open();
    let scope = scope(10);
    session(&store, &scope).await;
    let project = Project::new(
        agent(),
        "Trip",
        None,
        Vec::new(),
        None,
        ProjectStatus::Active,
        now(),
    )
    .unwrap();
    store.create_project(project.clone()).await.unwrap();
    store
        .assign_session(&scope, Some(project.project_id), SessionRole::Lead, now())
        .await
        .unwrap();

    let declined = store
        .create_question(question(&scope, "Decline me", None))
        .await
        .unwrap();
    let declined = store
        .decline_question(
            &agent(),
            declined.question_id,
            now() + TimeDelta::seconds(1),
        )
        .await
        .unwrap();
    assert_eq!(declined.status, QuestionStatus::Declined);

    let expiring = store
        .create_question(question(
            &scope,
            "Expire me",
            Some(now() + TimeDelta::seconds(5)),
        ))
        .await
        .unwrap();
    assert_eq!(
        store
            .answer_question(
                &agent(),
                expiring.question_id,
                QuestionAnswer {
                    option_id: Some("tokyo".into()),
                    text: None,
                },
                now() + TimeDelta::seconds(5),
            )
            .await,
        Err(QuestionStoreError::Expired)
    );
    assert_eq!(
        store
            .get_question(&agent(), expiring.question_id)
            .await
            .unwrap()
            .status,
        QuestionStatus::Expired
    );

    let answered = store
        .create_question(question(&scope, "Cancel answered", None))
        .await
        .unwrap();
    store
        .answer_question(
            &agent(),
            answered.question_id,
            QuestionAnswer {
                option_id: Some("tokyo".into()),
                text: None,
            },
            now() + TimeDelta::seconds(2),
        )
        .await
        .unwrap();
    let cancelled = store
        .cancel_question(
            &agent(),
            answered.question_id,
            now() + TimeDelta::seconds(3),
        )
        .await
        .unwrap();
    assert_eq!(cancelled.status, QuestionStatus::Cancelled);
    assert!(store
        .consume_answered_questions(&scope, now() + TimeDelta::seconds(4))
        .await
        .unwrap()
        .is_empty());

    let pending_a = store
        .create_question(question(&scope, "Cancel with project", None))
        .await
        .unwrap();
    let count = store
        .cancel_questions_for_project(&agent(), project.project_id, now() + TimeDelta::seconds(6))
        .await
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(
        store
            .get_question(&agent(), pending_a.question_id)
            .await
            .unwrap()
            .status,
        QuestionStatus::Cancelled
    );
    assert!(store
        .list_questions(&scope, false, now() + TimeDelta::seconds(7))
        .await
        .unwrap()
        .is_empty());

    let pending_b = store
        .create_question(question(&scope, "Cancel with session", None))
        .await
        .unwrap();
    assert_eq!(
        store
            .cancel_questions_for_scope(&scope, now() + TimeDelta::seconds(8))
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .get_question(&agent(), pending_b.question_id)
            .await
            .unwrap()
            .status,
        QuestionStatus::Cancelled
    );
}

#[tokio::test]
async fn migrates_v5_database_to_question_schema() {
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
                 DROP TABLE user_questions;",
            )
            .unwrap();
        connection
            .pragma_update(None, "user_version", 5u32)
            .unwrap();
    }
    let store = db.open();
    let scope = scope(20);
    session(&store, &scope).await;
    let created = store
        .create_question(question(&scope, "After migration", None))
        .await
        .unwrap();
    assert_eq!(
        store
            .get_question(&agent(), created.question_id)
            .await
            .unwrap()
            .prompt,
        "After migration"
    );
    assert_eq!(
        store
            .get_question(&agent(), QuestionId::from(Uuid::from_u128(99)))
            .await,
        Err(QuestionStoreError::NotFound)
    );
    drop(store);
    let version: u32 = Connection::open(db.path())
        .unwrap()
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 12);
}

#[tokio::test]
async fn batch_drafts_survive_reopen_and_submit_atomically() {
    use agent_core::question_batch::{
        BatchAnswer, BatchAnswers, BatchQuestion, BatchStatus, QuestionBatch, QuestionBatchStore,
    };

    let db = Database::new();
    let store = db.open();
    let scope = scope(45);
    session(&store, &scope).await;
    let Admission::Started(origin) = store
        .admit(
            &scope,
            Uuid::now_v7(),
            TurnInput::UserMessage("Plan a trip".into()),
            now(),
        )
        .await
        .unwrap()
    else {
        panic!("expected a new turn");
    };
    let questions = [
        ("city", "Where from?", true),
        ("date", "When?", true),
        ("direct", "Direct flights only?", false),
    ]
    .into_iter()
    .map(|(id, prompt, required)| BatchQuestion {
        id: id.into(),
        prompt: prompt.into(),
        required,
        options: vec![],
        multi_select: false,
        recommended_option_id: None,
        allow_free_text: true,
    })
    .collect();
    let batch = QuestionBatch::new(
        scope.clone(),
        None,
        origin.task_id,
        true,
        questions,
        now(),
        None,
    )
    .unwrap();
    let batch = store.create_batch(batch).await.unwrap();
    let city = BatchAnswer::Answered {
        selected: vec![],
        custom: Some("Maoming".into()),
    };
    let draft = BatchAnswers::from([("city".into(), city.clone())]);
    let saved = store
        .save_batch(&scope, batch.batch_id, 0, draft.clone(), now())
        .await
        .unwrap();
    assert_eq!(saved.revision, 1);
    let other = db.open();
    assert_eq!(
        other.list_batches(&scope, now()).await.unwrap()[0].answers,
        draft
    );
    assert_eq!(
        other
            .save_batch(&scope, batch.batch_id, 0, BatchAnswers::new(), now())
            .await,
        Err(QuestionStoreError::Conflict)
    );
    let final_answers =
        BatchAnswers::from([("city".into(), city), ("date".into(), BatchAnswer::Skipped)]);
    let input = TurnInput::QuestionBatchReply {
        batch_id: batch.batch_id,
        revision: 1,
        answers: final_answers,
    };
    assert_eq!(
        other
            .admit(&scope, Uuid::now_v7(), input.clone(), now())
            .await,
        Err(ConversationStoreError::ActiveExecution)
    );
    store
        .commit(
            &scope,
            origin.execution_id,
            origin.revision,
            TurnUpdate::Complete {
                reply: "Fill out the questions.".into(),
                reasoning: None,
            },
            now(),
        )
        .await
        .unwrap();

    let ordinary = store
        .admit(
            &scope,
            Uuid::now_v7(),
            TurnInput::UserMessage("Check something else".into()),
            now(),
        )
        .await
        .unwrap();
    let Admission::Started(ordinary) = ordinary else {
        panic!("expected a new turn");
    };
    assert_eq!(store.history(&scope, None, 10).await.unwrap().len(), 3);
    store
        .commit(
            &scope,
            ordinary.execution_id,
            ordinary.revision,
            TurnUpdate::Stop(ExecutionStop::Interrupted),
            now(),
        )
        .await
        .unwrap();
    let missing = TurnInput::QuestionBatchReply {
        batch_id: batch.batch_id,
        revision: 1,
        answers: draft,
    };
    assert_eq!(
        other.admit(&scope, Uuid::now_v7(), missing, now()).await,
        Err(ConversationStoreError::Question(
            QuestionStoreError::MissingRequired
        ))
    );
    assert_eq!(
        other.list_batches(&scope, now()).await.unwrap()[0].status,
        BatchStatus::Open
    );

    let request_id = Uuid::now_v7();
    let (first, second) = tokio::join!(
        store.admit(&scope, request_id, input.clone(), now()),
        other.admit(&scope, request_id, input.clone(), now()),
    );
    let execution = match (first.unwrap(), second.unwrap()) {
        (Admission::Started(execution), Admission::Existing(replay))
        | (Admission::Existing(replay), Admission::Started(execution)) => {
            assert_eq!(execution, replay);
            execution
        }
        result => panic!("expected one admission and one replay: {result:?}"),
    };
    let history = other.history(&scope, None, 10).await.unwrap();
    let MessageBody::QuestionBatchReply(reply) = &history.last().unwrap().body else {
        panic!("missing batch reply");
    };
    assert_eq!(reply.items[2].answer, BatchAnswer::Skipped);
    assert_eq!(reply.origin_turn_id, origin.task_id);
    assert_eq!(history.len(), 4);
    assert_eq!(
        other.list_batches(&scope, now()).await.unwrap()[0].status,
        BatchStatus::Submitted
    );
    store
        .commit(
            &scope,
            execution.execution_id,
            execution.revision,
            TurnUpdate::Stop(ExecutionStop::Failed),
            now(),
        )
        .await
        .unwrap();
    let Admission::Started(retry) = store
        .admit(
            &scope,
            Uuid::now_v7(),
            TurnInput::Retry(execution.execution_id),
            now(),
        )
        .await
        .unwrap()
    else {
        panic!("expected a retry");
    };
    assert_eq!(retry.input_message_id, execution.input_message_id);
}

#[tokio::test]
async fn open_batches_respect_session_assignment_expiry_and_archival() {
    use agent_core::question_batch::{
        BatchAnswers, BatchQuestion, BatchStatus, QuestionBatch, QuestionBatchStore,
    };

    let db = Database::new();
    let store = db.open();
    let lead = scope(46);
    let worker = scope(47);
    let mut project = Project::new(
        agent(),
        "Travel",
        None,
        Vec::new(),
        None,
        ProjectStatus::Active,
        now(),
    )
    .unwrap();
    store.create_project(project.clone()).await.unwrap();
    store
        .assign_session(&lead, Some(project.project_id), SessionRole::Lead, now())
        .await
        .unwrap();
    store
        .assign_session(
            &worker,
            Some(project.project_id),
            SessionRole::Worker,
            now(),
        )
        .await
        .unwrap();
    let Admission::Started(origin) = store
        .admit(
            &lead,
            Uuid::now_v7(),
            TurnInput::UserMessage("Plan a trip".into()),
            now(),
        )
        .await
        .unwrap()
    else {
        panic!("expected a new turn");
    };
    let plan = |expires_at| {
        QuestionBatch::new(
            lead.clone(),
            Some(project.project_id),
            origin.task_id,
            true,
            vec![BatchQuestion {
                id: "date".into(),
                prompt: "When?".into(),
                required: true,
                options: vec![],
                multi_select: false,
                recommended_option_id: None,
                allow_free_text: true,
            }],
            now(),
            expires_at,
        )
        .unwrap()
    };
    let archive_batch = store.create_batch(plan(None)).await.unwrap();
    let expiry = now() + TimeDelta::seconds(5);
    let timed_batch = store.create_batch(plan(Some(expiry))).await.unwrap();
    assert!(store.list_batches(&worker, now()).await.unwrap().is_empty());
    assert_eq!(
        store
            .save_batch(
                &worker,
                archive_batch.batch_id,
                0,
                BatchAnswers::new(),
                now()
            )
            .await,
        Err(QuestionStoreError::NotFound)
    );
    assert_eq!(
        store
            .save_batch(&lead, timed_batch.batch_id, 0, BatchAnswers::new(), expiry)
            .await,
        Err(QuestionStoreError::Expired)
    );
    let batch = store
        .list_batches(&lead, expiry)
        .await
        .unwrap()
        .into_iter()
        .find(|batch| batch.batch_id == timed_batch.batch_id)
        .unwrap();
    assert_eq!(batch.status, BatchStatus::Expired);
    project.status = ProjectStatus::Archived;
    store.update_project(project).await.unwrap();
    assert_eq!(
        store
            .save_batch(
                &lead,
                archive_batch.batch_id,
                0,
                BatchAnswers::new(),
                expiry
            )
            .await,
        Err(QuestionStoreError::NotPending)
    );
    let batch = store
        .list_batches(&lead, expiry)
        .await
        .unwrap()
        .into_iter()
        .find(|batch| batch.batch_id == archive_batch.batch_id)
        .unwrap();
    assert_eq!(batch.status, BatchStatus::Cancelled);
}
