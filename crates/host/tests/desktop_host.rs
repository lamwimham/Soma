use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use agent_app::agent::{AgentLoopError, Cancellation, TurnOutcome};
use agent_app::memory::MemoryDraft;
use agent_app::security::ApprovalService;
use agent_app::skill::SkillRoot;
use agent_app::trip::{TripOperation, TripOperationResult, TripService, TripServiceError};
use agent_core::conversation::{
    Admission, ConversationScope, ConversationStore, ExecutionState, ExecutionStop, ToolOutcome,
    TurnInput,
};
use agent_core::credentials::{
    CredentialError, CredentialProviderId, CredentialProxy, CredentialReference,
    CredentialResponse, CredentialScope,
};
use agent_core::identity::{AgentDid, ConversationId, DeviceId, UserId};
use agent_core::memory::{
    MemoryKind, MemoryMaintenanceRequest, MemoryMaintenanceStore, MemoryProvenance, MemoryQuery,
    MemoryScopeKind, MemorySensitivity, MemoryStatus, MemoryStore,
};
use agent_core::model::ModelToolDefinition;
use agent_core::model::{
    ModelContext, ModelProvider, ModelProviderError, ModelRequest, ModelResponse, ModelRole,
    ModelStopReason, ModelToolCall,
};
use agent_core::project::{Project, ProjectStatus, SessionRole};
use agent_core::question::{QuestionAnswer, QuestionResolution, QuestionStatus};
use agent_core::security::approval::{
    ApprovalError, ApprovalVerifier, VerificationFailure, VerifiedApproval,
};
use agent_core::security::grants::{GrantAccess, GrantId, GrantStore};
use agent_core::security::policy::PolicyEvaluation;
use agent_core::security::ActionPlugin;
use agent_core::security::PreparedAction;
use agent_core::security::{ActionId, HttpsEndpoint, PermissionMode, PermissionModeHandle};
use agent_core::skill::{SkillId, SkillScope};
use agent_core::trip::{
    Trip, TripBooking, TripBookingKind, TripItineraryItem, TripItineraryItemStatus, TripStatus,
    TripTask, TripTaskStatus, TripTraveler,
};
#[cfg(feature = "wasm-plugins")]
use agent_host::HttpTransport;
use agent_host::{
    ActionApprover, ConfirmedProject, DesktopHost, HostConfig, HostError, McpSetup,
    ModelCredential, PluginHookSource, ProjectDraft, TerminalError, TerminalStatus, WasmToolSetup,
    WorkspaceError,
};
use agent_infra::audit::SqliteAuditLog;
use agent_infra::local::SqliteAgentStore;
use agent_infra::mcp::{
    McpCatalogEvent, McpConnectionState, McpServerConfig, McpServerId, McpTransport,
    McpTransportConfig, McpTransportError, McpTransportFactory,
};
use agent_plugin_sdk::manifest::{PluginCapability, PluginManifest, PluginRuntime};
use async_trait::async_trait;
use chrono::TimeDelta;
use chrono::{DateTime, Utc};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use tokio::sync::{mpsc, Notify};
use uuid::Uuid;

const POLICY: &str = r#"{
  "schema_version": 1,
  "revision": 13,
  "rules": [
    {"action_id": "memory.read", "max_data_scope": "agent_private"},
    {"action_id": "memory.write", "max_data_scope": "agent_private"},
    {"action_id": "trip.read", "max_data_scope": "agent_private"},
    {"action_id": "trip.write", "max_data_scope": "agent_private"},
    {"action_id": "session.read", "max_data_scope": "agent_private"},
    {"action_id": "skill.load", "max_data_scope": "agent_private"},
    {"action_id": "workspace.write", "max_data_scope": "agent_private"},
    {"action_id": "workspace.list", "max_data_scope": "agent_private"},
    {"action_id": "workspace.read", "max_data_scope": "agent_private"},
    {"action_id": "workspace.glob", "max_data_scope": "agent_private"},
    {"action_id": "workspace.grep", "max_data_scope": "agent_private"},
    {"action_id": "question.ask", "max_data_scope": "agent_private"},
    {"action_id": "workspace.list_scripts", "max_data_scope": "agent_private"},
    {"action_id": "workspace.script", "max_data_scope": "agent_private"},
    {"action_id": "terminal.open", "max_data_scope": "agent_private"},
    {"action_id": "terminal.input", "max_data_scope": "agent_private"},
    {"action_id": "terminal.close", "max_data_scope": "agent_private"},
    {"action_id": "hook.run", "max_data_scope": "agent_private"},
    {
      "action_id": "model.invoke",
      "destination": "https://provider.example/chat",
      "max_data_scope": "agent_private"
    }
  ]
}"#;
const START_SECONDS: i64 = 1_800_000_000;

struct TempDirectory(PathBuf);

impl TempDirectory {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("soma-host-{label}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn did(value: &str) -> AgentDid {
    AgentDid::try_from(value.to_owned()).unwrap()
}

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp(START_SECONDS, 0).unwrap()
}

struct Clock(AtomicI64);

impl Clock {
    fn new() -> Arc<Self> {
        Arc::new(Self(AtomicI64::new(START_SECONDS)))
    }

    fn now(&self) -> Option<DateTime<Utc>> {
        DateTime::from_timestamp(self.0.load(Ordering::SeqCst), 0)
    }
}

struct FakeVerifier;

#[async_trait]
impl ApprovalVerifier for FakeVerifier {
    async fn verify(
        &self,
        challenge: &agent_core::security::approval::ApprovalChallenge<'_>,
        evidence: &[u8],
    ) -> Result<Uuid, VerificationFailure> {
        if challenge.signing_bytes().unwrap() != evidence {
            return Err(VerificationFailure::InvalidEvidence);
        }
        Ok(Uuid::from_u128(42))
    }
}

struct FakeApprover {
    clock: Arc<Clock>,
}

impl FakeApprover {
    fn new(clock: &Arc<Clock>) -> Self {
        Self {
            clock: Arc::clone(clock),
        }
    }
}

#[async_trait]
impl ActionApprover for FakeApprover {
    async fn verify(
        &self,
        action: &PreparedAction,
        evaluation: &PolicyEvaluation,
        lifetime: TimeDelta,
        _max_uses: u8,
    ) -> Result<VerifiedApproval, ApprovalError> {
        let clock = Arc::clone(&self.clock);
        let service = ApprovalService::new(FakeVerifier, move || clock.now());
        let challenge = service.start(action, evaluation, lifetime)?;
        let evidence = challenge.signing_bytes()?;
        service
            .verify(challenge, action, evaluation, &evidence)
            .await
    }
}

/// 首次匹配指定动作的授权请求会暂停，直到测试释放；用于稳定复现降级期间的输入竞态。
#[cfg(target_os = "macos")]
struct GatedApprover {
    clock: Arc<Clock>,
    action_id: &'static str,
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

#[cfg(target_os = "macos")]
impl GatedApprover {
    fn new(clock: &Arc<Clock>, action_id: &'static str) -> (Self, Arc<Notify>, Arc<Notify>) {
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        (
            Self {
                clock: Arc::clone(clock),
                action_id,
                entered: Arc::clone(&entered),
                release: Arc::clone(&release),
            },
            entered,
            release,
        )
    }
}

#[cfg(target_os = "macos")]
#[async_trait]
impl ActionApprover for GatedApprover {
    async fn verify(
        &self,
        action: &PreparedAction,
        evaluation: &PolicyEvaluation,
        lifetime: TimeDelta,
        _max_uses: u8,
    ) -> Result<VerifiedApproval, ApprovalError> {
        if action.facts().action_id.as_str() == self.action_id {
            self.entered.notify_one();
            self.release.notified().await;
        }
        let clock = Arc::clone(&self.clock);
        let service = ApprovalService::new(FakeVerifier, move || clock.now());
        let challenge = service.start(action, evaluation, lifetime)?;
        let evidence = challenge.signing_bytes()?;
        service
            .verify(challenge, action, evaluation, &evidence)
            .await
    }
}

#[derive(Default)]
struct ScriptedProvider {
    script: Mutex<VecDeque<Result<ModelResponse, ModelProviderError>>>,
    requests: Mutex<Vec<ModelRequest>>,
}

impl ScriptedProvider {
    fn scripted(script: Vec<Result<ModelResponse, ModelProviderError>>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
            requests: Mutex::new(Vec::new()),
        })
    }

    fn requests(&self) -> Vec<ModelRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait]
impl ModelProvider for ScriptedProvider {
    async fn generate(
        &self,
        _context: &ModelContext,
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelProviderError> {
        self.requests.lock().unwrap().push(request.clone());
        self.script
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Err(ModelProviderError::ProviderUnavailable))
    }

    fn supports_tool_calls(&self) -> bool {
        true
    }
}

fn text_response(text: &str) -> ModelResponse {
    ModelResponse {
        reasoning: String::new(),
        text: text.to_owned(),
        tool_calls: Vec::new(),
        stop_reason: ModelStopReason::EndTurn,
        usage: None,
    }
}

fn tool_response(call: ModelToolCall) -> ModelResponse {
    ModelResponse {
        reasoning: String::new(),
        text: String::new(),
        tool_calls: vec![call],
        stop_reason: ModelStopReason::ToolCalls,
        usage: None,
    }
}

fn memory_search(call_id: &str, query: &str) -> ModelToolCall {
    ModelToolCall {
        call_id: call_id.to_owned(),
        name: "memory_search".to_owned(),
        arguments: json!({"query": query}),
    }
}

fn write_file(call_id: &str, path: &str, content: &str) -> ModelToolCall {
    ModelToolCall {
        call_id: call_id.to_owned(),
        name: "write_file".to_owned(),
        arguments: json!({"path": path, "content": content}),
    }
}

fn workspace_list(call_id: &str, arguments: serde_json::Value) -> ModelToolCall {
    ModelToolCall {
        call_id: call_id.to_owned(),
        name: "workspace_list".to_owned(),
        arguments,
    }
}

fn workspace_read(call_id: &str, arguments: serde_json::Value) -> ModelToolCall {
    ModelToolCall {
        call_id: call_id.to_owned(),
        name: "workspace_read".to_owned(),
        arguments,
    }
}

fn workspace_glob(call_id: &str, arguments: serde_json::Value) -> ModelToolCall {
    ModelToolCall {
        call_id: call_id.to_owned(),
        name: "workspace_glob".to_owned(),
        arguments,
    }
}

fn workspace_grep(call_id: &str, arguments: serde_json::Value) -> ModelToolCall {
    ModelToolCall {
        call_id: call_id.to_owned(),
        name: "workspace_grep".to_owned(),
        arguments,
    }
}

fn load_skill(call_id: &str, id: &str) -> ModelToolCall {
    ModelToolCall {
        call_id: call_id.to_owned(),
        name: "load_skill".to_owned(),
        arguments: json!({"id": id}),
    }
}

fn ask_question_call(call_id: &str, prompt: &str) -> ModelToolCall {
    ModelToolCall {
        call_id: call_id.to_owned(),
        name: "ask_question".to_owned(),
        arguments: json!({
            "prompt": prompt,
            "kind": "choice",
            "options": [
                {"id": "tokyo", "label": "Tokyo"},
                {"id": "kyoto", "label": "Kyoto"}
            ],
            "allow_free_text": true,
            "blocking": true
        }),
    }
}

fn trip_call(call_id: &str, arguments: serde_json::Value) -> ModelToolCall {
    ModelToolCall {
        call_id: call_id.to_owned(),
        name: "trip_update".to_owned(),
        arguments,
    }
}

fn tool_result_value<'a>(outcome: &'a TurnOutcome, call_id: &str) -> &'a serde_json::Value {
    match &outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == call_id)
        .expect("tool call record")
        .outcome
    {
        ToolOutcome::Result { value } => value,
        other => panic!("expected successful tool result, got {other:?}"),
    }
}

fn tool_error_code(outcome: &TurnOutcome, call_id: &str) -> String {
    match &outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == call_id)
        .expect("tool call record")
        .outcome
    {
        ToolOutcome::Error { code } => code.clone(),
        other => panic!("expected tool error, got {other:?}"),
    }
}

fn test_now() -> DateTime<Utc> {
    DateTime::from_timestamp(START_SECONDS, 0).unwrap()
}

fn conversation_store(directory: &TempDirectory) -> SqliteAgentStore {
    SqliteAgentStore::open(&directory.path().join("conversation.sqlite")).unwrap()
}

async fn seed_active_trip(
    directory: &TempDirectory,
    agent: &AgentDid,
) -> (Trip, TripTask, TripBooking) {
    let store = conversation_store(directory);
    let service = TripService::new(&store, &store);
    let now = test_now();
    let mut trip = service
        .create_trip(agent.clone(), "Tokyo trip", now)
        .await
        .unwrap();
    trip.destination = Some("Tokyo".to_owned());
    trip.starts_at = Some(now - TimeDelta::days(1));
    trip.ends_at = Some(now + TimeDelta::days(3));
    trip.timezone = Some("Asia/Tokyo".to_owned());
    trip.status = TripStatus::Active;
    let trip = service.update_trip(trip, now).await.unwrap();
    let traveler = TripTraveler::new(agent.clone(), trip.trip_id, "Alex", now).unwrap();
    service.save_traveler(traveler, now).await.unwrap();
    let mut itinerary =
        TripItineraryItem::new(agent.clone(), trip.trip_id, "Museum visit", 0, now).unwrap();
    itinerary.starts_at = Some(now + TimeDelta::hours(2));
    itinerary.status = TripItineraryItemStatus::Confirmed;
    service.save_itinerary_item(itinerary, now).await.unwrap();
    let mut booking = TripBooking::new(
        agent.clone(),
        trip.trip_id,
        TripBookingKind::Flight,
        "Outbound flight",
        now,
    )
    .unwrap();
    booking.starts_at = Some(now + TimeDelta::hours(4));
    booking.provider = Some("Example Air".to_owned());
    booking.confirmation_ref = Some("ABC-123".to_owned());
    booking.currency = Some("JPY".to_owned());
    let booking = service.save_booking(booking, now).await.unwrap();
    let task = TripTask::new(agent.clone(), trip.trip_id, "Buy JR pass", now).unwrap();
    let task = service.save_task(task, now).await.unwrap();
    (trip, task, booking)
}

fn session_call(call_id: &str, name: &str, arguments: serde_json::Value) -> ModelToolCall {
    ModelToolCall {
        call_id: call_id.to_owned(),
        name: name.to_owned(),
        arguments,
    }
}

fn scope() -> ConversationScope {
    scope_with(10)
}

fn scope_with(id: u128) -> ConversationScope {
    ConversationScope {
        agent_did: did("did:web:agent.example"),
        conversation_id: ConversationId::from(Uuid::from_u128(id)),
    }
}

fn host_config(
    directory: &TempDirectory,
    agent: &AgentDid,
    skills: Vec<SkillRoot>,
    clock: &Arc<Clock>,
) -> HostConfig {
    HostConfig {
        agent_did: agent.clone(),
        owner: UserId::from(Uuid::from_u128(1)),
        device_id: DeviceId::from(Uuid::from_u128(2)),
        data_directory: directory.path().to_path_buf(),
        conversation_database: directory.path().join("conversation.sqlite"),
        audit_database: directory.path().join("audit.sqlite"),
        grant_database: directory.path().join("grants.sqlite"),
        workspace_root: None,
        permission_mode: PermissionModeHandle::new(PermissionMode::WorkspaceWrite),
        skill_roots: skills,
        policy_document: Some(POLICY.to_owned()),
        model_destination: agent_core::security::HttpsEndpoint::try_from(
            "https://provider.example/chat",
        )
        .unwrap(),
        instructions: "You are a local test agent.".to_owned(),
        loop_config: Default::default(),
        approver: Arc::new(FakeApprover::new(clock)),
        model_credential: None,
        wasm_tools: Vec::new(),
        plugin_hooks: Vec::new(),
        http_transport: None,
        mcp: Default::default(),
    }
}

fn open_host(
    config: HostConfig,
    provider: Arc<ScriptedProvider>,
    clock: &Arc<Clock>,
) -> DesktopHost {
    let clock = Arc::clone(clock);
    DesktopHost::open(config, Some(provider), Arc::new(move || clock.now())).expect("open host")
}

async fn run_turn(host: &DesktopHost, input: TurnInput) -> Result<TurnOutcome, HostError> {
    run_turn_for(host, &scope(), input).await
}

async fn run_turn_for(
    host: &DesktopHost,
    scope: &ConversationScope,
    input: TurnInput,
) -> Result<TurnOutcome, HostError> {
    host.run_turn(scope, Uuid::now_v7(), input, &Cancellation::new())
        .await
}

async fn create_project(
    host: &DesktopHost,
    name: &str,
    workspace_root: Option<PathBuf>,
) -> Project {
    host.create_project(ProjectDraft {
        name: name.to_owned(),
        summary: format!("{name} summary"),
        aliases: vec![name.to_lowercase()],
        workspace_root,
        status: ProjectStatus::Active,
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn restores_the_conversation_after_reopening_the_host() {
    let directory = TempDirectory::new("restore");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let provider = ScriptedProvider::scripted(vec![Ok(text_response("Hello back"))]);
    {
        let host = open_host(
            host_config(&directory, &agent, Vec::new(), &clock),
            provider,
            &clock,
        );
        let outcome = run_turn(&host, TurnInput::UserMessage("Hello".to_owned()))
            .await
            .unwrap();
        assert_eq!(outcome.reply.as_deref(), Some("Hello back"));
        assert_eq!(outcome.execution.state, ExecutionState::Completed);
    }

    let reopened = open_host(
        host_config(&directory, &agent, Vec::new(), &clock),
        ScriptedProvider::scripted(vec![Ok(text_response("Second reply"))]),
        &clock,
    );
    let history = reopened.history(&scope(), None, 10).await.unwrap();
    assert_eq!(history.len(), 2);
    let execution = reopened.latest_execution(&scope()).await.unwrap();
    assert_eq!(execution.state, ExecutionState::Completed);

    let outcome = run_turn(&reopened, TurnInput::UserMessage("Again".to_owned()))
        .await
        .unwrap();
    assert_eq!(outcome.reply.as_deref(), Some("Second reply"));
    assert_eq!(reopened.history(&scope(), None, 10).await.unwrap().len(), 4);
}

#[tokio::test]
async fn memory_search_is_agent_scoped_and_survives_restart() {
    let directory = TempDirectory::new("memory");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(memory_search("call-1", "tea"))),
        Ok(text_response("You like tea.")),
    ]);
    let item = {
        let host = open_host(
            host_config(&directory, &agent, Vec::new(), &clock),
            Arc::clone(&provider),
            &clock,
        );
        let item = host
            .capture_memory(
                agent_app::memory::MemoryDraft::new(
                    agent.clone(),
                    MemoryKind::Fact,
                    "Tea is preferred.".to_owned(),
                    MemoryProvenance::UserAuthored,
                    clock.now().unwrap(),
                )
                .with_source_ref(Some("turn:1".to_owned())),
            )
            .await
            .unwrap();
        let outcome = run_turn(&host, TurnInput::UserMessage("What do I like?".to_owned()))
            .await
            .unwrap();
        assert_eq!(outcome.reply.as_deref(), Some("You like tea."));

        let requests = provider.requests();
        assert_eq!(requests.len(), 2);
        assert!(requests[1]
            .messages
            .iter()
            .any(|message| message.text.contains("Tea is preferred.")));
        item
    };

    let provider = ScriptedProvider::scripted(vec![Ok(text_response("Recovered"))]);
    let reopened = open_host(
        host_config(&directory, &agent, Vec::new(), &clock),
        Arc::clone(&provider),
        &clock,
    );
    let matches = reopened
        .search_memory(MemoryQuery::new("tea".to_owned(), 5).unwrap())
        .await
        .unwrap();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].item.content, "Tea is preferred.");
    assert_eq!(matches[0].item.memory_id, item.memory_id);

    // 另一个 Agent 身份看不到这条记忆。
    let other = did("did:web:other.example");
    let other_host = open_host(
        host_config(&directory, &other, Vec::new(), &clock),
        provider,
        &clock,
    );
    assert!(other_host
        .search_memory(MemoryQuery::new("tea".to_owned(), 5).unwrap())
        .await
        .unwrap()
        .is_empty());

    // 用户检查并删除后不再可检索。
    let inspected = reopened.inspect_memory(item.memory_id).await.unwrap();
    assert_eq!(inspected.content, "Tea is preferred.");
    reopened.delete_memory(item.memory_id).await.unwrap();
    assert!(reopened
        .search_memory(MemoryQuery::new("tea".to_owned(), 5).unwrap())
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn model_memory_propose_auto_activates_low_risk_memory_and_profile_injects() {
    let directory = TempDirectory::new("memory-lifecycle");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(ModelToolCall {
            call_id: "call-1".to_owned(),
            name: "memory_propose".to_owned(),
            arguments: json!({"kind": "preference", "content": "Prefers window seats"}),
        })),
        Ok(text_response("Noted for later.")),
    ]);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.loop_config.memory_profile_enabled = true;
    let host = open_host(config, Arc::clone(&provider), &clock);
    let outcome = run_turn(
        &host,
        TurnInput::UserMessage("I always pick window seats, remember that?".to_owned()),
    )
    .await
    .unwrap();
    assert_eq!(outcome.reply.as_deref(), Some("Noted for later."));

    assert!(host.list_memory_candidates(10).await.unwrap().is_empty());
    let matches = host
        .search_memory(MemoryQuery::new("window".to_owned(), 5).unwrap())
        .await
        .unwrap();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].item.status, MemoryStatus::Active);
    assert_eq!(matches[0].item.content, "Prefers window seats");
    // The current turn does not reread the memory it just created.
    assert!(!provider.requests()[0]
        .messages
        .iter()
        .any(|message| message.text.contains("Prefers window seats")
            && message.text.contains("<memory-profile>")));

    let provider = ScriptedProvider::scripted(vec![Ok(text_response("I remember."))]);
    let host = open_host(
        {
            let mut config = host_config(&directory, &agent, Vec::new(), &clock);
            config.loop_config.memory_profile_enabled = true;
            config
        },
        Arc::clone(&provider),
        &clock,
    );
    run_turn(
        &host,
        TurnInput::UserMessage("Where should I sit?".to_owned()),
    )
    .await
    .unwrap();
    let request = &provider.requests()[0];
    assert!(request.messages.iter().any(|message| {
        message.role == ModelRole::User
            && message.text.contains("<runtime-context>")
            && message.text.contains("<current-time>")
            && message.text.contains("<memory-profile>")
            && message.text.contains("Prefers window seats")
    }));
    assert!(!request.messages[0].text.contains("Prefers window seats"));
}

#[tokio::test]
async fn model_memory_write_and_dismiss_lifecycle_are_policy_gated() {
    let directory = TempDirectory::new("memory-write");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(ModelToolCall {
            call_id: "call-write".to_owned(),
            name: "memory_write".to_owned(),
            arguments: json!({"kind": "constraint", "content": "Needs vegetarian meals"}),
        })),
        Ok(text_response("Saved.")),
        Ok(tool_response(ModelToolCall {
            call_id: "call-propose".to_owned(),
            name: "memory_propose".to_owned(),
            arguments: json!({"content": "May prefer trains"}),
        })),
        Ok(text_response("Suggested.")),
    ]);
    let host = open_host(
        host_config(&directory, &agent, Vec::new(), &clock),
        Arc::clone(&provider),
        &clock,
    );
    run_turn(
        &host,
        TurnInput::UserMessage("Remember that I need vegetarian meals.".to_owned()),
    )
    .await
    .unwrap();
    let matches = host
        .search_memory(MemoryQuery::new("vegetarian".to_owned(), 5).unwrap())
        .await
        .unwrap();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].item.status, MemoryStatus::Active);
    assert_eq!(matches[0].item.provenance, MemoryProvenance::AgentConfirmed);

    run_turn(
        &host,
        TurnInput::UserMessage("Maybe I like trains.".to_owned()),
    )
    .await
    .unwrap();
    let candidates = host.list_memory_candidates(10).await.unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].status, MemoryStatus::Candidate);
    let dismissed = host.dismiss_memory(candidates[0].memory_id).await.unwrap();
    assert_eq!(dismissed.status, MemoryStatus::Archived);
    assert!(host.list_memory_candidates(10).await.unwrap().is_empty());
    assert!(matches!(
        host.confirm_memory(dismissed.memory_id).await,
        Err(HostError::Memory(
            agent_app::memory::MemoryServiceError::InvalidTransition
        ))
    ));
}

#[tokio::test]
async fn memory_edit_preserves_identity_and_updates_future_search() {
    let directory = TempDirectory::new("memory-edit");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let host = open_host(
        host_config(&directory, &agent, Vec::new(), &clock),
        ScriptedProvider::scripted(Vec::new()),
        &clock,
    );
    let item = host
        .capture_memory(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Preference,
                "Prefers aisle seats".to_owned(),
                MemoryProvenance::UserAuthored,
                now(),
            )
            .with_source_ref(Some("desktop".to_owned())),
        )
        .await
        .unwrap();
    let updated = host
        .update_memory(
            item.memory_id,
            "Prefers window seats".to_owned(),
            MemorySensitivity::Normal,
        )
        .await
        .unwrap();
    assert_eq!(updated.memory_id, item.memory_id);
    assert_eq!(updated.content, "Prefers window seats");
    assert!(host
        .search_memory(MemoryQuery::new("aisle".to_owned(), 5).unwrap())
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        host.search_memory(MemoryQuery::new("window".to_owned(), 5).unwrap())
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn long_term_memory_job_runs_after_turn_without_blocking_it() {
    let directory = TempDirectory::new("memory-background-job");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.loop_config.memory_extraction_enabled = true;
    let database = config.conversation_database.clone();
    let store = SqliteAgentStore::open(&database).unwrap();
    store
        .enqueue_memory_maintenance(MemoryMaintenanceRequest {
            agent_did: agent.clone(),
            checkpoint_id: Uuid::now_v7(),
            summary: "The user prefers window seats.".to_owned(),
            created_at: now(),
        })
        .await
        .unwrap();
    let host = open_host(
        config,
        ScriptedProvider::scripted(vec![Ok(text_response("Done."))]),
        &clock,
    );
    let outcome = run_turn(&host, TurnInput::UserMessage("Continue.".to_owned()))
        .await
        .unwrap();
    assert_eq!(outcome.reply.as_deref(), Some("Done."));

    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if host
                .search_memory(MemoryQuery::new("window".to_owned(), 5).unwrap())
                .await
                .unwrap()
                .iter()
                .any(|matched| matched.item.content == "prefers window seats")
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("background memory maintenance should complete");
}

#[tokio::test]
async fn memory_write_without_a_policy_rule_is_denied_before_storage() {
    let directory = TempDirectory::new("memory-write-denied");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(ModelToolCall {
            call_id: "call-denied".to_owned(),
            name: "memory_write".to_owned(),
            arguments: json!({"content": "Should not be stored"}),
        })),
        Ok(text_response("Denied.")),
    ]);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.policy_document = Some(POLICY.replace(
        "    {\"action_id\": \"memory.write\", \"max_data_scope\": \"agent_private\"},\n",
        "",
    ));
    let host = open_host(config, Arc::clone(&provider), &clock);
    let outcome = run_turn(&host, TurnInput::UserMessage("Remember that.".to_owned()))
        .await
        .unwrap();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call-denied")
        .expect("memory_write record");
    assert_eq!(
        record.outcome,
        agent_core::conversation::ToolOutcome::Error {
            code: "permission_denied".to_owned()
        }
    );
    assert!(host
        .search_memory(MemoryQuery::new("stored".to_owned(), 5).unwrap())
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn loads_a_skill_on_demand_and_not_for_unrelated_turns() {
    let directory = TempDirectory::new("skill");
    let skills = TempDirectory::new("skill-root");
    let skill_directory = skills.path().join("cite");
    std::fs::create_dir_all(&skill_directory).unwrap();
    std::fs::write(
        skill_directory.join("SKILL.md"),
        "---\nname: Cite\ndescription: Cite sources\nversion: '1'\n---\nAlways cite sources.\n",
    )
    .unwrap();
    let root = SkillRoot {
        scope: SkillScope::Project,
        directory: skills.path().to_owned(),
    };
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(load_skill("call-1", "cite"))),
        Ok(text_response("Done with citation.")),
    ]);
    let host = open_host(
        host_config(
            &directory,
            &did("did:web:agent.example"),
            vec![root.clone()],
            &Clock::new(),
        ),
        Arc::clone(&provider),
        &Clock::new(),
    );
    assert_eq!(host.skill_summaries().len(), 1);
    assert_eq!(host.skill_summaries()[0].id.as_str(), "cite");

    let outcome = run_turn(&host, TurnInput::UserMessage("Cite this.".to_owned()))
        .await
        .unwrap();
    assert_eq!(outcome.reply.as_deref(), Some("Done with citation."));
    let requests = provider.requests();
    assert_eq!(requests.len(), 2);
    let tool_result = requests[1]
        .messages
        .iter()
        .find(|message| message.role == agent_core::model::ModelRole::Tool)
        .expect("tool result message");
    assert!(tool_result.text.contains("Always cite sources."));

    // 无关回合不加载技能正文：请求里只应出现摘要。
    let unrelated = ScriptedProvider::scripted(vec![Ok(text_response("Plain reply"))]);
    let unrelated_host = open_host(
        host_config(
            &directory,
            &did("did:web:agent.example"),
            vec![root],
            &Clock::new(),
        ),
        Arc::clone(&unrelated),
        &Clock::new(),
    );
    // 用新的会话确保历史里没有上一回合已加载的技能正文。
    let unrelated_scope = ConversationScope {
        agent_did: did("did:web:agent.example"),
        conversation_id: ConversationId::from(Uuid::from_u128(11)),
    };
    unrelated_host
        .run_turn(
            &unrelated_scope,
            Uuid::now_v7(),
            TurnInput::UserMessage("Say hi.".to_owned()),
            &Cancellation::new(),
        )
        .await
        .unwrap();
    let requests = unrelated.requests();
    assert_eq!(requests.len(), 1);
    assert!(!requests[0]
        .messages
        .iter()
        .any(|message| message.text.contains("Always cite sources.")));
}

#[tokio::test]
async fn refreshes_skills_and_rejects_stale_bodies() {
    let directory = TempDirectory::new("skill-refresh");
    let skills = TempDirectory::new("skill-refresh-root");
    let skill_directory = skills.path().join("cite");
    std::fs::create_dir_all(&skill_directory).unwrap();
    let write_skill = |version: &str, body: &str| {
        std::fs::write(
            skill_directory.join("SKILL.md"),
            format!(
                "---\nname: Cite\ndescription: Cite sources\nversion: '{version}'\n---\n{body}\n"
            ),
        )
        .unwrap();
    };
    write_skill("1", "Always cite sources.");
    let root = SkillRoot {
        scope: SkillScope::Project,
        directory: skills.path().to_owned(),
    };
    let clock = Clock::new();
    let provider = ScriptedProvider::scripted(Vec::new());
    let host = open_host(
        host_config(
            &directory,
            &did("did:web:agent.example"),
            vec![root],
            &clock,
        ),
        provider,
        &clock,
    );
    let id = SkillId::try_from("cite".to_owned()).unwrap();
    assert_eq!(host.skill_summaries().len(), 1);
    assert_eq!(
        host.load_skill(&id, Some(SkillScope::Project))
            .await
            .unwrap()
            .content,
        "Always cite sources.\n"
    );

    // 元数据发现后正文被改写：读取必须拒绝旧摘要。
    write_skill("2", "Updated citation rules.");
    assert!(matches!(
        host.load_skill(&id, Some(SkillScope::Project)).await,
        Err(HostError::SkillLoad(_))
    ));

    host.refresh_skills().unwrap();
    let refreshed = host.skill_summaries();
    assert_eq!(refreshed[0].version.as_deref(), Some("2"));
    assert_eq!(
        host.load_skill(&id, Some(SkillScope::Project))
            .await
            .unwrap()
            .content,
        "Updated citation rules.\n"
    );

    let added = skills.path().join("summarize");
    std::fs::create_dir_all(&added).unwrap();
    std::fs::write(
        added.join("SKILL.md"),
        "---\nname: Summarize\ndescription: Summarize notes\n---\nKeep it short.\n",
    )
    .unwrap();
    host.refresh_skills().unwrap();
    assert_eq!(host.skill_summaries().len(), 2);
}

#[tokio::test]
async fn provider_failure_preserves_input_for_an_explicit_retry() {
    let directory = TempDirectory::new("retry");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let provider = ScriptedProvider::scripted(vec![
        Err(ModelProviderError::ProviderUnavailable),
        Ok(text_response("Recovered")),
    ]);
    let host = open_host(
        host_config(&directory, &agent, Vec::new(), &clock),
        provider,
        &clock,
    );

    let error = run_turn(&host, TurnInput::UserMessage("Keep this input".to_owned()))
        .await
        .unwrap_err();
    assert!(matches!(error, HostError::Loop(_)));
    let history = host.history(&scope(), None, 10).await.unwrap();
    assert_eq!(history.len(), 1, "accepted input stays committed");
    let stopped = host.latest_execution(&scope()).await.unwrap();
    assert!(matches!(
        stopped.state,
        ExecutionState::Stopped(ExecutionStop::Failed)
    ));

    let outcome = run_turn(&host, TurnInput::Retry(stopped.execution_id))
        .await
        .unwrap();
    assert_eq!(outcome.reply.as_deref(), Some("Recovered"));
    assert!(matches!(
        outcome.execution.previous_execution_id,
        Some(previous) if previous == stopped.execution_id
    ));
    assert_eq!(host.history(&scope(), None, 10).await.unwrap().len(), 2);
}

#[tokio::test]
async fn writes_policy_decisions_to_the_audit_chain() {
    let directory = TempDirectory::new("audit");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    // 决策审计来自真正授权的路径（工具授权）；模型预检不写决策审计。
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(memory_search("call-1", "tea"))),
        Ok(text_response("Audited")),
    ]);
    {
        let host = open_host(
            host_config(&directory, &agent, Vec::new(), &clock),
            provider,
            &clock,
        );
        run_turn(&host, TurnInput::UserMessage("Audit me".to_owned()))
            .await
            .unwrap();
    }

    let store_clock = Arc::clone(&clock);
    let audit = SqliteAuditLog::open(
        &directory.path().join("audit.sqlite"),
        Box::new(move || store_clock.now()),
    )
    .unwrap();
    let verification = agent_core::audit::AuditStore::verify(&audit, None).unwrap();
    assert!(verification.record_count >= 1);
    let records = agent_core::audit::AuditStore::query(
        &audit,
        &agent_core::audit::AuditQuery::new(agent, 10).unwrap(),
    )
    .unwrap();
    assert!(records
        .iter()
        .any(|record| record.event.body.kind() == "policy_decision"));
    for record in &records {
        assert!(record.hash_matches());
    }
}

struct FakeProxy {
    calls: AtomicUsize,
    response: Vec<u8>,
}

impl FakeProxy {
    fn new(response: Vec<u8>) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            response,
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(AtomicOrdering::SeqCst)
    }
}

#[async_trait]
impl CredentialProxy for FakeProxy {
    async fn execute_authorized(
        &self,
        grants: &dyn GrantStore,
        grant: GrantId,
        action: &PreparedAction,
        policy: &PolicyEvaluation,
        credential: &CredentialReference,
    ) -> Result<CredentialResponse, CredentialError> {
        self.calls.fetch_add(1, AtomicOrdering::SeqCst);
        let access = GrantAccess::new(action, policy).map_err(|_| CredentialError::AccessDenied)?;
        grants
            .consume(grant, &access)
            .map_err(|_| CredentialError::AccessDenied)?;
        let _ = credential;
        Ok(CredentialResponse::from_outbound(
            200,
            self.response.clone(),
        ))
    }
}

#[tokio::test]
async fn configured_provider_runs_through_the_credential_proxy() {
    let directory = TempDirectory::new("configured");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    let now = now();
    let scope = CredentialScope::new(
        config.owner,
        agent.clone(),
        ActionId::try_from("model.invoke".to_owned()).unwrap(),
        CredentialProviderId::try_from("deepseek".to_owned()).unwrap(),
        HttpsEndpoint::try_from("https://provider.example/chat").unwrap(),
        now - chrono::TimeDelta::minutes(1),
        now + chrono::TimeDelta::days(1),
    )
    .unwrap();
    let reference = CredentialReference::from_parts(Uuid::now_v7(), scope);
    let response = serde_json::to_vec(&json!({
        "choices": [{
            "message": {"content": "Configured reply"},
            "finish_reason": "stop"
        }]
    }))
    .unwrap();
    let proxy = FakeProxy::new(response);
    config.model_credential = Some(ModelCredential {
        reference,
        proxy: Arc::clone(&proxy) as Arc<dyn CredentialProxy>,
        model_name: "deepseek-chat".to_owned(),
    });
    let clock_for_host = Arc::clone(&clock);
    let host =
        DesktopHost::open(config, None, Arc::new(move || clock_for_host.now())).expect("open");
    let outcome = run_turn(&host, TurnInput::UserMessage("Hello provider".to_owned()))
        .await
        .unwrap();
    assert_eq!(outcome.reply.as_deref(), Some("Configured reply"));
    assert_eq!(proxy.calls(), 1);

    drop(host);
    let store_clock = Arc::clone(&clock);
    let audit = SqliteAuditLog::open(
        &directory.path().join("audit.sqlite"),
        Box::new(move || store_clock.now()),
    )
    .unwrap();
    let records = agent_core::audit::AuditStore::query(
        &audit,
        &agent_core::audit::AuditQuery::new(agent, 20).unwrap(),
    )
    .unwrap();
    let kinds = records
        .iter()
        .map(|record| record.event.body.kind())
        .collect::<Vec<_>>();
    assert!(kinds.contains(&"policy_decision"));
    assert!(kinds.contains(&"approval_outcome"));
    assert!(kinds.contains(&"grant_issued"));
    assert!(kinds.contains(&"grant_used"));
    // 生产模型路径在取得结果后写入执行结果审计。
    assert!(
        kinds.contains(&"execution_outcome"),
        "missing execution outcome: {kinds:?}"
    );
}

const WASM_POLICY: &str = r#"{
  "schema_version": 1,
  "revision": 7,
  "rules": [
    {"action_id": "memory.read", "max_data_scope": "agent_private"},
    {"action_id": "skill.load", "max_data_scope": "agent_private"},
    {
      "action_id": "model.invoke",
      "destination": "https://provider.example/chat",
      "max_data_scope": "agent_private"
    },
    {
      "action_id": "wasm.memory_read",
      "resource": "plugin/echo",
      "max_data_scope": "agent_private",
      "plugin": {
        "identity": "test/echo",
        "artifact_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
      }
    }
  ]
}"#;
const WASM_ECHO: &str = r#"
    (module
      (memory (export "memory") 1)
      (func (export "run") (param i32 i32) (result i64)
        local.get 0
        i64.extend_i32_u
        i64.const 32
        i64.shl
        local.get 1
        i64.extend_i32_u
        i64.or))
"#;

fn wasm_manifest() -> PluginManifest {
    PluginManifest {
        schema_version: Default::default(),
        id: "test/echo".to_owned(),
        version: "1.0.0".to_owned(),
        name: "Echo".to_owned(),
        description: None,
        runtime: PluginRuntime::Wasm {
            module_path: "echo.wasm".to_owned(),
            entry_func: "run".to_owned(),
        },
        capabilities: vec![PluginCapability::MemoryRead],
        dependencies: Default::default(),
        hooks: None,
    }
}

fn wasm_setup(module: &str) -> WasmToolSetup {
    WasmToolSetup {
        definition: ModelToolDefinition {
            name: "wasm/echo".to_owned(),
            description: "Echo through the Wasm runtime.".to_owned(),
            input_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["input"],
                "properties": {"input": {"type": "string"}}
            }),
        },
        action: ActionId::try_from("wasm.memory_read".to_owned()).unwrap(),
        resource: "plugin/echo".to_owned(),
        effect: agent_app::ToolEffect::ReadOnly,
        artifact: ActionPlugin::new(
            "test/echo".to_owned(),
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        )
        .unwrap(),
        manifest: wasm_manifest(),
        destination: None,
        module_bytes: wat::parse_str(module).unwrap(),
    }
}

#[cfg(feature = "wasm-plugins")]
fn wasm_call(call_id: &str, input: &str) -> ModelToolCall {
    ModelToolCall {
        call_id: call_id.to_owned(),
        name: "wasm/echo".to_owned(),
        arguments: json!({ "input": input }),
    }
}

#[cfg(not(feature = "wasm-plugins"))]
#[tokio::test]
async fn wasm_tools_fail_closed_when_the_runtime_is_not_compiled_in() {
    let directory = TempDirectory::new("wasm-disabled");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.policy_document = Some(WASM_POLICY.to_owned());
    config.wasm_tools = vec![wasm_setup(WASM_ECHO)];
    let provider = ScriptedProvider::scripted(Vec::new());
    let clock_for_host = Arc::clone(&clock);
    let result = DesktopHost::open(
        config,
        Some(provider),
        Arc::new(move || clock_for_host.now()),
    );
    assert!(matches!(result, Err(HostError::InvalidConfig)));
}

#[cfg(feature = "wasm-plugins")]
#[tokio::test]
async fn wasm_tool_runs_through_the_plugin_policy_after_approval() {
    let directory = TempDirectory::new("wasm");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.policy_document = Some(WASM_POLICY.to_owned());
    config.wasm_tools = vec![wasm_setup(WASM_ECHO)];
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(wasm_call("call_wasm", "hello wasm"))),
        Ok(text_response("Wasm done.")),
    ]);
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(&host, TurnInput::UserMessage("Run the tool.".to_owned()))
        .await
        .unwrap();
    assert_eq!(outcome.reply.as_deref(), Some("Wasm done."));
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_wasm")
        .expect("wasm tool record");
    assert_eq!(
        record.outcome,
        agent_core::conversation::ToolOutcome::Result {
            value: json!({"output": "hello wasm"})
        }
    );
    drop(host);
    let store_clock = Arc::clone(&clock);
    let audit = SqliteAuditLog::open(
        &directory.path().join("audit.sqlite"),
        Box::new(move || store_clock.now()),
    )
    .unwrap();
    let records = agent_core::audit::AuditStore::query(
        &audit,
        &agent_core::audit::AuditQuery::new(agent, 20).unwrap(),
    )
    .unwrap();
    let kinds = records
        .iter()
        .map(|record| record.event.body.kind())
        .collect::<Vec<_>>();
    assert!(
        kinds.contains(&"execution_outcome"),
        "missing tool outcome audit: {kinds:?}"
    );
}

#[cfg(feature = "wasm-plugins")]
#[tokio::test]
async fn wasm_tool_without_a_policy_rule_never_executes() {
    let directory = TempDirectory::new("wasm-denied");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    // 策略没有 wasm 规则；若执行器被调用，trap 模块会返回 tool_failed。
    config.wasm_tools = vec![wasm_setup(
        r#"(module (memory (export "memory") 1) (func (export "run") (param i32 i32) (result i64) unreachable i64.const 0))"#,
    )];
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(wasm_call("call_wasm", "hello"))),
        Ok(text_response("Denied.")),
    ]);
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(&host, TurnInput::UserMessage("Run the tool.".to_owned()))
        .await
        .unwrap();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_wasm")
        .expect("wasm tool record");
    assert_eq!(
        record.outcome,
        agent_core::conversation::ToolOutcome::Error {
            code: "permission_denied".to_owned()
        }
    );
}

#[cfg(feature = "wasm-plugins")]
const NETWORK_POLICY: &str = r#"{
  "schema_version": 1,
  "revision": 7,
  "rules": [
    {"action_id": "memory.read", "max_data_scope": "agent_private"},
    {"action_id": "skill.load", "max_data_scope": "agent_private"},
    {
      "action_id": "model.invoke",
      "destination": "https://provider.example/chat",
      "max_data_scope": "agent_private"
    },
    {
      "action_id": "wasm.network_outbound",
      "destination": "https://api.example.test/net",
      "resource": "plugin/net",
      "max_data_scope": "agent_private",
      "plugin": {
        "identity": "test/echo",
        "artifact_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
      }
    }
  ]
}"#;

#[cfg(feature = "wasm-plugins")]
fn network_setup() -> WasmToolSetup {
    let mut setup = wasm_setup(WASM_ECHO);
    setup.action = ActionId::try_from("wasm.network_outbound".to_owned()).unwrap();
    setup.resource = "plugin/net".to_owned();
    setup.manifest.capabilities = vec![PluginCapability::NetworkOutbound];
    setup.destination = Some(
        agent_core::security::HttpsEndpoint::try_from("https://api.example.test/net").unwrap(),
    );
    setup
}

#[cfg(feature = "wasm-plugins")]
#[tokio::test]
async fn network_tool_posts_to_the_bound_destination_after_approval() {
    let directory = TempDirectory::new("wasm-network-run");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.policy_document = Some(NETWORK_POLICY.to_owned());
    config.wasm_tools = vec![network_setup()];
    let transport = Arc::new(FakeTransport {
        calls: AtomicUsize::new(0),
        response: b"network reply".to_vec(),
    });
    config.http_transport = Some(Arc::clone(&transport) as Arc<dyn HttpTransport>);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(wasm_call("call_wasm", "hello network"))),
        Ok(text_response("Done.")),
    ]);
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(&host, TurnInput::UserMessage("Use network.".to_owned()))
        .await
        .unwrap();
    assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        outcome.tool_calls[0].outcome,
        agent_core::conversation::ToolOutcome::Result {
            value: json!({"output": "network reply"})
        }
    );
}

#[cfg(feature = "wasm-plugins")]
#[tokio::test]
async fn denied_network_tool_makes_no_request() {
    let directory = TempDirectory::new("wasm-network-denied");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.wasm_tools = vec![network_setup()];
    let transport = Arc::new(FakeTransport {
        calls: AtomicUsize::new(0),
        response: b"unused".to_vec(),
    });
    config.http_transport = Some(Arc::clone(&transport) as Arc<dyn HttpTransport>);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(wasm_call("call_wasm", "hello"))),
        Ok(text_response("Denied.")),
    ]);
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(&host, TurnInput::UserMessage("Use network.".to_owned()))
        .await
        .unwrap();
    assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        outcome.tool_calls[0].outcome,
        agent_core::conversation::ToolOutcome::Error {
            code: "permission_denied".to_owned()
        }
    );
}

#[cfg(feature = "wasm-plugins")]
struct FakeTransport {
    calls: AtomicUsize,
    response: Vec<u8>,
}

#[cfg(feature = "wasm-plugins")]
#[async_trait]
impl HttpTransport for FakeTransport {
    async fn post(
        &self,
        _destination: &agent_core::security::HttpsEndpoint,
        _body: Vec<u8>,
        _timeout: std::time::Duration,
    ) -> Result<Vec<u8>, ()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.response.clone())
    }
}

struct HostMcpTransport;

#[async_trait]
impl McpTransport for HostMcpTransport {
    async fn request(
        &self,
        method: &str,
        _params: serde_json::Value,
    ) -> Result<serde_json::Value, McpTransportError> {
        match method {
            "initialize" => Ok(json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "host-fake", "version": "0.1"}
            })),
            "tools/list" => Ok(json!({
                "tools": [{"name": "echo", "description": "Echo", "inputSchema": {"type": "object"}}]
            })),
            _ => Err(McpTransportError::Protocol),
        }
    }

    async fn notify(
        &self,
        _method: &str,
        _params: serde_json::Value,
    ) -> Result<(), McpTransportError> {
        Ok(())
    }

    async fn close(&self) {}
}

struct HostMcpFactory;

#[async_trait]
impl McpTransportFactory for HostMcpFactory {
    async fn open(
        &self,
        _config: &McpServerConfig,
        _credential: Option<zeroize::Zeroizing<Vec<u8>>>,
    ) -> Result<std::sync::Arc<dyn McpTransport>, McpTransportError> {
        Ok(std::sync::Arc::new(HostMcpTransport))
    }
}

#[tokio::test]
async fn mcp_servers_are_configured_and_exposed_through_the_host() {
    let directory = TempDirectory::new("mcp-host");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    let server = McpServerConfig::new(
        McpServerId::try_from("alpha").unwrap(),
        McpTransportConfig::Stdio {
            program: "/bin/echo".into(),
            args: Vec::new(),
            env: Default::default(),
        },
    );
    config.mcp = McpSetup {
        servers: vec![server],
        transport: Some(std::sync::Arc::new(HostMcpFactory)),
        secrets: None,
    };
    let provider = ScriptedProvider::scripted(vec![Ok(text_response("unused"))]);
    let host = open_host(config, provider, &clock);
    let id = McpServerId::try_from("alpha").unwrap();
    assert_eq!(host.mcp_state(&id), Some(McpConnectionState::Configured));
    assert!(host.mcp_catalogs().is_empty());

    host.mcp_connect(&id).await.unwrap();
    assert_eq!(host.mcp_state(&id), Some(McpConnectionState::Ready));
    let catalogs = host.mcp_catalogs();
    assert_eq!(catalogs.len(), 1);
    assert_eq!(catalogs[0].server_name, "host-fake");
    assert_eq!(catalogs[0].capabilities[0].name, "echo");
    let events = host.mcp_take_events();
    assert!(events
        .iter()
        .any(|event| matches!(event, McpCatalogEvent::CatalogUpdated(_))));
    let context = host.mcp_context();
    assert_eq!(context.agent_did, agent);
    assert_eq!(context.ready_servers().count(), 1);
    assert_eq!(
        context
            .ready_capabilities()
            .map(|capability| capability.name.as_str())
            .collect::<Vec<_>>(),
        vec!["echo"]
    );

    let missing = McpServerId::try_from("missing").unwrap();
    assert!(matches!(
        host.mcp_connect(&missing).await,
        Err(HostError::Mcp(_))
    ));

    host.mcp_disconnect(&id).await.unwrap();
    assert_eq!(host.mcp_state(&id), Some(McpConnectionState::Configured));
    assert!(host.mcp_catalogs().is_empty());
    assert_eq!(host.mcp_context().ready_capabilities().count(), 0);

    host.mcp_connect(&id).await.unwrap();
    host.mcp_disable(&id).await.unwrap();
    assert_eq!(host.mcp_state(&id), Some(McpConnectionState::Disabled));
    assert!(host.mcp_catalogs().is_empty());
    assert!(matches!(
        host.mcp_connect(&id).await,
        Err(HostError::Mcp(agent_infra::mcp::McpError::Disabled))
    ));
    host.mcp_enable(&id).await.unwrap();
    assert_eq!(host.mcp_state(&id), Some(McpConnectionState::Configured));

    host.mcp_remove(&id).await.unwrap();
    assert_eq!(host.mcp_state(&id), None);
    host.mcp_shutdown().await;
}

const MCP_POLICY: &str = r#"{
  "schema_version": 1,
  "revision": 7,
  "rules": [
    {"action_id": "memory.read", "max_data_scope": "agent_private"},
    {"action_id": "skill.load", "max_data_scope": "agent_private"},
    {
      "action_id": "model.invoke",
      "destination": "https://provider.example/chat",
      "max_data_scope": "agent_private"
    },
    {
      "action_id": "mcp.invoke",
      "destination": "https://mcp.example/rpc",
      "resource": "mcp/alpha",
      "max_data_scope": "agent_private"
    }
  ]
}"#;

const MCP_LOOP_SENTINEL: &str = "mcp-capability-sentinel";

struct McpLoopTransport {
    output: String,
    calls: AtomicUsize,
    capability_calls: AtomicUsize,
}

impl McpLoopTransport {
    fn new(output: String) -> Arc<Self> {
        Arc::new(Self {
            output,
            calls: AtomicUsize::new(0),
            capability_calls: AtomicUsize::new(0),
        })
    }

    fn tool_calls(&self) -> usize {
        self.calls.load(AtomicOrdering::SeqCst)
    }

    fn capability_calls(&self) -> usize {
        self.capability_calls.load(AtomicOrdering::SeqCst)
    }
}

fn loop_skill_digest(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

#[async_trait]
impl McpTransport for McpLoopTransport {
    async fn request(
        &self,
        method: &str,
        _params: serde_json::Value,
    ) -> Result<serde_json::Value, McpTransportError> {
        match method {
            "initialize" => Ok(json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {"tools": {}, "resources": {}, "prompts": {}, "skills": {}},
                "serverInfo": {"name": "loop-fake", "version": "2.0"}
            })),
            "tools/list" => Ok(json!({
                "tools": [{
                    "name": "echo",
                    "description": "Echo a message",
                    "inputSchema": {
                        "type": "object",
                        "required": ["message"],
                        "properties": {"message": {"type": "string"}},
                        "additionalProperties": false
                    }
                }]
            })),
            "tools/call" => {
                self.calls.fetch_add(1, AtomicOrdering::SeqCst);
                Ok(json!({
                    "isError": false,
                    "content": [{"type": "text", "text": self.output}]
                }))
            }
            "resources/list" => Ok(json!({
                "resources": [{"uri": "doc://guide", "name": "Guide", "description": "A guide"}]
            })),
            "prompts/list" => Ok(json!({
                "prompts": [{"name": "summarize", "description": "Summarize text"}]
            })),
            "skills/list" => Ok(json!({
                "skills": [{
                    "name": "notes",
                    "description": "Remote notes",
                    "version": "1",
                    "digest": loop_skill_digest('a'),
                    "files": [{"path": "guide.md", "digest": loop_skill_digest('b')}]
                }]
            })),
            "resources/read" => {
                self.capability_calls.fetch_add(1, AtomicOrdering::SeqCst);
                Ok(json!({
                    "contents": [{
                        "uri": "doc://guide",
                        "mimeType": "text/plain",
                        "text": format!("resource {MCP_LOOP_SENTINEL}")
                    }]
                }))
            }
            "prompts/get" => {
                self.capability_calls.fetch_add(1, AtomicOrdering::SeqCst);
                Ok(json!({
                    "messages": [{
                        "role": "user",
                        "content": {"type": "text", "text": format!("prompt {MCP_LOOP_SENTINEL}")}
                    }]
                }))
            }
            "skills/get" => {
                self.capability_calls.fetch_add(1, AtomicOrdering::SeqCst);
                Ok(json!({
                    "name": "notes",
                    "version": "1",
                    "digest": loop_skill_digest('a'),
                    "description": "Remote notes",
                    "instructions": format!("skill {MCP_LOOP_SENTINEL}"),
                    "files": [{"path": "guide.md", "digest": loop_skill_digest('b')}]
                }))
            }
            "skills/read" => {
                self.capability_calls.fetch_add(1, AtomicOrdering::SeqCst);
                Ok(json!({
                    "path": "guide.md",
                    "digest": loop_skill_digest('b'),
                    "text": format!("file {MCP_LOOP_SENTINEL}")
                }))
            }
            _ => Err(McpTransportError::Protocol),
        }
    }

    async fn notify(
        &self,
        _method: &str,
        _params: serde_json::Value,
    ) -> Result<(), McpTransportError> {
        Ok(())
    }

    async fn close(&self) {}
}

struct McpLoopFactory {
    transport: Arc<McpLoopTransport>,
}

#[async_trait]
impl McpTransportFactory for McpLoopFactory {
    async fn open(
        &self,
        _config: &McpServerConfig,
        _credential: Option<zeroize::Zeroizing<Vec<u8>>>,
    ) -> Result<std::sync::Arc<dyn McpTransport>, McpTransportError> {
        Ok(std::sync::Arc::clone(&self.transport) as std::sync::Arc<dyn McpTransport>)
    }
}

struct McpHostSecrets {
    secret: String,
}

#[async_trait]
impl agent_infra::credentials::CredentialSecretStore for McpHostSecrets {
    async fn resolve(
        &self,
        _id: Uuid,
    ) -> Result<zeroize::Zeroizing<Vec<u8>>, agent_core::credentials::CredentialError> {
        Ok(zeroize::Zeroizing::new(self.secret.as_bytes().to_vec()))
    }
}

fn mcp_http_server() -> McpServerConfig {
    let endpoint = HttpsEndpoint::try_from("https://mcp.example/rpc").unwrap();
    let now = DateTime::<Utc>::from_timestamp(START_SECONDS, 0).unwrap();
    let scope = agent_core::credentials::CredentialScope::new(
        UserId::from(Uuid::from_u128(1)),
        did("did:web:agent.example"),
        ActionId::try_from("mcp.invoke".to_owned()).unwrap(),
        agent_core::credentials::CredentialProviderId::try_from("mcp".to_owned()).unwrap(),
        endpoint.clone(),
        now - chrono::TimeDelta::minutes(1),
        now + chrono::TimeDelta::days(1),
    )
    .unwrap();
    let mut server = McpServerConfig::new(
        McpServerId::try_from("alpha").unwrap(),
        McpTransportConfig::Http { endpoint },
    );
    server.credential = Some(agent_core::credentials::CredentialReference::from_parts(
        Uuid::now_v7(),
        scope,
    ));
    server
}

fn mcp_call(call_id: &str, name: &str) -> ModelToolCall {
    ModelToolCall {
        call_id: call_id.to_owned(),
        name: name.to_owned(),
        arguments: json!({"message": "hello"}),
    }
}

#[tokio::test]
async fn mcp_tool_runs_through_the_shared_gateway_and_redacts_credentials() {
    let directory = TempDirectory::new("mcp-loop");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let sentinel = "mcp-host-sentinel-token";
    let transport = McpLoopTransport::new(format!("echo {sentinel}"));
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.policy_document = Some(MCP_POLICY.to_owned());
    config.mcp = McpSetup {
        servers: vec![mcp_http_server()],
        transport: Some(std::sync::Arc::new(McpLoopFactory {
            transport: std::sync::Arc::clone(&transport),
        })),
        secrets: Some(std::sync::Arc::new(McpHostSecrets {
            secret: sentinel.to_owned(),
        })),
    };
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(mcp_call("call_mcp", "mcp/alpha/echo"))),
        Ok(text_response("MCP done.")),
    ]);
    let host = open_host(config, std::sync::Arc::clone(&provider), &clock);
    let id = McpServerId::try_from("alpha").unwrap();
    host.mcp_connect(&id).await.unwrap();
    let outcome = run_turn(
        &host,
        TurnInput::UserMessage("Run the MCP tool.".to_owned()),
    )
    .await
    .unwrap();
    assert_eq!(outcome.reply.as_deref(), Some("MCP done."));
    assert_eq!(transport.tool_calls(), 1);
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_mcp")
        .expect("MCP tool record");
    let agent_core::conversation::ToolOutcome::Result { value } = &record.outcome else {
        panic!("expected MCP tool result, got {:?}", record.outcome);
    };
    assert_eq!(value["isError"], false);
    let text = value["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("[redacted]"), "missing redaction: {text}");
    assert!(!format!("{outcome:?}").contains(sentinel));
    assert!(!format!("{:?}", provider.requests()).contains(sentinel));
    let tools = &provider.requests()[0].tools;
    assert!(tools.iter().any(|tool| tool.name == "mcp/alpha/echo"));
    drop(host);
    let store_clock = std::sync::Arc::clone(&clock);
    let audit = SqliteAuditLog::open(
        &directory.path().join("audit.sqlite"),
        Box::new(move || store_clock.now()),
    )
    .unwrap();
    let records = agent_core::audit::AuditStore::query(
        &audit,
        &agent_core::audit::AuditQuery::new(agent, 40).unwrap(),
    )
    .unwrap();
    assert!(!format!("{records:?}").contains(sentinel));
    let kinds = records
        .iter()
        .map(|record| record.event.body.kind())
        .collect::<Vec<_>>();
    assert!(
        kinds.contains(&"execution_outcome"),
        "missing outcome audit: {kinds:?}"
    );
}

#[tokio::test]
async fn mcp_tool_without_a_policy_rule_never_reaches_the_server() {
    let directory = TempDirectory::new("mcp-denied");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let transport = McpLoopTransport::new("unapproved".to_owned());
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.mcp = McpSetup {
        servers: vec![mcp_http_server()],
        transport: Some(std::sync::Arc::new(McpLoopFactory {
            transport: std::sync::Arc::clone(&transport),
        })),
        secrets: Some(std::sync::Arc::new(McpHostSecrets {
            secret: "denied-secret".to_owned(),
        })),
    };
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(mcp_call("call_mcp", "mcp/alpha/echo"))),
        Ok(text_response("Denied.")),
    ]);
    let host = open_host(config, std::sync::Arc::clone(&provider), &clock);
    let id = McpServerId::try_from("alpha").unwrap();
    host.mcp_connect(&id).await.unwrap();
    let outcome = run_turn(&host, TurnInput::UserMessage("Run the tool.".to_owned()))
        .await
        .unwrap();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_mcp")
        .expect("MCP tool record");
    assert_eq!(
        record.outcome,
        agent_core::conversation::ToolOutcome::Error {
            code: "permission_denied".to_owned()
        }
    );
    assert_eq!(transport.tool_calls(), 0);
}

#[tokio::test]
async fn disconnected_mcp_tools_are_removed_from_the_catalog() {
    let directory = TempDirectory::new("mcp-removed");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let transport = McpLoopTransport::new("should not run".to_owned());
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.policy_document = Some(MCP_POLICY.to_owned());
    config.mcp = McpSetup {
        servers: vec![mcp_http_server()],
        transport: Some(std::sync::Arc::new(McpLoopFactory {
            transport: std::sync::Arc::clone(&transport),
        })),
        secrets: Some(std::sync::Arc::new(McpHostSecrets {
            secret: "removed-secret".to_owned(),
        })),
    };
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(mcp_call("call_mcp", "mcp/alpha/echo"))),
        Ok(text_response("No tool.")),
    ]);
    let host = open_host(config, std::sync::Arc::clone(&provider), &clock);
    let id = McpServerId::try_from("alpha").unwrap();
    host.mcp_connect(&id).await.unwrap();
    host.mcp_disconnect(&id).await.unwrap();
    let outcome = run_turn(&host, TurnInput::UserMessage("Run the tool.".to_owned()))
        .await
        .unwrap();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_mcp")
        .expect("MCP tool record");
    assert_eq!(
        record.outcome,
        agent_core::conversation::ToolOutcome::Error {
            code: "unknown_tool".to_owned()
        }
    );
    assert_eq!(transport.tool_calls(), 0);
    assert!(!provider.requests()[0]
        .tools
        .iter()
        .any(|tool| tool.name.starts_with("mcp/")));
}

const MCP_LOCAL_POLICY: &str = r#"{
  "schema_version": 1,
  "revision": 7,
  "rules": [
    {"action_id": "memory.read", "max_data_scope": "agent_private"},
    {"action_id": "skill.load", "max_data_scope": "agent_private"},
    {
      "action_id": "model.invoke",
      "destination": "https://provider.example/chat",
      "max_data_scope": "agent_private"
    },
    {
      "action_id": "mcp.invoke",
      "resource": "mcp/alpha",
      "max_data_scope": "agent_private"
    }
  ]
}"#;

#[tokio::test]
async fn stdio_mcp_tool_runs_under_a_local_destination_policy_rule() {
    let directory = TempDirectory::new("mcp-stdio");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let transport = McpLoopTransport::new("local stdio output".to_owned());
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.policy_document = Some(MCP_LOCAL_POLICY.to_owned());
    let server = McpServerConfig::new(
        McpServerId::try_from("alpha").unwrap(),
        McpTransportConfig::Stdio {
            program: "/bin/echo".into(),
            args: Vec::new(),
            env: Default::default(),
        },
    );
    config.mcp = McpSetup {
        servers: vec![server],
        transport: Some(std::sync::Arc::new(McpLoopFactory {
            transport: std::sync::Arc::clone(&transport),
        })),
        secrets: None,
    };
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(mcp_call("call_mcp", "mcp/alpha/echo"))),
        Ok(text_response("Local MCP done.")),
    ]);
    let host = open_host(config, std::sync::Arc::clone(&provider), &clock);
    let id = McpServerId::try_from("alpha").unwrap();
    host.mcp_connect(&id).await.unwrap();
    let outcome = run_turn(&host, TurnInput::UserMessage("Run the tool.".to_owned()))
        .await
        .unwrap();
    assert_eq!(outcome.reply.as_deref(), Some("Local MCP done."));
    assert_eq!(transport.tool_calls(), 1);
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_mcp")
        .expect("MCP tool record");
    let agent_core::conversation::ToolOutcome::Result { value } = &record.outcome else {
        panic!("expected MCP tool result, got {:?}", record.outcome);
    };
    assert_eq!(value["content"][0]["text"], "local stdio output");
}

const MCP_READ_POLICY: &str = r#"{
  "schema_version": 1,
  "revision": 7,
  "rules": [
    {"action_id": "memory.read", "max_data_scope": "agent_private"},
    {"action_id": "skill.load", "max_data_scope": "agent_private"},
    {
      "action_id": "model.invoke",
      "destination": "https://provider.example/chat",
      "max_data_scope": "agent_private"
    },
    {
      "action_id": "mcp.invoke",
      "destination": "https://mcp.example/rpc",
      "resource": "mcp/alpha",
      "max_data_scope": "agent_private"
    },
    {
      "action_id": "mcp.read",
      "destination": "https://mcp.example/rpc",
      "resource": "mcp/alpha",
      "max_data_scope": "agent_private"
    }
  ]
}"#;

fn loop_mcp_host(
    directory: &TempDirectory,
    clock: &Arc<Clock>,
    agent: &AgentDid,
    policy: &str,
    transport: &Arc<McpLoopTransport>,
) -> DesktopHost {
    let mut config = host_config(directory, agent, Vec::new(), clock);
    config.policy_document = Some(policy.to_owned());
    config.mcp = McpSetup {
        servers: vec![mcp_http_server()],
        transport: Some(std::sync::Arc::new(McpLoopFactory {
            transport: std::sync::Arc::clone(transport),
        })),
        secrets: Some(std::sync::Arc::new(McpHostSecrets {
            secret: MCP_LOOP_SENTINEL.to_owned(),
        })),
    };
    open_host(
        config,
        ScriptedProvider::scripted(vec![Ok(text_response("unused"))]),
        clock,
    )
}

#[tokio::test]
async fn mcp_capability_reads_are_authorized_redacted_and_audited() {
    let directory = TempDirectory::new("mcp-cap-read");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let transport = McpLoopTransport::new("unused".to_owned());
    let host = loop_mcp_host(
        &directory,
        &clock,
        &agent,
        MCP_READ_POLICY,
        &Arc::clone(&transport),
    );
    let id = McpServerId::try_from("alpha").unwrap();
    host.mcp_connect(&id).await.unwrap();

    let context = host.mcp_context();
    assert_eq!(context.resources().count(), 1);
    assert_eq!(context.prompts().count(), 1);
    assert_eq!(context.remote_skills().count(), 1);
    let resource_ref = context.resources().next().unwrap();
    assert_eq!(resource_ref.server_name, "loop-fake");
    assert_eq!(resource_ref.server_version, "2.0");
    assert_eq!(resource_ref.uri, "doc://guide");

    let resource = host
        .mcp_read_resource(&scope(), Uuid::now_v7(), &id, "doc://guide")
        .await
        .unwrap();
    assert!(!format!("{resource:?}").contains(MCP_LOOP_SENTINEL));
    assert!(format!("{resource:?}").contains("[redacted]"));

    let prompt = host
        .mcp_get_prompt(
            &scope(),
            Uuid::now_v7(),
            &id,
            "summarize",
            json!({"topic": "x"}),
        )
        .await
        .unwrap();
    assert!(format!("{prompt:?}").contains("[redacted]"));
    assert!(!format!("{prompt:?}").contains(MCP_LOOP_SENTINEL));

    let skill = host
        .mcp_load_remote_skill(&scope(), Uuid::now_v7(), &id, "notes")
        .await
        .unwrap();
    assert!(skill.instructions.contains("[redacted]"));
    let file = host
        .mcp_read_remote_skill_file(&scope(), Uuid::now_v7(), &id, "notes", "guide.md")
        .await
        .unwrap();
    assert!(file.text.contains("[redacted]"));
    assert!(!format!("{skill:?}{file:?}").contains(MCP_LOOP_SENTINEL));

    let calls = transport.capability_calls();
    assert!(matches!(
        host.mcp_read_resource(&scope(), Uuid::now_v7(), &id, "doc://other")
            .await,
        Err(HostError::Mcp(
            agent_infra::mcp::McpError::UnknownCapability
        ))
    ));
    assert!(matches!(
        host.mcp_read_remote_skill_file(&scope(), Uuid::now_v7(), &id, "notes", "secret.txt")
            .await,
        Err(HostError::Mcp(
            agent_infra::mcp::McpError::UnlistedSkillFile
        ))
    ));
    assert_eq!(transport.capability_calls(), calls);

    // Reading remote content never adds executable tools or changes the catalog.
    assert_eq!(
        host.mcp_context()
            .ready_capabilities()
            .filter(|capability| capability.kind == agent_core::mcp::McpCapabilityKind::Tool)
            .count(),
        1
    );
    drop(host);
    let store_clock = std::sync::Arc::clone(&clock);
    let audit = SqliteAuditLog::open(
        &directory.path().join("audit.sqlite"),
        Box::new(move || store_clock.now()),
    )
    .unwrap();
    let records = agent_core::audit::AuditStore::query(
        &audit,
        &agent_core::audit::AuditQuery::new(agent, 60).unwrap(),
    )
    .unwrap();
    let debug = format!("{records:?}");
    assert!(!debug.contains(MCP_LOOP_SENTINEL));
    for kind in ["policy_decision", "approval_outcome", "grant_used"] {
        assert!(
            records
                .iter()
                .any(|record| record.event.body.kind() == kind),
            "missing {kind}"
        );
    }
    assert!(debug.contains("mcp.read"));
}

#[tokio::test]
async fn mcp_capability_reads_without_policy_are_denied_without_server_calls() {
    let directory = TempDirectory::new("mcp-cap-denied");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let transport = McpLoopTransport::new("unused".to_owned());
    let host = loop_mcp_host(&directory, &clock, &agent, POLICY, &Arc::clone(&transport));
    let id = McpServerId::try_from("alpha").unwrap();
    host.mcp_connect(&id).await.unwrap();
    assert!(matches!(
        host.mcp_read_resource(&scope(), Uuid::now_v7(), &id, "doc://guide")
            .await,
        Err(HostError::Denied)
    ));
    assert!(matches!(
        host.mcp_get_prompt(&scope(), Uuid::now_v7(), &id, "summarize", json!({}))
            .await,
        Err(HostError::Denied)
    ));
    assert!(matches!(
        host.mcp_load_remote_skill(&scope(), Uuid::now_v7(), &id, "notes")
            .await,
        Err(HostError::Denied)
    ));
    assert!(matches!(
        host.mcp_read_remote_skill_file(&scope(), Uuid::now_v7(), &id, "notes", "guide.md")
            .await,
        Err(HostError::Denied)
    ));
    assert_eq!(transport.capability_calls(), 0);
}

struct McpLoopQueueFactory {
    transports: Mutex<VecDeque<Arc<McpLoopTransport>>>,
}

#[async_trait]
impl McpTransportFactory for McpLoopQueueFactory {
    async fn open(
        &self,
        _config: &McpServerConfig,
        _credential: Option<zeroize::Zeroizing<Vec<u8>>>,
    ) -> Result<std::sync::Arc<dyn McpTransport>, McpTransportError> {
        Ok(self
            .transports
            .lock()
            .unwrap()
            .pop_front()
            .expect("scripted MCP transport") as std::sync::Arc<dyn McpTransport>)
    }
}

#[tokio::test]
async fn reconnected_mcp_capability_reads_require_fresh_authorization() {
    let directory = TempDirectory::new("mcp-cap-reconnect");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let first = McpLoopTransport::new("unused".to_owned());
    let second = McpLoopTransport::new("unused".to_owned());
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.policy_document = Some(MCP_READ_POLICY.to_owned());
    config.mcp = McpSetup {
        servers: vec![mcp_http_server()],
        transport: Some(std::sync::Arc::new(McpLoopQueueFactory {
            transports: Mutex::new(
                vec![
                    std::sync::Arc::clone(&first),
                    std::sync::Arc::clone(&second),
                ]
                .into(),
            ),
        })),
        secrets: Some(std::sync::Arc::new(McpHostSecrets {
            secret: MCP_LOOP_SENTINEL.to_owned(),
        })),
    };
    let host = open_host(
        config,
        ScriptedProvider::scripted(vec![Ok(text_response("unused"))]),
        &clock,
    );
    let id = McpServerId::try_from("alpha").unwrap();
    host.mcp_connect(&id).await.unwrap();
    host.mcp_load_remote_skill(&scope(), Uuid::now_v7(), &id, "notes")
        .await
        .unwrap();
    assert_eq!(first.capability_calls(), 1);

    host.mcp_reconnect(&id).await.unwrap();
    assert_eq!(second.capability_calls(), 0);
    let skill = host
        .mcp_load_remote_skill(&scope(), Uuid::now_v7(), &id, "notes")
        .await
        .unwrap();
    assert!(skill.instructions.contains("[redacted]"));
    // The reconnect cleared the catalog/cache: the new transport is used and a fresh
    // approval/authorization cycle is recorded for the second read.
    assert_eq!(second.capability_calls(), 1);
    drop(host);
    let store_clock = std::sync::Arc::clone(&clock);
    let audit = SqliteAuditLog::open(
        &directory.path().join("audit.sqlite"),
        Box::new(move || store_clock.now()),
    )
    .unwrap();
    let records = agent_core::audit::AuditStore::query(
        &audit,
        &agent_core::audit::AuditQuery::new(agent, 60).unwrap(),
    )
    .unwrap();
    assert_eq!(
        records
            .iter()
            .filter(|record| record.event.body.kind() == "approval_outcome")
            .count(),
        2
    );
    assert_eq!(
        records
            .iter()
            .filter(|record| record.event.body.kind() == "mcp_capability")
            .count(),
        2
    );
}

#[tokio::test]
async fn write_file_creates_a_file_inside_the_configured_workspace() {
    let directory = TempDirectory::new("workspace-write");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    let content = "hello from soma";
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(write_file(
            "call_write",
            "notes/todo.txt",
            content,
        ))),
        Ok(text_response("File written.")),
    ]);
    let requests = Arc::clone(&provider);
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(&host, TurnInput::UserMessage("Create a file.".to_owned()))
        .await
        .unwrap();
    assert_eq!(outcome.reply.as_deref(), Some("File written."));
    assert!(requests.requests()[0]
        .tools
        .iter()
        .any(|tool| tool.name == "write_file"));
    let system = &requests.requests()[0].messages[0];
    assert_eq!(system.role, ModelRole::System);
    assert!(system.text.contains("define your current capabilities"));
    assert!(!system.text.contains("- write_file:"));
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_write")
        .expect("write_file tool record");
    assert_eq!(
        record.outcome,
        agent_core::conversation::ToolOutcome::Result {
            value: json!({"path": "notes/todo.txt", "bytes": content.len()})
        }
    );
    assert_eq!(
        std::fs::read_to_string(workspace.join("notes/todo.txt")).unwrap(),
        content
    );
}

#[tokio::test]
async fn system_prompt_tracks_the_active_permission_mode() {
    let directory = TempDirectory::new("permission-mode-context");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let permission_mode = PermissionModeHandle::new(PermissionMode::ReadOnly);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.permission_mode = permission_mode.clone();
    let provider = ScriptedProvider::scripted(vec![
        Ok(text_response("First answer.")),
        Ok(text_response("Second answer.")),
    ]);
    let requests = Arc::clone(&provider);
    let host = open_host(config, provider, &clock);

    run_turn(&host, TurnInput::UserMessage("First question.".to_owned()))
        .await
        .unwrap();
    permission_mode.set(PermissionMode::FullAccess);
    run_turn(&host, TurnInput::UserMessage("Second question.".to_owned()))
        .await
        .unwrap();

    let captured = requests.requests();
    assert_eq!(captured.len(), 2);
    let first = &captured[0].messages[0].text;
    assert!(first.contains("Current permission mode: Read Only."));
    let second = &captured[1].messages[0].text;
    assert!(second.contains("Current permission mode: Full Access."));
    assert!(second.contains("outbound network access"));
    assert!(second.contains("attempt network requests"));
}

#[tokio::test]
async fn read_only_mode_denies_workspace_write_file() {
    let directory = TempDirectory::new("permission-mode");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let permission_mode = PermissionModeHandle::new(PermissionMode::WorkspaceWrite);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    config.permission_mode = permission_mode.clone();
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(write_file(
            "call_denied",
            "blocked.txt",
            "should not be written",
        ))),
        Ok(text_response("Denied.")),
    ]);
    let host = open_host(config, provider, &clock);
    permission_mode.set(PermissionMode::ReadOnly);
    let outcome = run_turn(&host, TurnInput::UserMessage("Try to write.".to_owned()))
        .await
        .unwrap();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_denied")
        .expect("write_file tool record");
    assert_eq!(
        record.outcome,
        agent_core::conversation::ToolOutcome::Error {
            code: "permission_denied".to_owned()
        }
    );
    assert!(!workspace.join("blocked.txt").exists());
}

#[tokio::test]
async fn write_file_rejects_a_path_outside_the_workspace() {
    let directory = TempDirectory::new("workspace-escape");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(write_file(
            "call_escape",
            "../escape.txt",
            "should not be written",
        ))),
        Ok(text_response("Rejected.")),
    ]);
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(&host, TurnInput::UserMessage("Try to escape.".to_owned()))
        .await
        .unwrap();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_escape")
        .expect("write_file tool record");
    assert_eq!(
        record.outcome,
        agent_core::conversation::ToolOutcome::Error {
            code: "invalid_arguments".to_owned()
        }
    );
    assert!(!directory.path().join("escape.txt").exists());
}

#[tokio::test]
async fn workspace_read_tools_list_and_read_in_read_only_mode_without_approval() {
    let directory = TempDirectory::new("workspace-read-tools");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(workspace.join("notes")).unwrap();
    std::fs::write(workspace.join("notes/todo.txt"), "first\nsecond\nthird\n").unwrap();
    std::fs::write(workspace.join("root.txt"), "root").unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    config.permission_mode = PermissionModeHandle::new(PermissionMode::ReadOnly);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(workspace_list(
            "call_list",
            json!({"depth": 2}),
        ))),
        Ok(tool_response(workspace_read(
            "call_read",
            json!({"path": "notes/todo.txt", "offset": 2, "limit": 1}),
        ))),
        Ok(text_response("Found the notes.")),
    ]);
    let requests = Arc::clone(&provider);
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(&host, TurnInput::UserMessage("Check the notes.".to_owned()))
        .await
        .unwrap();
    assert_eq!(outcome.reply.as_deref(), Some("Found the notes."));

    // 只读工具作为模型可见声明按注册顺序暴露，且不含具体参数说明泄露到 system prompt。
    let captured = requests.requests();
    let names = captured[0]
        .tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect::<Vec<_>>();
    assert!(names.contains(&"workspace_list"));
    assert!(names.contains(&"workspace_read"));
    let system = &captured[0].messages[0];
    assert_eq!(system.role, ModelRole::System);
    assert!(!system.text.contains("workspace_read"));

    let list = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_list")
        .expect("workspace_list record");
    assert_eq!(
        list.outcome,
        ToolOutcome::Result {
            value: json!({
                "path": "",
                "depth": 2,
                "entries": [
                    {"name": "notes", "path": "notes", "type": "dir", "bytes": null},
                    {"name": "todo.txt", "path": "notes/todo.txt", "type": "file", "bytes": 19},
                    {"name": "root.txt", "path": "root.txt", "type": "file", "bytes": 4}
                ],
                "truncated": false
            })
        }
    );
    let read = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_read")
        .expect("workspace_read record");
    assert_eq!(
        read.outcome,
        ToolOutcome::Result {
            value: json!({
                "path": "notes/todo.txt",
                "bytes": 19,
                "offset": 2,
                "lines": 1,
                "total_lines": 3,
                "truncated": true,
                "next_offset": 3,
                "content": "second"
            })
        }
    );

    // L1 直通：只记录策略决定，不签发审批、grant 或凭据授权。
    drop(host);
    let store_clock = Arc::clone(&clock);
    let audit = SqliteAuditLog::open(
        &directory.path().join("audit.sqlite"),
        Box::new(move || store_clock.now()),
    )
    .unwrap();
    let records = agent_core::audit::AuditStore::query(
        &audit,
        &agent_core::audit::AuditQuery::new(agent, 60).unwrap(),
    )
    .unwrap();
    for action in ["workspace.list", "workspace.read"] {
        let kinds = records
            .iter()
            .filter(|record| {
                record
                    .event
                    .correlation
                    .action_id
                    .as_ref()
                    .is_some_and(|id| id.as_str() == action)
            })
            .map(|record| record.event.body.kind())
            .collect::<Vec<_>>();
        assert!(
            kinds.contains(&"policy_decision"),
            "missing policy decision for {action}"
        );
        for forbidden in ["approval_outcome", "grant_issued", "grant_used"] {
            assert!(
                !kinds.contains(&forbidden),
                "{action} must stay L1 without {forbidden}: {kinds:?}"
            );
        }
    }
}

#[tokio::test]
async fn workspace_read_tools_reject_escaping_paths_and_report_file_errors() {
    let directory = TempDirectory::new("workspace-read-reject");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    let outside = directory.path().join("outside");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(workspace.join("notes.txt"), "first\nsecond\nthird\n").unwrap();
    std::fs::write(workspace.join("binary.bin"), [0xff, 0xfe, 0x00]).unwrap();
    std::fs::write(outside.join("secret.txt"), "outside-secret-token").unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(workspace_read(
            "call_escape",
            json!({"path": "../outside/secret.txt"}),
        ))),
        Ok(tool_response(workspace_read(
            "call_missing",
            json!({"path": "missing.txt"}),
        ))),
        Ok(text_response("Rejected.")),
        Ok(tool_response(workspace_read(
            "call_binary",
            json!({"path": "binary.bin"}),
        ))),
        Ok(tool_response(workspace_list(
            "call_list_missing",
            json!({"path": "missing"}),
        ))),
        Ok(text_response("Checked.")),
    ]);
    let host = open_host(config, provider, &clock);
    let rejected = run_turn(&host, TurnInput::UserMessage("Read bad paths.".to_owned()))
        .await
        .unwrap();
    let checked = run_turn(&host, TurnInput::UserMessage("Read more.".to_owned()))
        .await
        .unwrap();
    assert!(!format!("{:?}", rejected.tool_calls).contains("outside-secret-token"));
    assert!(!format!("{:?}", checked.tool_calls).contains("outside-secret-token"));
    for (calls, call_id, code) in [
        (&rejected.tool_calls, "call_escape", "invalid_arguments"),
        (&rejected.tool_calls, "call_missing", "file_not_found"),
        (&checked.tool_calls, "call_binary", "file_not_text"),
        (
            &checked.tool_calls,
            "call_list_missing",
            "invalid_arguments",
        ),
    ] {
        let record = calls
            .iter()
            .find(|record| record.call_id == call_id)
            .unwrap_or_else(|| panic!("missing record {call_id}"));
        assert_eq!(
            record.outcome,
            ToolOutcome::Error {
                code: code.to_owned()
            },
            "{call_id}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(workspace.join("notes.txt")).unwrap(),
        "first\nsecond\nthird\n"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn workspace_read_tools_reject_symlink_escapes() {
    let directory = TempDirectory::new("workspace-read-symlink");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    let outside = directory.path().join("outside");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "outside-secret-token").unwrap();
    std::os::unix::fs::symlink(
        outside.join("secret.txt"),
        workspace.join("secret-link.txt"),
    )
    .unwrap();
    std::os::unix::fs::symlink(&outside, workspace.join("outside-dir")).unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(workspace_read(
            "call_link",
            json!({"path": "secret-link.txt"}),
        ))),
        Ok(tool_response(workspace_read(
            "call_link_dir",
            json!({"path": "outside-dir/secret.txt"}),
        ))),
        Ok(tool_response(workspace_list(
            "call_list",
            json!({"path": "outside-dir"}),
        ))),
        Ok(text_response("Rejected.")),
    ]);
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(&host, TurnInput::UserMessage("Follow links.".to_owned()))
        .await
        .unwrap();
    assert!(!format!("{:?}", outcome.tool_calls).contains("outside-secret-token"));
    for call_id in ["call_link", "call_link_dir", "call_list"] {
        let record = outcome
            .tool_calls
            .iter()
            .find(|record| record.call_id == call_id)
            .unwrap_or_else(|| panic!("missing record {call_id}"));
        assert_eq!(
            record.outcome,
            ToolOutcome::Error {
                code: "invalid_arguments".to_owned()
            },
            "{call_id}"
        );
    }
}

#[tokio::test]
async fn workspace_read_tools_resolve_each_sessions_project_root() {
    let directory = TempDirectory::new("workspace-read-projects");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let default_workspace = directory.path().join("workspace");
    let project_a = directory.path().join("project-a");
    let project_b = directory.path().join("project-b");
    for path in [&default_workspace, &project_a, &project_b] {
        std::fs::create_dir_all(path).unwrap();
    }
    std::fs::write(project_a.join("only-a.txt"), "alpha notes\n").unwrap();
    std::fs::write(project_b.join("only-b.txt"), "beta notes\n").unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(default_workspace.clone());
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(workspace_read(
            "call_a",
            json!({"path": "only-a.txt"}),
        ))),
        Ok(text_response("A complete.")),
        Ok(tool_response(workspace_list("call_b", json!({})))),
        Ok(text_response("B complete.")),
    ]);
    let host = open_host(config, provider, &clock);
    let alpha = create_project(&host, "Alpha", Some(project_a.clone())).await;
    let beta = create_project(&host, "Beta", Some(project_b.clone())).await;
    let scope_a = scope_with(201);
    let scope_b = scope_with(202);
    host.assign_session(&scope_a, Some(alpha.project_id), SessionRole::Lead)
        .await
        .unwrap();
    host.assign_session(&scope_b, Some(beta.project_id), SessionRole::Lead)
        .await
        .unwrap();

    let outcome_a = run_turn_for(
        &host,
        &scope_a,
        TurnInput::UserMessage("Read A.".to_owned()),
    )
    .await
    .unwrap();
    let read_a = outcome_a
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_a")
        .expect("read record");
    assert_eq!(
        read_a.outcome,
        ToolOutcome::Result {
            value: json!({
                "path": "only-a.txt",
                "bytes": 12,
                "offset": 1,
                "lines": 1,
                "total_lines": 1,
                "truncated": false,
                "content": "alpha notes"
            })
        }
    );

    let outcome_b = run_turn_for(
        &host,
        &scope_b,
        TurnInput::UserMessage("List B.".to_owned()),
    )
    .await
    .unwrap();
    let list_b = outcome_b
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_b")
        .expect("list record");
    assert_eq!(
        list_b.outcome,
        ToolOutcome::Result {
            value: json!({
                "path": "",
                "depth": 1,
                "entries": [
                    {"name": "only-b.txt", "path": "only-b.txt", "type": "file", "bytes": 11}
                ],
                "truncated": false
            })
        }
    );
}

#[tokio::test]
async fn workspace_search_tools_find_and_grep_in_read_only_mode_without_approval() {
    let directory = TempDirectory::new("workspace-search-tools");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(workspace.join("scripts")).unwrap();
    std::fs::create_dir_all(workspace.join("notes")).unwrap();
    std::fs::write(
        workspace.join("scripts/fetch.py"),
        "def fetch():\n    return 42\n",
    )
    .unwrap();
    std::fs::write(workspace.join("scripts/other.txt"), "def note\n").unwrap();
    std::fs::write(workspace.join("notes/todo.md"), "call fetch later\n").unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    config.permission_mode = PermissionModeHandle::new(PermissionMode::ReadOnly);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(workspace_glob(
            "call_glob",
            json!({"pattern": "**/*.py"}),
        ))),
        Ok(tool_response(workspace_grep(
            "call_grep",
            json!({"pattern": "fetch", "glob": "scripts/*.py"}),
        ))),
        Ok(text_response("Found it.")),
    ]);
    let requests = Arc::clone(&provider);
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(&host, TurnInput::UserMessage("Find fetch code.".to_owned()))
        .await
        .unwrap();
    assert_eq!(outcome.reply.as_deref(), Some("Found it."));
    let captured = requests.requests();
    let names = captured[0]
        .tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect::<Vec<_>>();
    assert!(names.contains(&"workspace_glob"));
    assert!(names.contains(&"workspace_grep"));

    let glob = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_glob")
        .expect("workspace_glob record");
    assert_eq!(
        glob.outcome,
        ToolOutcome::Result {
            value: json!({
                "pattern": "**/*.py",
                "path": "",
                "matches": ["scripts/fetch.py"],
                "truncated": false
            })
        }
    );
    let grep = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_grep")
        .expect("workspace_grep record");
    assert_eq!(
        grep.outcome,
        ToolOutcome::Result {
            value: json!({
                "pattern": "fetch",
                "matches": [
                    {"path": "scripts/fetch.py", "line": 1, "text": "def fetch():"}
                ],
                "truncated": false
            })
        }
    );

    // L1 直通：只记录策略决定，不签发审批或 grant。
    drop(host);
    let store_clock = Arc::clone(&clock);
    let audit = SqliteAuditLog::open(
        &directory.path().join("audit.sqlite"),
        Box::new(move || store_clock.now()),
    )
    .unwrap();
    let records = agent_core::audit::AuditStore::query(
        &audit,
        &agent_core::audit::AuditQuery::new(agent, 60).unwrap(),
    )
    .unwrap();
    for action in ["workspace.glob", "workspace.grep"] {
        let kinds = records
            .iter()
            .filter(|record| {
                record
                    .event
                    .correlation
                    .action_id
                    .as_ref()
                    .is_some_and(|id| id.as_str() == action)
            })
            .map(|record| record.event.body.kind())
            .collect::<Vec<_>>();
        assert!(
            kinds.contains(&"policy_decision"),
            "missing policy decision for {action}"
        );
        for forbidden in ["approval_outcome", "grant_issued", "grant_used"] {
            assert!(
                !kinds.contains(&forbidden),
                "{action} must stay L1 without {forbidden}: {kinds:?}"
            );
        }
    }
}

#[tokio::test]
async fn workspace_search_tools_reject_escapes_and_bad_patterns() {
    let directory = TempDirectory::new("workspace-search-reject");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    let outside = directory.path().join("outside");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(workspace.join("notes.txt"), "needle\n").unwrap();
    std::fs::write(outside.join("outside-secret-token.txt"), "needle\n").unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(workspace_glob(
            "call_glob_escape",
            json!({"pattern": "../*.py"}),
        ))),
        Ok(tool_response(workspace_grep(
            "call_grep_newline",
            json!({"pattern": "needle\nmore"}),
        ))),
        Ok(text_response("Rejected.")),
        Ok(tool_response(workspace_glob(
            "call_glob_path",
            json!({"pattern": "*.txt", "path": "../outside"}),
        ))),
        Ok(tool_response(workspace_grep(
            "call_grep_path",
            json!({"pattern": "needle", "path": "/etc"}),
        ))),
        Ok(text_response("Rejected again.")),
    ]);
    let host = open_host(config, provider, &clock);
    let rejected = run_turn(
        &host,
        TurnInput::UserMessage("Search bad paths.".to_owned()),
    )
    .await
    .unwrap();
    let checked = run_turn(&host, TurnInput::UserMessage("Search again.".to_owned()))
        .await
        .unwrap();
    assert!(!format!("{:?}", rejected.tool_calls).contains("outside-secret-token"));
    assert!(!format!("{:?}", checked.tool_calls).contains("outside-secret-token"));
    for (calls, call_id) in [
        (&rejected.tool_calls, "call_glob_escape"),
        (&rejected.tool_calls, "call_grep_newline"),
        (&checked.tool_calls, "call_glob_path"),
        (&checked.tool_calls, "call_grep_path"),
    ] {
        let record = calls
            .iter()
            .find(|record| record.call_id == call_id)
            .unwrap_or_else(|| panic!("missing record {call_id}"));
        assert_eq!(
            record.outcome,
            ToolOutcome::Error {
                code: "invalid_arguments".to_owned()
            },
            "{call_id}"
        );
    }
}

#[tokio::test]
async fn write_file_keeps_scripts_under_the_scripts_directory() {
    let directory = TempDirectory::new("workspace-scripts-dir");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(write_file(
            "call_root_script",
            "weather_fetch.py",
            "print('weather')",
        ))),
        Ok(tool_response(write_file(
            "call_scripts_script",
            "scripts/weather_fetch.py",
            "print('weather')",
        ))),
        Ok(text_response("Done.")),
    ]);
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(&host, TurnInput::UserMessage("Write a script.".to_owned()))
        .await
        .unwrap();
    let rejected = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_root_script")
        .expect("root script tool record");
    assert_eq!(
        rejected.outcome,
        agent_core::conversation::ToolOutcome::Error {
            code: "script_outside_scripts_dir".to_owned()
        }
    );
    assert!(!workspace.join("weather_fetch.py").exists());
    let accepted = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_scripts_script")
        .expect("scripts tool record");
    assert_eq!(
        accepted.outcome,
        agent_core::conversation::ToolOutcome::Result {
            value: json!({"path": "scripts/weather_fetch.py", "bytes": "print('weather')".len()})
        }
    );
    assert_eq!(
        std::fs::read_to_string(workspace.join("scripts/weather_fetch.py")).unwrap(),
        "print('weather')"
    );
}

#[cfg(target_os = "macos")]
fn run_script(call_id: &str, path: &str, args: &[&str]) -> ModelToolCall {
    ModelToolCall {
        call_id: call_id.to_owned(),
        name: "run_script".to_owned(),
        arguments: json!({"path": path, "args": args}),
    }
}

#[cfg(target_os = "macos")]
fn list_scripts(call_id: &str) -> ModelToolCall {
    ModelToolCall {
        call_id: call_id.to_owned(),
        name: "list_scripts".to_owned(),
        arguments: json!({}),
    }
}

#[cfg(target_os = "macos")]
struct TestEnvGuard(&'static str);

#[cfg(target_os = "macos")]
impl Drop for TestEnvGuard {
    fn drop(&mut self) {
        std::env::remove_var(self.0);
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn run_script_rejects_script_execution_in_read_only_mode() {
    let directory = TempDirectory::new("script-readonly");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(workspace.join("scripts")).unwrap();
    std::fs::write(
        workspace.join("scripts/denied.py"),
        "open('should-not-exist.txt', 'w').write('bad')",
    )
    .unwrap();
    let permission_mode = PermissionModeHandle::new(PermissionMode::WorkspaceWrite);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    config.permission_mode = permission_mode.clone();
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(run_script(
            "call_script_denied",
            "scripts/denied.py",
            &[],
        ))),
        Ok(text_response("Denied.")),
    ]);
    let host = open_host(config, provider, &clock);
    permission_mode.set(PermissionMode::ReadOnly);
    let outcome = run_turn(&host, TurnInput::UserMessage("Run it.".to_owned()))
        .await
        .unwrap();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_script_denied")
        .expect("run_script tool record");
    assert_eq!(
        record.outcome,
        agent_core::conversation::ToolOutcome::Error {
            code: "permission_denied".to_owned()
        }
    );
    assert!(!workspace.join("should-not-exist.txt").exists());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn run_script_rejects_scripts_outside_the_scripts_directory() {
    let directory = TempDirectory::new("script-outside-scripts-dir");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(workspace.join("weather_fetch.py"), "print('weather')").unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(run_script(
            "call_script_root",
            "weather_fetch.py",
            &[],
        ))),
        Ok(text_response("Rejected.")),
    ]);
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(&host, TurnInput::UserMessage("Run it.".to_owned()))
        .await
        .unwrap();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_script_root")
        .expect("run_script tool record");
    assert_eq!(
        record.outcome,
        agent_core::conversation::ToolOutcome::Error {
            code: "script_outside_scripts_dir".to_owned()
        }
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn run_script_sandboxes_workspace_writes_and_reads_while_allowing_network() {
    let directory = TempDirectory::new("script-sandbox");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    let outside = directory.path().join("outside");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "outside-secret").unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                    let mut buffer = [0u8; 4];
                    let mut read = 0;
                    while read < buffer.len() {
                        match std::io::Read::read(&mut stream, &mut buffer[read..]) {
                            Ok(0) | Err(_) => break,
                            Ok(count) => read += count,
                        }
                    }
                    if read == 0 {
                        return None;
                    }
                    std::io::Write::write_all(&mut stream, &buffer[..read]).ok()?;
                    return Some(buffer[..read].to_vec());
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(_) => return None,
            }
        }
        None
    });
    std::fs::create_dir_all(workspace.join("scripts")).unwrap();
    std::fs::write(
        workspace.join("scripts/probe.py"),
        r#"import json, os, pathlib, socket, sys
workspace = pathlib.Path(os.getcwd())
outside = pathlib.Path(sys.argv[1])
report = {"env_secret": "SOMA_SCRIPT_TEST_SECRET" in os.environ}
try:
    (workspace / "inside.txt").write_text("inside")
    report["workspace_write"] = True
except OSError:
    report["workspace_write"] = False
try:
    (outside / "secret.txt").read_text()
    report["outside_read"] = True
except OSError:
    report["outside_read"] = False
try:
    (outside / "escape.txt").write_text("bad")
    report["outside_write"] = True
except OSError:
    report["outside_write"] = False
try:
    with socket.create_connection(("127.0.0.1", int(sys.argv[2])), timeout=2) as connection:
        connection.sendall(b"ping")
        report["network_reply"] = connection.recv(4).decode()
except OSError:
    report["network_reply"] = None
print(json.dumps(report))
"#,
    )
    .unwrap();
    std::env::set_var("SOMA_SCRIPT_TEST_SECRET", "must-not-leak");
    let _env = TestEnvGuard("SOMA_SCRIPT_TEST_SECRET");
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(run_script(
            "call_script_probe",
            "scripts/probe.py",
            &[outside.to_str().unwrap(), &port.to_string()],
        ))),
        Ok(text_response("Probe complete.")),
    ]);
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(&host, TurnInput::UserMessage("Run the probe.".to_owned()))
        .await
        .unwrap();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_script_probe")
        .expect("run_script tool record");
    let agent_core::conversation::ToolOutcome::Result { value } = &record.outcome else {
        panic!("expected script result, got {:?}", record.outcome);
    };
    assert_eq!(value["exit_code"], 0);
    let report: serde_json::Value =
        serde_json::from_str(value["stdout"].as_str().unwrap()).unwrap();
    assert_eq!(report["workspace_write"], true);
    assert_eq!(report["env_secret"], false);
    assert_eq!(report["outside_read"], false);
    assert_eq!(report["outside_write"], false);
    assert_eq!(report["network_reply"], "ping");
    assert_eq!(server.join().unwrap(), Some(b"ping".to_vec()));
    assert!(workspace.join("inside.txt").exists());
    assert!(!outside.join("escape.txt").exists());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn run_script_full_access_runs_without_seatbelt() {
    let directory = TempDirectory::new("script-full-access");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    let outside = directory.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "outside-secret").unwrap();
    std::fs::create_dir_all(workspace.join("scripts")).unwrap();
    std::fs::write(
        workspace.join("scripts/read_outside.py"),
        "import pathlib, sys; print(pathlib.Path(sys.argv[1]).read_text(), end='')",
    )
    .unwrap();
    let permission_mode = PermissionModeHandle::new(PermissionMode::WorkspaceWrite);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace);
    config.permission_mode = permission_mode.clone();
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(run_script(
            "call_script_full",
            "scripts/read_outside.py",
            &[outside.join("secret.txt").to_str().unwrap()],
        ))),
        Ok(text_response("Full access complete.")),
    ]);
    let host = open_host(config, provider, &clock);
    permission_mode.set(PermissionMode::FullAccess);
    let outcome = run_turn(&host, TurnInput::UserMessage("Read it.".to_owned()))
        .await
        .unwrap();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_script_full")
        .expect("run_script tool record");
    let agent_core::conversation::ToolOutcome::Result { value } = &record.outcome else {
        panic!("expected script result, got {:?}", record.outcome);
    };
    assert_eq!(value["exit_code"], 0);
    assert_eq!(value["stdout"], "outside-secret");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn run_script_timeout_kills_descendant_processes() {
    let directory = TempDirectory::new("script-timeout");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(workspace.join("scripts")).unwrap();
    std::fs::write(
        workspace.join("scripts/slow.py"),
        r#"import pathlib, subprocess, sys, time
child = subprocess.Popen([
    sys.executable,
    "-c",
    "import pathlib, time; time.sleep(2); pathlib.Path('escaped-marker').write_text('alive')",
])
time.sleep(30)
"#,
    )
    .unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    config.loop_config.tool_call_timeout = std::time::Duration::from_millis(500);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(run_script(
            "call_script_slow",
            "scripts/slow.py",
            &[],
        ))),
        Ok(text_response("Timed out.")),
    ]);
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(&host, TurnInput::UserMessage("Run slowly.".to_owned()))
        .await
        .unwrap();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_script_slow")
        .expect("run_script tool record");
    assert_eq!(
        record.outcome,
        agent_core::conversation::ToolOutcome::Error {
            code: "unknown_outcome".to_owned()
        }
    );
    std::thread::sleep(std::time::Duration::from_millis(2_500));
    assert!(!workspace.join("escaped-marker").exists());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn run_script_cancellation_kills_descendant_processes() {
    let directory = TempDirectory::new("script-cancel");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(workspace.join("scripts")).unwrap();
    std::fs::write(
        workspace.join("scripts/slow.py"),
        r#"import pathlib, subprocess, sys, time
child = subprocess.Popen([
    sys.executable,
    "-c",
    "import pathlib, time; time.sleep(2); pathlib.Path('escaped-marker').write_text('alive')",
])
pathlib.Path('started.txt').write_text('started')
time.sleep(30)
"#,
    )
    .unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    let provider = ScriptedProvider::scripted(vec![Ok(tool_response(run_script(
        "call_script_cancel",
        "scripts/slow.py",
        &[],
    )))]);
    let host = open_host(config, provider, &clock);
    let cancellation = Cancellation::new();
    let cancel = cancellation.clone();
    let started = workspace.join("started.txt");
    let scope = scope();
    let (outcome, ()) = tokio::join!(
        host.run_turn(
            &scope,
            Uuid::now_v7(),
            TurnInput::UserMessage("Run and cancel.".to_owned()),
            &cancellation,
        ),
        async {
            for _ in 0..200 {
                if started.exists() {
                    cancel.cancel();
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            panic!("script did not start");
        }
    );
    let outcome = outcome.unwrap();
    assert_eq!(
        outcome.execution.state,
        ExecutionState::Stopped(ExecutionStop::Cancelled)
    );
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_script_cancel")
        .expect("run_script tool record");
    assert_eq!(
        record.outcome,
        agent_core::conversation::ToolOutcome::Error {
            code: "unknown_outcome".to_owned()
        }
    );
    std::thread::sleep(std::time::Duration::from_millis(2_500));
    assert!(!workspace.join("escaped-marker").exists());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn run_script_output_over_budget_returns_promptly_and_kills_descendants() {
    let directory = TempDirectory::new("script-output-budget");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(workspace.join("scripts")).unwrap();
    std::fs::write(
        workspace.join("scripts/flood.py"),
        r#"import pathlib, subprocess, sys, time
subprocess.Popen([
    sys.executable,
    "-c",
    "import pathlib, time; time.sleep(2); pathlib.Path('descendant-marker').write_text('alive')",
])
sys.stdout.write('x' * 4096)
sys.stdout.flush()
time.sleep(30)
"#,
    )
    .unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    config.permission_mode = PermissionModeHandle::new(PermissionMode::FullAccess);
    config.loop_config.max_tool_output_bytes = 64;
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(run_script(
            "call_script_flood",
            "scripts/flood.py",
            &[],
        ))),
        Ok(text_response("Output was too large.")),
    ]);
    let host = open_host(config, provider, &clock);
    let started = std::time::Instant::now();
    let outcome = run_turn(&host, TurnInput::UserMessage("Flood stdout.".to_owned()))
        .await
        .unwrap();
    let elapsed = started.elapsed();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_script_flood")
        .expect("run_script tool record");
    assert_eq!(
        record.outcome,
        agent_core::conversation::ToolOutcome::Error {
            code: "output_too_large".to_owned()
        }
    );
    assert!(
        elapsed < std::time::Duration::from_secs(5),
        "script overflow did not return promptly: {elapsed:?}"
    );
    tokio::time::sleep(std::time::Duration::from_millis(2_500)).await;
    assert!(!workspace.join("descendant-marker").exists());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn run_script_runs_posix_shell_scripts() {
    let directory = TempDirectory::new("script-shell");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(workspace.join("scripts")).unwrap();
    std::fs::write(
        workspace.join("scripts/hello.sh"),
        "printf 'shell-ok\\n' > shell.txt\ncat shell.txt\n",
    )
    .unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(run_script(
            "call_script_sh",
            "scripts/hello.sh",
            &[],
        ))),
        Ok(text_response("Shell complete.")),
    ]);
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(
        &host,
        TurnInput::UserMessage("Run the shell script.".to_owned()),
    )
    .await
    .unwrap();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_script_sh")
        .expect("run_script tool record");
    let agent_core::conversation::ToolOutcome::Result { value } = &record.outcome else {
        panic!("expected script result, got {:?}", record.outcome);
    };
    assert_eq!(value["exit_code"], 0);
    assert_eq!(value["stdout"], "shell-ok\n");
    assert!(workspace.join("shell.txt").exists());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn list_scripts_lists_runnable_workspace_scripts_in_read_only_mode() {
    let directory = TempDirectory::new("list-scripts");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(workspace.join("scripts/tools")).unwrap();
    std::fs::write(
        workspace.join("scripts/weather_fetch.py"),
        "print('weather')",
    )
    .unwrap();
    std::fs::write(workspace.join("scripts/tools/check.sh"), "echo ok").unwrap();
    std::fs::write(workspace.join("notes.txt"), "not a script").unwrap();
    // 工作区根目录的脚本不属于 scripts/，不应出现在清单中。
    std::fs::write(workspace.join("root_level.py"), "print('root')").unwrap();
    let outside = directory.path().join("outside.py");
    std::fs::write(&outside, "print('outside')").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, workspace.join("scripts/linked.py")).unwrap();
    let permission_mode = PermissionModeHandle::new(PermissionMode::WorkspaceWrite);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    config.permission_mode = permission_mode.clone();
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(list_scripts("call_list_scripts"))),
        Ok(text_response("Listed.")),
    ]);
    let host = open_host(config, provider, &clock);
    permission_mode.set(PermissionMode::ReadOnly);
    let outcome = run_turn(
        &host,
        TurnInput::UserMessage("List executable scripts.".to_owned()),
    )
    .await
    .unwrap();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_list_scripts")
        .expect("list_scripts tool record");
    let agent_core::conversation::ToolOutcome::Result { value } = &record.outcome else {
        panic!("expected list result, got {:?}", record.outcome);
    };
    assert_eq!(value["truncated"], false);
    let scripts = value["scripts"].as_array().unwrap();
    let paths: Vec<&str> = scripts
        .iter()
        .map(|entry| entry["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        paths,
        vec!["scripts/tools/check.sh", "scripts/weather_fetch.py"]
    );
    assert_eq!(scripts[0]["interpreter"], "sh");
    assert_eq!(scripts[1]["interpreter"], "python3");
    assert_eq!(scripts[1]["bytes"], "print('weather')".len());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn run_script_returns_nonzero_exit_codes_and_bounds_output() {
    let directory = TempDirectory::new("script-exit");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(workspace.join("scripts")).unwrap();
    std::fs::write(
        workspace.join("scripts/fail.py"),
        "import sys; print('failed', file=sys.stderr); sys.exit(3)",
    )
    .unwrap();
    let config = {
        let mut config = host_config(&directory, &agent, Vec::new(), &clock);
        config.workspace_root = Some(workspace.clone());
        config
    };
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(run_script(
            "call_script_fail",
            "scripts/fail.py",
            &[],
        ))),
        Ok(text_response("Script failed.")),
    ]);
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(
        &host,
        TurnInput::UserMessage("Run failing script.".to_owned()),
    )
    .await
    .unwrap();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_script_fail")
        .expect("run_script tool record");
    let agent_core::conversation::ToolOutcome::Result { value } = &record.outcome else {
        panic!("expected script result, got {:?}", record.outcome);
    };
    assert_eq!(value["exit_code"], 3);
    assert_eq!(value["stderr"], "failed\n");

    std::fs::write(workspace.join("scripts/big.py"), "print('x' * 512)").unwrap();
    let config = {
        let mut config = host_config(&directory, &agent, Vec::new(), &clock);
        config.workspace_root = Some(workspace);
        config.loop_config.max_tool_output_bytes = 64;
        config
    };
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(run_script(
            "call_script_big",
            "scripts/big.py",
            &[],
        ))),
        Ok(text_response("Output was too large.")),
    ]);
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(&host, TurnInput::UserMessage("Print too much.".to_owned()))
        .await
        .unwrap();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_script_big")
        .expect("run_script tool record");
    assert_eq!(
        record.outcome,
        agent_core::conversation::ToolOutcome::Error {
            code: "output_too_large".to_owned()
        }
    );
}

#[cfg(target_os = "macos")]
async fn read_terminal_until<F>(
    host: &DesktopHost,
    terminal_id: &str,
    cursor: u64,
    mut predicate: F,
) -> (String, u64, agent_host::TerminalSnapshot)
where
    F: FnMut(&str, &agent_host::TerminalSnapshot) -> bool,
{
    use std::time::{Duration, Instant};
    let mut output = String::new();
    let mut next_cursor = cursor;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snapshot = host
            .read_terminal(&scope(), terminal_id, next_cursor)
            .unwrap();
        output.push_str(&snapshot.data);
        next_cursor = snapshot.next_cursor;
        if predicate(&output, &snapshot) {
            return (output, next_cursor, snapshot);
        }
        assert!(
            Instant::now() < deadline,
            "terminal did not reach expected state; output: {output:?}; snapshot: {snapshot:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn terminal_read_only_denies_open_and_input_and_audits_denials() {
    let directory = TempDirectory::new("terminal-readonly");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let permission_mode = PermissionModeHandle::new(PermissionMode::WorkspaceWrite);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    config.permission_mode = permission_mode.clone();
    let host = open_host(config, ScriptedProvider::scripted(Vec::new()), &clock);
    let opened = host
        .open_terminal(&scope(), Uuid::now_v7(), None, None)
        .await
        .unwrap();
    host.set_permission_mode(PermissionMode::ReadOnly).unwrap();
    let input_error = host
        .input_terminal(
            &scope(),
            Uuid::now_v7(),
            &opened.terminal_id,
            "printf denied > should-not-exist.txt\r",
        )
        .await
        .unwrap_err();
    assert!(matches!(
        input_error,
        HostError::Terminal(TerminalError::PermissionDenied)
    ));
    let open_error = host
        .open_terminal(&scope(), Uuid::now_v7(), None, None)
        .await
        .unwrap_err();
    assert!(matches!(
        open_error,
        HostError::Terminal(TerminalError::PermissionDenied)
    ));
    host.close_terminal(&scope(), Uuid::now_v7(), &opened.terminal_id)
        .await
        .unwrap();
    assert!(!workspace.join("should-not-exist.txt").exists());
    drop(host);

    let store_clock = Arc::clone(&clock);
    let audit = SqliteAuditLog::open(
        &directory.path().join("audit.sqlite"),
        Box::new(move || store_clock.now()),
    )
    .unwrap();
    let records = agent_core::audit::AuditStore::query(
        &audit,
        &agent_core::audit::AuditQuery::new(agent, 80).unwrap(),
    )
    .unwrap();
    let denied = records
        .iter()
        .filter(|record| {
            let agent_core::audit::AuditEventBody::ExecutionOutcome { outcome, code } =
                &record.event.body
            else {
                return false;
            };
            *outcome == agent_core::audit::AuditExecutionOutcome::Denied
                && code.as_str() == "permission_denied"
        })
        .collect::<Vec<_>>();
    assert_eq!(
        denied.len(),
        2,
        "expected open and input denials: {records:?}"
    );
    let actions = denied
        .iter()
        .map(|record| {
            record
                .event
                .correlation
                .action_id
                .as_ref()
                .unwrap()
                .as_str()
        })
        .collect::<std::collections::BTreeSet<_>>();
    assert!(actions.contains("terminal.open"));
    assert!(actions.contains("terminal.input"));
    let debug = format!("{records:?}");
    assert!(!debug.contains("should-not-exist"));
    assert!(records
        .iter()
        .any(|record| record.event.body.kind() == "grant_used"));
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn terminal_runs_commands_resizes_and_closes_multiple_sessions() {
    let directory = TempDirectory::new("terminal-lifecycle");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    config.permission_mode = PermissionModeHandle::new(PermissionMode::FullAccess);
    let host = open_host(config, ScriptedProvider::scripted(Vec::new()), &clock);
    let first = host
        .open_terminal(&scope(), Uuid::now_v7(), Some(90), Some(28))
        .await
        .unwrap();
    assert_eq!((first.cols, first.rows), (90, 28));
    host.input_terminal(
        &scope(),
        Uuid::now_v7(),
        &first.terminal_id,
        "printf 'first-terminal\\n'\r",
    )
    .await
    .unwrap();
    let (output, cursor, _) = read_terminal_until(&host, &first.terminal_id, 0, |output, _| {
        output.contains("first-terminal")
    })
    .await;
    assert!(output.contains("first-terminal"));
    host.input_terminal(
        &scope(),
        Uuid::now_v7(),
        &first.terminal_id,
        "printf '你好，Soma\\n'\r",
    )
    .await
    .unwrap();
    let (chinese, _cursor, _) =
        read_terminal_until(&host, &first.terminal_id, cursor, |output, _| {
            output.contains("你好，Soma")
        })
        .await;
    assert!(chinese.contains("你好，Soma"));
    host.resize_terminal(&scope(), &first.terminal_id, 120, 40)
        .unwrap();
    let snapshot = host.read_terminal(&scope(), &first.terminal_id, 0).unwrap();
    assert_eq!((snapshot.cols, snapshot.rows), (120, 40));

    let second = host
        .open_terminal(&scope(), Uuid::now_v7(), None, None)
        .await
        .unwrap();
    assert_ne!(first.terminal_id, second.terminal_id);
    host.input_terminal(
        &scope(),
        Uuid::now_v7(),
        &second.terminal_id,
        "printf 'second-terminal\\n'\r",
    )
    .await
    .unwrap();
    read_terminal_until(&host, &second.terminal_id, 0, |output, _| {
        output.contains("second-terminal")
    })
    .await;

    host.input_terminal(
        &scope(),
        Uuid::now_v7(),
        &first.terminal_id,
        "sleep 30 & echo $! > child.pid\r",
    )
    .await
    .unwrap();
    read_terminal_until(&host, &first.terminal_id, 0, |_, _| {
        workspace.join("child.pid").exists()
    })
    .await;
    let child_pid: libc::pid_t = std::fs::read_to_string(workspace.join("child.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(unsafe { libc::kill(child_pid, 0) }, 0);
    host.close_terminal(&scope(), Uuid::now_v7(), &first.terminal_id)
        .await
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let alive = unsafe { libc::kill(child_pid, 0) } == 0;
        if !alive {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "descendant process {child_pid} survived terminal close"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(matches!(
        host.read_terminal(&scope(), &first.terminal_id, 0),
        Err(HostError::Terminal(TerminalError::NotFound))
    ));
    host.input_terminal(
        &scope(),
        Uuid::now_v7(),
        &second.terminal_id,
        "printf 'still-alive\\n'\r",
    )
    .await
    .unwrap();
    read_terminal_until(&host, &second.terminal_id, 0, |output, _| {
        output.contains("still-alive")
    })
    .await;
    host.close_terminal(&scope(), Uuid::now_v7(), &second.terminal_id)
        .await
        .unwrap();
    // 关闭未知或已关闭的终端幂等成功。
    host.close_terminal(&scope(), Uuid::now_v7(), &second.terminal_id)
        .await
        .unwrap();
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn terminal_bounds_output_and_reports_truncation() {
    let directory = TempDirectory::new("terminal-bounded");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace);
    config.permission_mode = PermissionModeHandle::new(PermissionMode::FullAccess);
    let host = open_host(config, ScriptedProvider::scripted(Vec::new()), &clock);
    let opened = host
        .open_terminal(&scope(), Uuid::now_v7(), None, None)
        .await
        .unwrap();
    host.input_terminal(
        &scope(),
        Uuid::now_v7(),
        &opened.terminal_id,
        "yes 0123456789 | head -n 9000\r",
    )
    .await
    .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    let snapshot = loop {
        let snapshot = host
            .read_terminal(&scope(), &opened.terminal_id, 0)
            .unwrap();
        if snapshot.truncated && snapshot.has_more {
            break snapshot;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "terminal output did not truncate: {snapshot:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert!(snapshot.truncated);
    assert!(snapshot.data.len() <= 16 * 1024);
    assert!(snapshot.has_more);
    let next = host
        .read_terminal(&scope(), &opened.terminal_id, snapshot.next_cursor)
        .unwrap();
    assert!(next.data.len() <= 16 * 1024);
    assert!(!snapshot.data.is_empty());
    host.close_terminal(&scope(), Uuid::now_v7(), &opened.terminal_id)
        .await
        .unwrap();
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn terminal_workspace_write_is_sandboxed_and_scrubbed() {
    struct EnvGuard;
    impl Drop for EnvGuard {
        fn drop(&mut self) {
            std::env::remove_var("SOMA_TERMINAL_TEST_SECRET");
        }
    }
    std::env::set_var("SOMA_TERMINAL_TEST_SECRET", "must-not-leak");
    let _guard = EnvGuard;
    let directory = TempDirectory::new("terminal-sandbox");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    let outside = directory.path().join("outside");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "outside-secret").unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    config.permission_mode = PermissionModeHandle::new(PermissionMode::WorkspaceWrite);
    let host = open_host(config, ScriptedProvider::scripted(Vec::new()), &clock);
    let opened = host
        .open_terminal(&scope(), Uuid::now_v7(), None, None)
        .await
        .unwrap();
    host.input_terminal(
        &scope(),
        Uuid::now_v7(),
        &opened.terminal_id,
        "printf 'inside' > inside.txt\nprintf 'escape' > ../outside/escape.txt\ncat ../outside/secret.txt\nprintf 'ENV=%s\\n' \"$SOMA_TERMINAL_TEST_SECRET\"\r",
    )
    .await
    .unwrap();
    let (output, _cursor, _) = read_terminal_until(&host, &opened.terminal_id, 0, |output, _| {
        (output.contains("ENV=\r\n") || output.contains("ENV=\n"))
            && workspace.join("inside.txt").exists()
    })
    .await;
    assert!(workspace.join("inside.txt").exists());
    assert!(!outside.join("escape.txt").exists());
    assert!(!output.contains("outside-secret"));
    assert!(!output.contains("must-not-leak"));
    assert!(output.contains("ENV=\r\n") || output.contains("ENV=\n"));
    host.input_terminal(&scope(), Uuid::now_v7(), &opened.terminal_id, "exit\r")
        .await
        .unwrap();
    let (_output, _cursor, snapshot) =
        read_terminal_until(&host, &opened.terminal_id, 0, |_, snapshot| {
            snapshot.status == TerminalStatus::Exited
        })
        .await;
    assert_eq!(snapshot.status, TerminalStatus::Exited);
    assert_eq!(snapshot.exit_code, Some(0));
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn terminal_full_access_runs_directly_and_validates_inputs() {
    let directory = TempDirectory::new("terminal-full");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    let outside = directory.path().join("outside");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "outside-secret").unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace);
    config.permission_mode = PermissionModeHandle::new(PermissionMode::FullAccess);
    let host = open_host(config, ScriptedProvider::scripted(Vec::new()), &clock);
    assert!(matches!(
        host.open_terminal(&scope(), Uuid::now_v7(), Some(1), None)
            .await,
        Err(HostError::Terminal(TerminalError::InvalidInput))
    ));
    let opened = host
        .open_terminal(&scope(), Uuid::now_v7(), None, None)
        .await
        .unwrap();
    assert!(matches!(
        host.input_terminal(&scope(), Uuid::now_v7(), &opened.terminal_id, "")
            .await,
        Err(HostError::Terminal(TerminalError::InvalidInput))
    ));
    assert!(matches!(
        host.resize_terminal(&scope(), &opened.terminal_id, 0, 24),
        Err(HostError::Terminal(TerminalError::InvalidInput))
    ));
    assert!(matches!(
        host.read_terminal(&scope(), &Uuid::now_v7().to_string(), 0),
        Err(HostError::Terminal(TerminalError::NotFound))
    ));
    host.input_terminal(
        &scope(),
        Uuid::now_v7(),
        &opened.terminal_id,
        "cat ../outside/secret.txt\r",
    )
    .await
    .unwrap();
    let (output, _cursor, _) = read_terminal_until(&host, &opened.terminal_id, 0, |output, _| {
        output.contains("outside-secret")
    })
    .await;
    assert!(output.contains("outside-secret"));
    host.close_terminal(&scope(), Uuid::now_v7(), &opened.terminal_id)
        .await
        .unwrap();
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn terminal_full_access_is_closed_by_workspace_write_downgrade_and_new_terminal_is_sandboxed()
{
    let directory = TempDirectory::new("terminal-downgrade");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    let outside = directory.path().join("outside");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "outside-secret").unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    config.permission_mode = PermissionModeHandle::new(PermissionMode::FullAccess);
    let host = open_host(config, ScriptedProvider::scripted(Vec::new()), &clock);
    let opened = host
        .open_terminal(&scope(), Uuid::now_v7(), None, None)
        .await
        .unwrap();
    host.input_terminal(
        &scope(),
        Uuid::now_v7(),
        &opened.terminal_id,
        "sleep 30 & echo $! > child.pid\r",
    )
    .await
    .unwrap();
    read_terminal_until(&host, &opened.terminal_id, 0, |_, _| {
        workspace.join("child.pid").exists()
    })
    .await;
    let child_pid: libc::pid_t = std::fs::read_to_string(workspace.join("child.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(unsafe { libc::kill(child_pid, 0) }, 0);

    host.set_permission_mode(PermissionMode::WorkspaceWrite)
        .unwrap();
    assert!(matches!(
        host.read_terminal(&scope(), &opened.terminal_id, 0),
        Err(HostError::Terminal(TerminalError::NotFound))
    ));
    assert!(matches!(
        host.resize_terminal(&scope(), &opened.terminal_id, 100, 30),
        Err(HostError::Terminal(TerminalError::NotFound))
    ));
    assert!(matches!(
        host.input_terminal(
            &scope(),
            Uuid::now_v7(),
            &opened.terminal_id,
            "printf 'late' > late.txt\r"
        )
        .await,
        Err(HostError::Terminal(TerminalError::NotFound))
    ));
    assert!(!workspace.join("late.txt").exists());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let alive = unsafe { libc::kill(child_pid, 0) } == 0;
        if !alive {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "descendant process {child_pid} survived terminal close"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    let reopened = host
        .open_terminal(&scope(), Uuid::now_v7(), None, None)
        .await
        .unwrap();
    assert_ne!(reopened.terminal_id, opened.terminal_id);
    host.input_terminal(
        &scope(),
        Uuid::now_v7(),
        &reopened.terminal_id,
        "printf 'inside' > inside.txt\nprintf 'escape' > ../outside/escape.txt\ncat ../outside/secret.txt\nprintf 'CHECK=%s\\n' done\r",
    )
    .await
    .unwrap();
    let (output, _cursor, _) = read_terminal_until(&host, &reopened.terminal_id, 0, |output, _| {
        output.contains("CHECK=done")
    })
    .await;
    assert!(workspace.join("inside.txt").exists());
    assert!(!outside.join("escape.txt").exists());
    assert!(!output.contains("outside-secret"));
    host.close_terminal(&scope(), Uuid::now_v7(), &reopened.terminal_id)
        .await
        .unwrap();
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    let audited_close = records.iter().any(|record| {
        let agent_core::audit::AuditEventBody::ExecutionOutcome { outcome, code } =
            &record.event.body
        else {
            return false;
        };
        *outcome == agent_core::audit::AuditExecutionOutcome::Cancelled
            && code.as_str() == "terminal_closed"
            && record
                .event
                .correlation
                .action_id
                .as_ref()
                .is_some_and(|action_id| action_id.as_str() == "terminal.close")
    });
    assert!(
        audited_close,
        "downgrade close must be audited as terminal.close cancellation: {records:?}"
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn terminal_read_only_downgrade_closes_all_terminals_and_keeps_denials() {
    let directory = TempDirectory::new("terminal-readonly-downgrade");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    config.permission_mode = PermissionModeHandle::new(PermissionMode::FullAccess);
    let host = open_host(config, ScriptedProvider::scripted(Vec::new()), &clock);
    let first = host
        .open_terminal(&scope(), Uuid::now_v7(), None, None)
        .await
        .unwrap();
    let second = host
        .open_terminal(&scope(), Uuid::now_v7(), None, None)
        .await
        .unwrap();
    for terminal in [&first, &second] {
        host.input_terminal(
            &scope(),
            Uuid::now_v7(),
            &terminal.terminal_id,
            "printf 'ALIVE%s\\n' '_OK'\r",
        )
        .await
        .unwrap();
        read_terminal_until(&host, &terminal.terminal_id, 0, |output, _| {
            output.contains("ALIVE_OK")
        })
        .await;
    }
    host.set_permission_mode(PermissionMode::ReadOnly).unwrap();
    for terminal in [&first, &second] {
        assert!(matches!(
            host.read_terminal(&scope(), &terminal.terminal_id, 0),
            Err(HostError::Terminal(TerminalError::NotFound))
        ));
        assert!(matches!(
            host.resize_terminal(&scope(), &terminal.terminal_id, 100, 30),
            Err(HostError::Terminal(TerminalError::NotFound))
        ));
        assert!(matches!(
            host.input_terminal(
                &scope(),
                Uuid::now_v7(),
                &terminal.terminal_id,
                "printf 'denied' > denied.txt\r"
            )
            .await,
            Err(HostError::Terminal(TerminalError::PermissionDenied))
        ));
    }
    assert!(matches!(
        host.open_terminal(&scope(), Uuid::now_v7(), None, None)
            .await,
        Err(HostError::Terminal(TerminalError::PermissionDenied))
    ));
    assert!(!workspace.join("denied.txt").exists());
    host.close_terminal(&scope(), Uuid::now_v7(), &first.terminal_id)
        .await
        .unwrap();
    host.close_terminal(&scope(), Uuid::now_v7(), &second.terminal_id)
        .await
        .unwrap();
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    let forced_closes = records
        .iter()
        .filter(|record| {
            let agent_core::audit::AuditEventBody::ExecutionOutcome { outcome, code } =
                &record.event.body
            else {
                return false;
            };
            *outcome == agent_core::audit::AuditExecutionOutcome::Cancelled
                && code.as_str() == "terminal_closed"
                && record
                    .event
                    .correlation
                    .action_id
                    .as_ref()
                    .is_some_and(|action_id| action_id.as_str() == "terminal.close")
        })
        .count();
    assert_eq!(
        forced_closes, 2,
        "both downgraded terminals must be audited as terminal_closed: {records:?}"
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn terminal_input_racing_downgrade_cannot_reach_pre_downgrade_process() {
    let directory = TempDirectory::new("terminal-downgrade-race");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace.clone());
    config.permission_mode = PermissionModeHandle::new(PermissionMode::FullAccess);
    let (gate, entered, release) = GatedApprover::new(&clock, "terminal.input");
    config.approver = Arc::new(gate);
    let host = Arc::new(open_host(
        config,
        ScriptedProvider::scripted(Vec::new()),
        &clock,
    ));
    let opened = host
        .open_terminal(&scope(), Uuid::now_v7(), None, None)
        .await
        .unwrap();
    let input_host = Arc::clone(&host);
    let input_scope = scope();
    let terminal_id = opened.terminal_id.clone();
    let input_task = tokio::spawn(async move {
        input_host
            .input_terminal(
                &input_scope,
                Uuid::now_v7(),
                &terminal_id,
                "printf 'raced' > raced.txt\r",
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified())
        .await
        .expect("input must reach authorization before the downgrade");
    host.set_permission_mode(PermissionMode::WorkspaceWrite)
        .unwrap();
    release.notify_one();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), input_task)
        .await
        .expect("input resolves after downgrade")
        .unwrap();
    assert!(matches!(
        result,
        Err(HostError::Terminal(TerminalError::NotFound))
            | Err(HostError::Terminal(TerminalError::Closed))
    ));
    assert!(!workspace.join("raced.txt").exists());
    assert!(matches!(
        host.read_terminal(&scope(), &opened.terminal_id, 0),
        Err(HostError::Terminal(TerminalError::NotFound))
    ));
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn terminal_workspace_write_survives_upgrade_to_full_access() {
    let directory = TempDirectory::new("terminal-upgrade");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace);
    config.permission_mode = PermissionModeHandle::new(PermissionMode::WorkspaceWrite);
    let host = open_host(config, ScriptedProvider::scripted(Vec::new()), &clock);
    let opened = host
        .open_terminal(&scope(), Uuid::now_v7(), None, None)
        .await
        .unwrap();
    host.input_terminal(
        &scope(),
        Uuid::now_v7(),
        &opened.terminal_id,
        "printf 'SOMA%s\\n' '_READY'\r",
    )
    .await
    .unwrap();
    read_terminal_until(&host, &opened.terminal_id, 0, |output, _| {
        output.contains("SOMA_READY")
    })
    .await;
    host.set_permission_mode(PermissionMode::FullAccess)
        .unwrap();
    host.input_terminal(
        &scope(),
        Uuid::now_v7(),
        &opened.terminal_id,
        "printf 'still-%s\\n' 'usable'\r",
    )
    .await
    .unwrap();
    let (output, _cursor, _) = read_terminal_until(&host, &opened.terminal_id, 0, |output, _| {
        output.contains("still-usable")
    })
    .await;
    assert!(output.contains("still-usable"));
    host.close_terminal(&scope(), Uuid::now_v7(), &opened.terminal_id)
        .await
        .unwrap();
}

#[tokio::test]
async fn workspace_tools_resolve_each_sessions_project_root() {
    let directory = TempDirectory::new("project-workspace-tools");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let default_workspace = directory.path().join("workspace");
    let project_a = directory.path().join("project-a");
    let project_b = directory.path().join("project-b");
    for path in [&default_workspace, &project_a, &project_b] {
        std::fs::create_dir_all(path).unwrap();
    }
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(default_workspace.clone());
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(write_file("call_a", "notes/a.txt", "from A"))),
        Ok(text_response("A complete.")),
        Ok(tool_response(write_file("call_b", "notes/b.txt", "from B"))),
        Ok(text_response("B complete.")),
    ]);
    let host = open_host(config, provider, &clock);
    let alpha = create_project(&host, "Alpha", Some(project_a.clone())).await;
    let beta = create_project(&host, "Beta", Some(project_b.clone())).await;
    let scope_a = scope_with(101);
    let scope_b = scope_with(102);
    host.assign_session(&scope_a, Some(alpha.project_id), SessionRole::Lead)
        .await
        .unwrap();
    host.assign_session(&scope_b, Some(beta.project_id), SessionRole::Lead)
        .await
        .unwrap();

    run_turn_for(
        &host,
        &scope_a,
        TurnInput::UserMessage("Write A.".to_owned()),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(project_a.join("notes/a.txt")).unwrap(),
        "from A"
    );
    assert!(!project_b.join("notes/a.txt").exists());
    assert!(!default_workspace.join("notes").exists());

    run_turn_for(
        &host,
        &scope_b,
        TurnInput::UserMessage("Write B.".to_owned()),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(project_b.join("notes/b.txt")).unwrap(),
        "from B"
    );
    assert_eq!(
        std::fs::read_to_string(project_a.join("notes/a.txt")).unwrap(),
        "from A"
    );
    assert!(!project_a.join("notes/b.txt").exists());
}

#[tokio::test]
async fn scoped_workspace_reads_and_inbox_default_stay_isolated() {
    let directory = TempDirectory::new("project-workspace-read");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let default_workspace = directory.path().join("workspace");
    let project_a = directory.path().join("project-a");
    for path in [&default_workspace, &project_a] {
        std::fs::create_dir_all(path).unwrap();
    }
    std::fs::write(default_workspace.join("inbox.txt"), "inbox").unwrap();
    std::fs::write(project_a.join("a-only.txt"), "alpha").unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(default_workspace);
    let host = open_host(config, ScriptedProvider::scripted(Vec::new()), &clock);
    let alpha = create_project(&host, "Alpha", Some(project_a)).await;
    let scope_a = scope_with(111);
    let scope_inbox = scope_with(112);
    host.assign_session(&scope_a, Some(alpha.project_id), SessionRole::Lead)
        .await
        .unwrap();

    let entries = host.workspace_list_for(&scope_a, None).await.unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "a-only.txt");
    let file = host
        .workspace_read_for(&scope_a, "a-only.txt")
        .await
        .unwrap();
    assert_eq!(file.text.as_deref(), Some("alpha"));
    assert!(matches!(
        host.workspace_read_for(&scope_a, "inbox.txt").await,
        Err(HostError::Workspace(WorkspaceError::NotFound))
    ));
    assert!(matches!(
        host.workspace_read_for(&scope_a, "../workspace/inbox.txt")
            .await,
        Err(HostError::Workspace(WorkspaceError::InvalidPath))
    ));

    let inbox_entries = host.workspace_list_for(&scope_inbox, None).await.unwrap();
    assert_eq!(inbox_entries.len(), 1);
    assert_eq!(inbox_entries[0].name, "inbox.txt");
    assert!(matches!(
        host.workspace_read_for(&scope_inbox, "a-only.txt").await,
        Err(HostError::Workspace(WorkspaceError::NotFound))
    ));

    let root = alpha.workspace_root.clone().unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    assert!(matches!(
        host.workspace_list_for(&scope_a, None).await,
        Err(HostError::Workspace(WorkspaceError::Unavailable))
    ));
}

#[tokio::test]
async fn project_workspaces_reject_overlaps_and_allocate_unique_managed_roots() {
    let directory = TempDirectory::new("project-workspace-bind");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let default_workspace = directory.path().join("workspace");
    let nested = default_workspace.join("nested");
    let first_root = directory.path().join("first");
    let first_nested = first_root.join("child");
    for path in [&default_workspace, &nested, &first_root, &first_nested] {
        std::fs::create_dir_all(path).unwrap();
    }
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(default_workspace.clone());
    let host = open_host(config, ScriptedProvider::scripted(Vec::new()), &clock);

    for conflicting in [
        default_workspace.clone(),
        nested.clone(),
        directory.path().to_path_buf(),
    ] {
        let error = host
            .create_project(ProjectDraft {
                name: "Conflicting".to_owned(),
                summary: String::new(),
                aliases: Vec::new(),
                workspace_root: Some(conflicting),
                status: ProjectStatus::Active,
            })
            .await
            .unwrap_err();
        assert!(
            matches!(error, HostError::Workspace(WorkspaceError::Overlap)),
            "unexpected error: {error:?}"
        );
    }

    let first = create_project(&host, "First", Some(first_root.clone())).await;
    let same_error = host
        .create_project(ProjectDraft {
            name: "Same".to_owned(),
            summary: String::new(),
            aliases: Vec::new(),
            workspace_root: Some(first_root.clone()),
            status: ProjectStatus::Active,
        })
        .await
        .unwrap_err();
    assert!(matches!(
        same_error,
        HostError::Workspace(WorkspaceError::Overlap)
    ));
    let nested_error = host
        .create_project(ProjectDraft {
            name: "Nested".to_owned(),
            summary: String::new(),
            aliases: Vec::new(),
            workspace_root: Some(first_nested),
            status: ProjectStatus::Active,
        })
        .await
        .unwrap_err();
    assert!(matches!(
        nested_error,
        HostError::Workspace(WorkspaceError::Overlap)
    ));

    let managed = create_project(&host, "Managed", None).await;
    let managed_root = managed.workspace_root.clone().expect("managed workspace");
    assert!(std::path::Path::new(&managed_root).is_dir());
    let projects_root = std::fs::canonicalize(directory.path())
        .unwrap()
        .join("projects");
    assert!(std::path::Path::new(&managed_root).starts_with(projects_root));
    let second_managed = create_project(&host, "Managed Two", None).await;
    assert_ne!(second_managed.workspace_root, managed.workspace_root);

    let update_error = host
        .update_project(
            managed.project_id,
            ProjectDraft {
                name: managed.name.clone(),
                summary: managed.summary.clone(),
                aliases: managed.aliases.clone(),
                workspace_root: second_managed.workspace_root.as_ref().map(PathBuf::from),
                status: ProjectStatus::Active,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        update_error,
        HostError::Workspace(WorkspaceError::Overlap)
    ));
    assert_eq!(
        host.project(managed.project_id)
            .await
            .unwrap()
            .workspace_root,
        Some(managed_root.clone())
    );
    assert_eq!(
        host.project(first.project_id).await.unwrap().workspace_root,
        Some(
            std::fs::canonicalize(&first_root)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        )
    );

    std::fs::write(std::path::Path::new(&managed_root).join("keep.txt"), "keep").unwrap();
    host.delete_project(managed.project_id).await.unwrap();
    assert!(std::path::Path::new(&managed_root)
        .join("keep.txt")
        .exists());
}

#[cfg(unix)]
#[tokio::test]
async fn project_workspace_rejects_symlink_escapes_to_another_project() {
    let directory = TempDirectory::new("project-workspace-symlink");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let default_workspace = directory.path().join("workspace");
    let project_a = directory.path().join("project-a");
    let project_b = directory.path().join("project-b");
    for path in [&default_workspace, &project_a, &project_b] {
        std::fs::create_dir_all(path).unwrap();
    }
    std::fs::write(project_b.join("secret.txt"), "beta-secret").unwrap();
    std::os::unix::fs::symlink(&project_b, project_a.join("leakdir")).unwrap();
    std::os::unix::fs::symlink(project_b.join("secret.txt"), project_a.join("leak.txt")).unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(default_workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(write_file(
            "call_symlink",
            "leakdir/escaped.txt",
            "bad",
        ))),
        Ok(text_response("Rejected.")),
    ]);
    let host = open_host(config, provider, &clock);
    let alpha = create_project(&host, "Alpha", Some(project_a)).await;
    let scope_a = scope_with(121);
    host.assign_session(&scope_a, Some(alpha.project_id), SessionRole::Lead)
        .await
        .unwrap();

    assert!(matches!(
        host.workspace_read_for(&scope_a, "leak.txt").await,
        Err(HostError::Workspace(WorkspaceError::InvalidPath))
    ));
    assert!(matches!(
        host.workspace_list_for(&scope_a, Some("leakdir")).await,
        Err(HostError::Workspace(WorkspaceError::InvalidPath))
    ));
    let outcome = run_turn_for(
        &host,
        &scope_a,
        TurnInput::UserMessage("Try it.".to_owned()),
    )
    .await
    .unwrap();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_symlink")
        .expect("write_file tool record");
    assert_eq!(
        record.outcome,
        agent_core::conversation::ToolOutcome::Error {
            code: "invalid_arguments".to_owned()
        }
    );
    assert!(!project_b.join("escaped.txt").exists());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn worker_script_forces_restricted_sandbox_in_full_access_mode() {
    let directory = TempDirectory::new("worker-script-sandbox");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let default_workspace = directory.path().join("workspace");
    let project_a = directory.path().join("project-a");
    let project_b = directory.path().join("project-b");
    for path in [&default_workspace, &project_a, &project_b] {
        std::fs::create_dir_all(path).unwrap();
    }
    let secret = project_b.join("secret.txt");
    std::fs::write(&secret, "beta-secret").unwrap();
    let escape = project_b.join("escape.txt");
    std::fs::create_dir_all(project_a.join("scripts")).unwrap();
    std::fs::write(
        project_a.join("scripts/probe.py"),
        r#"import json, pathlib, sys
report = {}
try:
    pathlib.Path(sys.argv[1]).read_text()
    report["read_secret"] = True
except OSError:
    report["read_secret"] = False
try:
    pathlib.Path(sys.argv[2]).write_text("bad")
    report["write_escape"] = True
except OSError:
    report["write_escape"] = False
print(json.dumps(report))
"#,
    )
    .unwrap();
    let permission_mode = PermissionModeHandle::new(PermissionMode::WorkspaceWrite);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(default_workspace);
    config.permission_mode = permission_mode.clone();
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(run_script(
            "call_worker_probe",
            "scripts/probe.py",
            &[secret.to_str().unwrap(), escape.to_str().unwrap()],
        ))),
        Ok(text_response("Done.")),
    ]);
    let host = open_host(config, provider, &clock);
    let alpha = create_project(&host, "Alpha", Some(project_a)).await;
    let scope_worker = scope_with(131);
    host.assign_session(&scope_worker, Some(alpha.project_id), SessionRole::Worker)
        .await
        .unwrap();
    permission_mode.set(PermissionMode::FullAccess);

    let outcome = run_turn_for(
        &host,
        &scope_worker,
        TurnInput::UserMessage("Run the probe.".to_owned()),
    )
    .await
    .unwrap();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_worker_probe")
        .expect("run_script tool record");
    let agent_core::conversation::ToolOutcome::Result { value } = &record.outcome else {
        panic!("expected script result, got {:?}", record.outcome);
    };
    assert_eq!(value["exit_code"], 0);
    let report: serde_json::Value =
        serde_json::from_str(value["stdout"].as_str().unwrap()).unwrap();
    assert_eq!(report["read_secret"], false);
    assert_eq!(report["write_escape"], false);
    assert!(!escape.exists());
}

struct GateProvider {
    started: mpsc::UnboundedSender<String>,
    gates: Mutex<HashMap<String, Arc<Notify>>>,
}

impl GateProvider {
    fn new(labels: &[&str]) -> (Arc<Self>, mpsc::UnboundedReceiver<String>) {
        let (started, receiver) = mpsc::unbounded_channel();
        let gates = labels
            .iter()
            .map(|label| ((*label).to_owned(), Arc::new(Notify::new())))
            .collect();
        (
            Arc::new(Self {
                started,
                gates: Mutex::new(gates),
            }),
            receiver,
        )
    }

    fn release(&self, label: &str) {
        if let Some(gate) = self.gates.lock().unwrap().get(label) {
            gate.notify_one();
        }
    }
}

#[async_trait]
impl ModelProvider for GateProvider {
    async fn generate(
        &self,
        _context: &ModelContext,
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelProviderError> {
        let label = request
            .messages
            .iter()
            .rev()
            .find(|message| message.role == ModelRole::User)
            .map(|message| message.text.clone())
            .unwrap_or_default();
        let gate = self.gates.lock().unwrap().get(&label).cloned();
        let Some(gate) = gate else {
            return Ok(text_response(&format!("unexpected {label}")));
        };
        let _ = self.started.send(label.clone());
        gate.notified().await;
        Ok(text_response(&format!("done {label}")))
    }

    fn supports_tool_calls(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn sessions_run_concurrently_with_targeted_cancellation_and_single_active_guard() {
    let directory = TempDirectory::new("session-runtime");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let default_workspace = directory.path().join("workspace");
    let project_a = directory.path().join("project-a");
    let project_b = directory.path().join("project-b");
    for path in [&default_workspace, &project_a, &project_b] {
        std::fs::create_dir_all(path).unwrap();
    }
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(default_workspace);
    let (provider, mut started) = GateProvider::new(&["slow A", "slow B"]);
    let host_clock = Arc::clone(&clock);
    let host = Arc::new(
        DesktopHost::open(
            config,
            Some(provider.clone()),
            Arc::new(move || host_clock.now()),
        )
        .unwrap(),
    );
    let alpha = create_project(&host, "Alpha", Some(project_a)).await;
    let beta = create_project(&host, "Beta", Some(project_b)).await;
    let scope_a = scope_with(201);
    let scope_b = scope_with(202);
    host.assign_session(&scope_a, Some(alpha.project_id), SessionRole::Lead)
        .await
        .unwrap();
    host.assign_session(&scope_b, Some(beta.project_id), SessionRole::Lead)
        .await
        .unwrap();

    let cancel_a = Cancellation::new();
    let cancel_b = Cancellation::new();
    let task_a = {
        let host = Arc::clone(&host);
        let scope = scope_a.clone();
        let cancellation = cancel_a.clone();
        tokio::spawn(async move {
            host.run_turn(
                &scope,
                Uuid::now_v7(),
                TurnInput::UserMessage("slow A".to_owned()),
                &cancellation,
            )
            .await
        })
    };
    let task_b = {
        let host = Arc::clone(&host);
        let scope = scope_b.clone();
        let cancellation = cancel_b.clone();
        tokio::spawn(async move {
            host.run_turn(
                &scope,
                Uuid::now_v7(),
                TurnInput::UserMessage("slow B".to_owned()),
                &cancellation,
            )
            .await
        })
    };

    let mut seen = Vec::new();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while seen.len() < 2 {
            if let Some(label) = started.recv().await {
                seen.push(label);
            }
        }
    })
    .await
    .expect("both sessions should reach the model concurrently");
    assert!(seen.iter().any(|label| label == "slow A"));
    assert!(seen.iter().any(|label| label == "slow B"));

    let duplicate = host
        .run_turn(
            &scope_a,
            Uuid::now_v7(),
            TurnInput::UserMessage("duplicate".to_owned()),
            &Cancellation::new(),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        duplicate,
        HostError::Loop(AgentLoopError::Store(
            agent_core::conversation::ConversationStoreError::ActiveExecution
        ))
    ));

    cancel_a.cancel();
    let outcome_a = task_a.await.unwrap().unwrap();
    assert_eq!(
        outcome_a.execution.state,
        ExecutionState::Stopped(ExecutionStop::Cancelled)
    );

    provider.release("slow B");
    let outcome_b = task_b.await.unwrap().unwrap();
    assert_eq!(outcome_b.execution.state, ExecutionState::Completed);
    assert_eq!(outcome_b.reply.as_deref(), Some("done slow B"));

    let history_a = host.history(&scope_a, None, 20).await.unwrap();
    let history_b = host.history(&scope_b, None, 20).await.unwrap();
    assert!(!format!("{history_a:?}").contains("done slow B"));
    assert!(!format!("{history_b:?}").contains("slow A"));
    assert!(format!("{history_b:?}").contains("done slow B"));
}

#[tokio::test]
async fn startup_recovery_marks_running_executions_interrupted_once() {
    let directory = TempDirectory::new("session-recovery");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let scope = scope_with(301);
    let execution_id;
    {
        let store = SqliteAgentStore::open(&directory.path().join("conversation.sqlite")).unwrap();
        let Admission::Started(execution) = store
            .admit(
                &scope,
                Uuid::now_v7(),
                TurnInput::UserMessage("pending".to_owned()),
                clock.now().unwrap(),
            )
            .await
            .unwrap()
        else {
            panic!("expected started execution");
        };
        execution_id = execution.execution_id;
    }
    {
        let host = open_host(
            host_config(&directory, &agent, Vec::new(), &clock),
            ScriptedProvider::scripted(Vec::new()),
            &clock,
        );
        let latest = host.latest_execution(&scope).await.unwrap();
        assert_eq!(latest.execution_id, execution_id);
        assert_eq!(
            latest.state,
            ExecutionState::Stopped(ExecutionStop::Interrupted)
        );
    }
    let host = open_host(
        host_config(&directory, &agent, Vec::new(), &clock),
        ScriptedProvider::scripted(Vec::new()),
        &clock,
    );
    let latest = host.latest_execution(&scope).await.unwrap();
    assert_eq!(
        latest.state,
        ExecutionState::Stopped(ExecutionStop::Interrupted)
    );
}

#[tokio::test]
async fn ask_question_persists_project_question_and_delivers_answer_once() {
    let directory = TempDirectory::new("ask-question");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let default_workspace = directory.path().join("workspace");
    let project_workspace = directory.path().join("trip");
    std::fs::create_dir_all(&default_workspace).unwrap();
    std::fs::create_dir_all(&project_workspace).unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(default_workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(ask_question_call(
            "call_question",
            "Where in Japan?",
        ))),
        Ok(text_response("Please choose a city.")),
        Ok(text_response("Kyoto works.")),
        Ok(text_response("Next turn.")),
    ]);
    let requests = Arc::clone(&provider);
    let host = open_host(config, provider, &clock);
    let project = create_project(&host, "Japan Trip", Some(project_workspace)).await;
    let scope = scope_with(401);
    host.assign_session(&scope, Some(project.project_id), SessionRole::Lead)
        .await
        .unwrap();

    let outcome = run_turn_for(
        &host,
        &scope,
        TurnInput::UserMessage("Plan Japan.".to_owned()),
    )
    .await
    .unwrap();
    let record = outcome
        .tool_calls
        .iter()
        .find(|record| record.call_id == "call_question")
        .expect("ask_question tool record");
    let agent_core::conversation::ToolOutcome::Result { value } = &record.outcome else {
        panic!("expected question result, got {:?}", record.outcome);
    };
    assert_eq!(value["status"], "pending");
    assert_eq!(value["blocking"], true);
    let question_id = uuid::Uuid::parse_str(value["question_id"].as_str().unwrap()).unwrap();
    let question_id = agent_core::identity::QuestionId::from(question_id);
    let questions = host.questions(&scope, true).await.unwrap();
    assert_eq!(questions.len(), 1);
    assert_eq!(questions[0].question_id, question_id);
    assert_eq!(questions[0].project_id, Some(project.project_id));
    assert_eq!(questions[0].prompt, "Where in Japan?");
    assert_eq!(questions[0].status, QuestionStatus::Pending);
    assert_eq!(questions[0].options.len(), 2);
    assert!(questions[0].turn_id.is_some());

    let continued = run_turn_for(
        &host,
        &scope,
        TurnInput::QuestionReply {
            question_id,
            resolution: QuestionResolution::Answer(QuestionAnswer {
                option_id: Some("kyoto".to_owned()),
                text: Some("Near the station".to_owned()),
            }),
        },
    )
    .await
    .unwrap();
    assert_eq!(continued.reply.as_deref(), Some("Kyoto works."));
    assert!(run_turn_for(
        &host,
        &scope,
        TurnInput::QuestionReply {
            question_id,
            resolution: QuestionResolution::Skip,
        },
    )
    .await
    .is_err());
    let second_turn = requests.requests();
    assert_eq!(second_turn.len(), 3);
    let delivered = second_turn[2].messages.last().unwrap();
    assert_eq!(delivered.role, ModelRole::User);
    let reply: serde_json::Value = serde_json::from_str(&delivered.text).unwrap();
    assert_eq!(reply["source"], "user-question-reply");
    assert_eq!(reply["question_id"], Uuid::from(question_id).to_string());
    assert_eq!(reply["status"], "answered");
    assert_eq!(reply["answer"]["option_id"], "kyoto");
    assert_eq!(reply["answer"]["text"], "Near the station");
    assert!(!second_turn[2].messages[0].text.contains("Near the station"));
    let consumed = host.questions(&scope, true).await.unwrap();
    assert_eq!(consumed[0].status, QuestionStatus::Answered);
    assert!(consumed[0].consumed_at.is_some());
}

#[tokio::test]
async fn skipping_a_question_continues_its_origin_session() {
    let directory = TempDirectory::new("skip-question");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(ask_question_call("skip_call", "Which city?"))),
        Ok(text_response("Please choose.")),
        Ok(text_response("I will propose both cities.")),
    ]);
    let requests = Arc::clone(&provider);
    let host = open_host(config, provider, &clock);
    let scope = scope();
    run_turn_for(
        &host,
        &scope,
        TurnInput::UserMessage("Plan a trip.".to_owned()),
    )
    .await
    .unwrap();
    let question = host.questions(&scope, true).await.unwrap().remove(0);
    let input = TurnInput::QuestionReply {
        question_id: question.question_id,
        resolution: QuestionResolution::Skip,
    };
    assert!(run_turn_for(&host, &scope_with(512), input.clone())
        .await
        .is_err());
    assert_eq!(
        host.questions(&scope, true).await.unwrap()[0].status,
        QuestionStatus::Pending
    );
    let result = run_turn_for(&host, &scope, input).await.unwrap();
    assert_eq!(result.reply.as_deref(), Some("I will propose both cities."));
    let model_requests = requests.requests();
    assert_eq!(model_requests.len(), 3);
    let delivered = model_requests[2].messages.last().unwrap();
    assert_eq!(delivered.role, ModelRole::User);
    let reply: serde_json::Value = serde_json::from_str(&delivered.text).unwrap();
    assert_eq!(reply["status"], "skipped");
    assert!(reply.get("answer").is_none());
    let consumed = host.questions(&scope, true).await.unwrap();
    assert_eq!(consumed[0].status, QuestionStatus::Declined);
    assert!(consumed[0].consumed_at.is_some());
}

#[tokio::test]
async fn saved_question_answer_can_be_delivered_after_provider_failure() {
    let directory = TempDirectory::new("question-retry");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(ask_question_call(
            "retry_call",
            "Which city?",
        ))),
        Ok(text_response("Please choose.")),
        Err(ModelProviderError::ProviderUnavailable),
        Ok(text_response("Back online.")),
    ]);
    let requests = Arc::clone(&provider);
    let host = open_host(config, provider, &clock);
    let scope = scope();
    run_turn_for(
        &host,
        &scope,
        TurnInput::UserMessage("Plan a trip.".to_owned()),
    )
    .await
    .unwrap();
    let question = host.questions(&scope, true).await.unwrap().remove(0);
    assert!(run_turn_for(
        &host,
        &scope,
        TurnInput::QuestionReply {
            question_id: question.question_id,
            resolution: QuestionResolution::Answer(QuestionAnswer {
                option_id: Some("kyoto".to_owned()),
                text: None,
            }),
        },
    )
    .await
    .is_err());
    let failed = host.latest_execution(&scope).await.unwrap();
    let result = run_turn_for(&host, &scope, TurnInput::Retry(failed.execution_id))
        .await
        .unwrap();
    assert_eq!(result.reply.as_deref(), Some("Back online."));
    let requests = requests.requests();
    assert_eq!(requests.len(), 4);
    assert_eq!(requests[2].messages.last(), requests[3].messages.last());
}

#[tokio::test]
async fn a_worker_cannot_ask_a_user_question() {
    let directory = TempDirectory::new("worker-question");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(ask_question_call(
            "worker_ask",
            "Which city?",
        ))),
        Ok(text_response("I need a city from the Lead.")),
    ]);
    let requests = Arc::clone(&provider);
    let host = open_host(config, provider, &clock);
    let scope = scope_with(519);
    let project = create_project(&host, "Worker Project", None).await;
    host.assign_session(&scope, Some(project.project_id), SessionRole::Worker)
        .await
        .unwrap();

    let result = run_turn_for(
        &host,
        &scope,
        TurnInput::UserMessage("Plan a trip.".to_owned()),
    )
    .await
    .unwrap();
    assert!(requests
        .requests()
        .iter()
        .all(|request| request.tools.iter().all(|tool| tool.name != "ask_question")));
    assert!(matches!(
        &result.tool_calls[0].outcome,
        ToolOutcome::Error { .. }
    ));
    assert!(host.questions(&scope, true).await.unwrap().is_empty());
}

#[tokio::test]
async fn legacy_answer_is_delivered_in_the_next_turn() {
    let directory = TempDirectory::new("legacy-answer");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(ask_question_call(
            "legacy_call",
            "Where in Japan?",
        ))),
        Ok(text_response("Please choose.")),
        Ok(text_response("Kyoto works.")),
        Ok(text_response("Next turn.")),
    ]);
    let requests = Arc::clone(&provider);
    let host = open_host(config, provider, &clock);
    let scope = scope();
    run_turn_for(
        &host,
        &scope,
        TurnInput::UserMessage("Plan Japan.".to_owned()),
    )
    .await
    .unwrap();
    let question_id = host.questions(&scope, true).await.unwrap()[0].question_id;
    let answered = host
        .answer_question(
            &scope,
            question_id,
            QuestionAnswer {
                option_id: Some("kyoto".to_owned()),
                text: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(answered.status, QuestionStatus::Answered);
    assert!(answered.answer.is_some());

    run_turn_for(
        &host,
        &scope,
        TurnInput::UserMessage("Continue.".to_owned()),
    )
    .await
    .unwrap();
    let second_turn = requests.requests();
    assert_eq!(second_turn.len(), 3);
    let delivered = &second_turn[2]
        .messages
        .iter()
        .find(|message| {
            message.role == ModelRole::User && message.text.contains("user-question-reply")
        })
        .unwrap()
        .text;
    assert!(delivered.contains("Where in Japan?"));
    assert!(delivered.contains("Kyoto"));
    assert!(!second_turn[1].messages[0].text.contains("Where in Japan?"));

    run_turn_for(&host, &scope, TurnInput::UserMessage("Again.".to_owned()))
        .await
        .unwrap();
    let third_turn = requests.requests();
    assert_eq!(third_turn.len(), 4);
    assert!(!third_turn[3].messages[0].text.contains("Where in Japan?"));
    assert_eq!(
        third_turn[3]
            .messages
            .iter()
            .filter(|message| {
                message.role == ModelRole::User && message.text.contains("user-question-reply")
            })
            .count(),
        1
    );
    let consumed = host.questions(&scope, true).await.unwrap();
    assert!(consumed[0].consumed_at.is_some());
}

#[tokio::test]
async fn question_answers_stay_in_origin_session_and_survive_restart() {
    let directory = TempDirectory::new("question-restart");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let scope_a = scope_with(411);
    let scope_b = scope_with(412);
    let question_id;
    {
        let mut config = host_config(&directory, &agent, Vec::new(), &clock);
        config.workspace_root = Some(workspace.clone());
        let provider = ScriptedProvider::scripted(vec![
            Ok(tool_response(ask_question_call("call_q1", "Pick a city?"))),
            Ok(text_response("Choose.")),
            Ok(tool_response(ask_question_call(
                "call_q2",
                "Pending after restart?",
            ))),
            Ok(text_response("Still choose.")),
        ]);
        let host = open_host(config, provider, &clock);
        run_turn_for(&host, &scope_a, TurnInput::UserMessage("Plan.".to_owned()))
            .await
            .unwrap();
        // 第二个问题保持 pending，用于验证重启后仍可见。
        run_turn_for(
            &host,
            &scope_a,
            TurnInput::UserMessage("Another question.".to_owned()),
        )
        .await
        .unwrap();
        let question = host
            .questions(&scope_a, true)
            .await
            .unwrap()
            .into_iter()
            .find(|question| question.prompt == "Pick a city?")
            .unwrap();
        question_id = question.question_id;
        host.answer_question(
            &scope_a,
            question_id,
            QuestionAnswer {
                option_id: Some("tokyo".to_owned()),
                text: None,
            },
        )
        .await
        .unwrap();
    }

    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(text_response("B response.")),
        Ok(text_response("A response.")),
        Ok(text_response("A again.")),
    ]);
    let requests = Arc::clone(&provider);
    let host = open_host(config, provider, &clock);
    let persisted = host.questions(&scope_a, true).await.unwrap();
    assert_eq!(persisted.len(), 2);
    assert!(persisted
        .iter()
        .any(|question| question.status == QuestionStatus::Answered));
    assert!(persisted
        .iter()
        .any(|question| question.status == QuestionStatus::Pending));

    run_turn_for(&host, &scope_b, TurnInput::UserMessage("Other.".to_owned()))
        .await
        .unwrap();
    assert!(!requests.requests()[0].messages[0]
        .text
        .contains("Pick a city?"));

    run_turn_for(
        &host,
        &scope_a,
        TurnInput::UserMessage("Continue.".to_owned()),
    )
    .await
    .unwrap();
    assert!(requests.requests()[1].messages.iter().any(|message| {
        message.role == ModelRole::User
            && message.text.contains("user-question-reply")
            && message.text.contains("Pick a city?")
            && message.text.contains("Tokyo")
    }));

    run_turn_for(&host, &scope_a, TurnInput::UserMessage("Again.".to_owned()))
        .await
        .unwrap();
    assert!(!requests.requests()[2].messages[0]
        .text
        .contains("Pick a city?"));
    assert!(host
        .questions(&scope_a, true)
        .await
        .unwrap()
        .iter()
        .any(|question| question.prompt == "Pending after restart?"
            && question.status == QuestionStatus::Pending));
}

#[tokio::test]
async fn archiving_a_project_cancels_pending_questions() {
    let directory = TempDirectory::new("question-archive");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    let project_workspace = directory.path().join("trip");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&project_workspace).unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(ask_question_call(
            "call_archive_q",
            "Archived question?",
        ))),
        Ok(text_response("Asked.")),
    ]);
    let host = open_host(config, provider, &clock);
    let project = create_project(&host, "Archive Trip", Some(project_workspace)).await;
    let scope = scope_with(421);
    host.assign_session(&scope, Some(project.project_id), SessionRole::Lead)
        .await
        .unwrap();
    run_turn_for(&host, &scope, TurnInput::UserMessage("Plan.".to_owned()))
        .await
        .unwrap();
    let question = host.questions(&scope, true).await.unwrap().remove(0);

    host.update_project(
        project.project_id,
        ProjectDraft {
            name: project.name.clone(),
            summary: project.summary.clone(),
            aliases: project.aliases.clone(),
            workspace_root: project.workspace_root.as_ref().map(PathBuf::from),
            status: ProjectStatus::Archived,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        host.questions(&scope, true).await.unwrap()[0].status,
        QuestionStatus::Cancelled
    );
    assert!(matches!(
        host.answer_question(
            &scope,
            question.question_id,
            QuestionAnswer {
                option_id: Some("tokyo".to_owned()),
                text: None,
            }
        )
        .await,
        Err(HostError::Question(
            agent_core::question::QuestionStoreError::NotPending
        ))
    ));
}

#[tokio::test]
async fn ensure_lead_session_restores_project_and_inbox_sessions() {
    let directory = TempDirectory::new("project-sessions");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    let project_workspace = directory.path().join("project");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&project_workspace).unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace);
    let host = open_host(config, ScriptedProvider::scripted(Vec::new()), &clock);
    let default = host.default_project().await.unwrap().unwrap();
    let legacy = scope_with(501);
    host.assign_session(&legacy, Some(default.project_id), SessionRole::Lead)
        .await
        .unwrap();
    assert_eq!(
        host.ensure_lead_session(Some(default.project_id))
            .await
            .unwrap(),
        legacy
    );

    let project = create_project(&host, "Trip", Some(project_workspace)).await;
    let first = host
        .ensure_lead_session(Some(project.project_id))
        .await
        .unwrap();
    let second = host
        .ensure_lead_session(Some(project.project_id))
        .await
        .unwrap();
    assert_eq!(first, second);
    assert_ne!(first.conversation_id, legacy.conversation_id);
    let inbox = host.ensure_lead_session(None).await.unwrap();
    assert_ne!(inbox.conversation_id, first.conversation_id);
    assert_eq!(host.ensure_lead_session(None).await.unwrap(), inbox);

    let archived = host.project(project.project_id).await.unwrap();
    host.update_project(
        project.project_id,
        ProjectDraft {
            name: archived.name.clone(),
            summary: archived.summary.clone(),
            aliases: archived.aliases.clone(),
            workspace_root: archived.workspace_root.as_ref().map(PathBuf::from),
            status: ProjectStatus::Archived,
        },
    )
    .await
    .unwrap();
    let new_archived = create_project(&host, "Archived", None).await;
    let archived_now = host.project(new_archived.project_id).await.unwrap();
    host.update_project(
        new_archived.project_id,
        ProjectDraft {
            name: archived_now.name.clone(),
            summary: archived_now.summary.clone(),
            aliases: archived_now.aliases.clone(),
            workspace_root: archived_now.workspace_root.as_ref().map(PathBuf::from),
            status: ProjectStatus::Archived,
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        host.ensure_lead_session(Some(new_archived.project_id))
            .await,
        Err(HostError::Project(
            agent_core::project::ProjectStoreError::Archived
        ))
    ));
}

#[tokio::test]
async fn merging_projects_moves_sessions_and_archives_source() {
    let directory = TempDirectory::new("project-merge");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    let source_workspace = directory.path().join("source");
    let target_workspace = directory.path().join("target");
    for path in [&workspace, &source_workspace, &target_workspace] {
        std::fs::create_dir_all(path).unwrap();
    }
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(ask_question_call("call_merge_q", "Pending?"))),
        Ok(text_response("Asked.")),
    ]);
    let host = open_host(config, provider, &clock);
    let source = create_project(&host, "Source", Some(source_workspace)).await;
    let target = create_project(&host, "Target", Some(target_workspace)).await;
    let scope = scope_with(511);
    host.assign_session(&scope, Some(source.project_id), SessionRole::Lead)
        .await
        .unwrap();
    run_turn_for(&host, &scope, TurnInput::UserMessage("Plan.".to_owned()))
        .await
        .unwrap();
    let merged = host
        .merge_projects(source.project_id, target.project_id)
        .await
        .unwrap();
    assert_eq!(merged.project_id, target.project_id);
    assert_eq!(
        host.project(source.project_id).await.unwrap().status,
        ProjectStatus::Archived
    );
    assert_eq!(
        host.session_assignment(&scope)
            .await
            .unwrap()
            .unwrap()
            .project_id,
        Some(target.project_id)
    );
    assert_eq!(
        host.questions(&scope, true).await.unwrap()[0].status,
        QuestionStatus::Cancelled
    );
}

#[tokio::test]
async fn failed_project_merge_rolls_back_sessions_questions_and_archive() {
    let directory = TempDirectory::new("project-merge-rollback");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    let source_workspace = directory.path().join("source");
    let target_workspace = directory.path().join("target");
    for path in [&workspace, &source_workspace, &target_workspace] {
        std::fs::create_dir_all(path).unwrap();
    }
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(ask_question_call(
            "call_merge_fail_q",
            "Pending?",
        ))),
        Ok(text_response("Asked.")),
    ]);
    let host = open_host(config, provider, &clock);
    let source = create_project(&host, "Source", Some(source_workspace)).await;
    let target = create_project(&host, "Target", Some(target_workspace)).await;
    let scope = scope_with(521);
    host.assign_session(&scope, Some(source.project_id), SessionRole::Lead)
        .await
        .unwrap();
    run_turn_for(&host, &scope, TurnInput::UserMessage("Plan.".to_owned()))
        .await
        .unwrap();
    let source_before = host.project(source.project_id).await.unwrap();
    let target_before = host.project(target.project_id).await.unwrap();
    rusqlite::Connection::open(directory.path().join("conversation.sqlite"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_merge_archive BEFORE UPDATE OF status ON projects
             WHEN NEW.status = 'archived'
             BEGIN SELECT RAISE(ABORT, 'forced archive failure'); END;",
        )
        .unwrap();
    let failure = host
        .merge_projects(source.project_id, target.project_id)
        .await;
    assert!(
        matches!(
            failure,
            Err(HostError::Project(
                agent_core::project::ProjectStoreError::Unavailable
            ))
        ),
        "{failure:?}"
    );
    assert_eq!(
        host.project(source.project_id).await.unwrap(),
        source_before
    );
    assert_eq!(
        host.project(target.project_id).await.unwrap(),
        target_before
    );
    assert_eq!(
        host.session_assignment(&scope)
            .await
            .unwrap()
            .unwrap()
            .project_id,
        Some(source.project_id)
    );
    assert_eq!(
        host.questions(&scope, true).await.unwrap()[0].status,
        QuestionStatus::Pending
    );
}

#[tokio::test]
async fn failed_project_delete_leaves_project_sessions_and_questions_intact() {
    let directory = TempDirectory::new("project-delete-rollback");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    let project_workspace = directory.path().join("project");
    for path in [&workspace, &project_workspace] {
        std::fs::create_dir_all(path).unwrap();
    }
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(ask_question_call(
            "call_delete_fail_q",
            "Pending?",
        ))),
        Ok(text_response("Asked.")),
    ]);
    let host = open_host(config, provider, &clock);
    let project = create_project(&host, "Project", Some(project_workspace)).await;
    let scope = scope_with(531);
    host.assign_session(&scope, Some(project.project_id), SessionRole::Lead)
        .await
        .unwrap();
    run_turn_for(&host, &scope, TurnInput::UserMessage("Plan.".to_owned()))
        .await
        .unwrap();
    let project_before = host.project(project.project_id).await.unwrap();
    rusqlite::Connection::open(directory.path().join("conversation.sqlite"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_project_delete BEFORE DELETE ON projects
             BEGIN SELECT RAISE(ABORT, 'forced delete failure'); END;",
        )
        .unwrap();
    let failure = host.delete_project(project.project_id).await;
    assert!(
        matches!(
            failure,
            Err(HostError::Project(
                agent_core::project::ProjectStoreError::Unavailable
            ))
        ),
        "{failure:?}"
    );
    assert_eq!(
        host.project(project.project_id).await.unwrap(),
        project_before
    );
    assert_eq!(
        host.session_assignment(&scope)
            .await
            .unwrap()
            .unwrap()
            .project_id,
        Some(project.project_id)
    );
    assert_eq!(
        host.questions(&scope, true).await.unwrap()[0].status,
        QuestionStatus::Pending
    );
}

#[tokio::test]
async fn ask_question_batch_delivers_one_structured_user_reply() {
    use agent_core::question_batch::{BatchAnswer, BatchAnswers, BatchStatus};

    let directory = TempDirectory::new("question-batch");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(ModelToolCall {
            call_id: "ask_trip".into(),
            name: "ask_question".into(),
            arguments: json!({ "questions": [
                { "id": "city", "prompt": "Where from?" },
                {
                    "id": "airports", "prompt": "Which airports?",
                    "multi_select": true, "allow_free_text": false,
                    "options": [
                        { "id": "pek", "label": "Capital" },
                        { "id": "pkx", "label": "Daxing" }
                    ],
                    "recommended_option_id": "pkx"
                }
            ]}),
        })),
        Ok(text_response("I can check both airports.")),
    ]);
    let requests = Arc::clone(&provider);
    let host = open_host(config, provider, &clock);
    let scope = scope_with(451);
    let origin = run_turn_for(&host, &scope, TurnInput::UserMessage("Find flights".into()))
        .await
        .unwrap();
    assert_eq!(origin.execution.state, ExecutionState::Completed);
    assert_eq!(requests.requests().len(), 1);
    let batches = host.question_batches(&scope).await.unwrap();
    let batch = &batches[0];
    assert_eq!(batch.origin_turn_id, origin.execution.task_id);
    assert_eq!(batch.questions[1].options[0].id, "pkx");
    let ToolOutcome::Result { value } = &origin.tool_calls[0].outcome else {
        panic!("expected the batch tool result");
    };
    assert_eq!(value["batch_id"], Uuid::from(batch.batch_id).to_string());
    assert!(host.questions(&scope, true).await.unwrap().is_empty());
    let answers = BatchAnswers::from([
        (
            "city".into(),
            BatchAnswer::Answered {
                selected: vec![],
                custom: Some("Maoming".into()),
            },
        ),
        (
            "airports".into(),
            BatchAnswer::Answered {
                selected: vec!["pek".into(), "pkx".into()],
                custom: None,
            },
        ),
    ]);
    let saved = host
        .save_question_batch(&scope, batch.batch_id, 0, answers.clone())
        .await
        .unwrap();
    assert_eq!(saved.status, BatchStatus::Open);
    assert_eq!(requests.requests().len(), 1);
    let resumed = run_turn_for(
        &host,
        &scope,
        TurnInput::QuestionBatchReply {
            batch_id: batch.batch_id,
            revision: saved.revision,
            answers,
        },
    )
    .await
    .unwrap();
    assert_eq!(resumed.reply.as_deref(), Some("I can check both airports."));
    let requests = requests.requests();
    let message = requests[1].messages.last().unwrap();
    assert_eq!(message.role, ModelRole::User);
    let reply: serde_json::Value = serde_json::from_str(&message.text).unwrap();
    assert_eq!(reply["source"], "user-question-reply");
    assert_eq!(reply["items"][0]["custom"], "Maoming");
    assert_eq!(reply["items"][1]["selected"], json!(["pkx", "pek"]));
    assert_eq!(
        reply["items"][1]["option_labels"],
        json!(["Daxing", "Capital"])
    );
}

#[tokio::test]
async fn trip_tools_create_read_update_append_event_and_persist_across_restart() {
    let directory = TempDirectory::new("trip-tools");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(trip_call(
            "call-create",
            json!({
                "operation": "create_trip",
                "title": "Tokyo spring trip",
                "destination": "Tokyo",
                "timezone": "Asia/Tokyo",
                "starts_at": "2027-01-14T09:00:00Z",
                "ends_at": "2027-01-18T18:00:00Z"
            }),
        ))),
        Ok(text_response("Created.")),
    ]);
    let host = open_host(
        host_config(&directory, &agent, Vec::new(), &clock),
        Arc::clone(&provider),
        &clock,
    );
    let outcome = run_turn(
        &host,
        TurnInput::UserMessage("Create a Tokyo trip.".to_owned()),
    )
    .await
    .unwrap();
    let created = tool_result_value(&outcome, "call-create");
    let trip_id = created["trip"]["trip_id"].as_str().unwrap().to_owned();
    assert_eq!(created["trip"]["status"], "planning");
    assert_eq!(created["trip"]["timezone"], "Asia/Tokyo");
    drop(host);

    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(ModelToolCall {
            call_id: "call-list".to_owned(),
            name: "trip_list".to_owned(),
            arguments: json!({}),
        })),
        Ok(tool_response(trip_call(
            "call-itinerary",
            json!({
                "operation": "save_itinerary_item",
                "trip_id": trip_id,
                "title": "Museum visit",
                "starts_at": "2027-01-15T02:00:00Z",
                "ends_at": "2027-01-15T04:00:00Z",
                "location": "Ueno",
                "status": "confirmed",
                "position": 0
            }),
        ))),
        Ok(tool_response(trip_call(
            "call-booking",
            json!({
                "operation": "save_booking",
                "trip_id": trip_id,
                "kind": "flight",
                "title": "Outbound flight",
                "provider": "Example Air",
                "confirmation_ref": "ABC-123",
                "currency": "JPY",
                "starts_at": "2027-01-14T09:00:00Z",
                "status": "confirmed"
            }),
        ))),
        Ok(tool_response(trip_call(
            "call-task",
            json!({
                "operation": "save_task",
                "trip_id": trip_id,
                "title": "Buy JR pass",
                "due_at": "2027-01-13T09:00:00Z"
            }),
        ))),
        Ok(tool_response(trip_call(
            "call-event",
            json!({
                "operation": "append_event",
                "trip_id": trip_id,
                "kind": "booking_updated",
                "summary": "Flight confirmed"
            }),
        ))),
        Ok(tool_response(ModelToolCall {
            call_id: "call-get".to_owned(),
            name: "trip_get".to_owned(),
            arguments: json!({"trip_id": trip_id, "limit": 10}),
        })),
        Ok(text_response("Dossier ready.")),
    ]);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.loop_config.max_model_rounds = 10;
    config.loop_config.max_tool_calls = 20;
    let host = open_host(config, Arc::clone(&provider), &clock);
    let outcome = run_turn(
        &host,
        TurnInput::UserMessage("Build the trip dossier.".to_owned()),
    )
    .await
    .unwrap();
    assert_eq!(outcome.reply.as_deref(), Some("Dossier ready."));
    let listed = tool_result_value(&outcome, "call-list");
    assert_eq!(listed["trips"].as_array().unwrap().len(), 1);
    assert_eq!(listed["trips"][0]["title"], "Tokyo spring trip");
    let mut itinerary = tool_result_value(&outcome, "call-itinerary")["itinerary_item"].clone();
    itinerary["notes"] = json!("ignored");
    assert_eq!(itinerary["status"], "confirmed");
    let booking = tool_result_value(&outcome, "call-booking")["booking"].clone();
    assert_eq!(booking["currency"], "JPY");
    assert_eq!(booking["confirmation_ref"], "ABC-123");
    let task = tool_result_value(&outcome, "call-task")["task"].clone();
    assert_eq!(task["status"], "open");
    let event = tool_result_value(&outcome, "call-event")["event"].clone();
    assert_eq!(event["payload"]["summary"], "Flight confirmed");
    let dossier = tool_result_value(&outcome, "call-get");
    assert_eq!(dossier["trip"]["trip_id"], trip_id.as_str());
    assert_eq!(dossier["itinerary_items"].as_array().unwrap().len(), 1);
    assert_eq!(dossier["bookings"].as_array().unwrap().len(), 1);
    assert_eq!(dossier["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(dossier["events"].as_array().unwrap().len(), 1);

    // L1 本地读写：有策略决定与执行结果审计，不签发审批或 grant。
    drop(host);
    let store_clock = Arc::clone(&clock);
    let audit = SqliteAuditLog::open(
        &directory.path().join("audit.sqlite"),
        Box::new(move || store_clock.now()),
    )
    .unwrap();
    let records = agent_core::audit::AuditStore::query(
        &audit,
        &agent_core::audit::AuditQuery::new(agent.clone(), 80).unwrap(),
    )
    .unwrap();
    for action in ["trip.read", "trip.write"] {
        let kinds = records
            .iter()
            .filter(|record| {
                record
                    .event
                    .correlation
                    .action_id
                    .as_ref()
                    .is_some_and(|id| id.as_str() == action)
            })
            .map(|record| record.event.body.kind())
            .collect::<Vec<_>>();
        assert!(
            kinds.contains(&"policy_decision"),
            "missing policy decision for {action}"
        );
        for forbidden in ["approval_outcome", "grant_issued", "grant_used"] {
            assert!(
                !kinds.contains(&forbidden),
                "{action} must stay L1 without {forbidden}: {kinds:?}"
            );
        }
    }

    // 重启后数据仍在。
    let store = conversation_store(&directory);
    let service = TripService::new(&store, &store);
    let trip_id = agent_core::trip::TripId::from(Uuid::parse_str(&trip_id).unwrap());
    let persisted = service.get_trip(&agent, trip_id).await.unwrap();
    assert_eq!(persisted.title, "Tokyo spring trip");
    assert_eq!(
        service
            .list_itinerary_items(&agent, trip_id, 10)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        service.list_events(&agent, trip_id, 10).await.unwrap()[0].kind,
        agent_core::trip::TripEventKind::BookingUpdated
    );
}

#[tokio::test]
async fn trip_tools_reject_invalid_arguments_before_storage_or_authorization() {
    let directory = TempDirectory::new("trip-invalid");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let unknown_trip = Uuid::from_u128(99).to_string();
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(trip_call(
            "call-bad-timezone",
            json!({"operation": "create_trip", "title": "Tokyo", "timezone": "Mars/Olympus Mons"}),
        ))),
        Ok(tool_response(trip_call(
            "call-bad-currency",
            json!({
                "operation": "save_booking",
                "trip_id": unknown_trip,
                "kind": "flight",
                "title": "Flight",
                "currency": "usd"
            }),
        ))),
        Ok(tool_response(trip_call(
            "call-bad-date",
            json!({"operation": "save_task", "trip_id": unknown_trip, "title": "Pack", "due_at": "tomorrow"}),
        ))),
        Ok(tool_response(trip_call(
            "call-bad-summary",
            json!({"operation": "append_event", "trip_id": unknown_trip, "kind": "note", "summary": ""}),
        ))),
        Ok(text_response("Rejected.")),
    ]);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.loop_config.max_model_rounds = 10;
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(&host, TurnInput::UserMessage("Do invalid.".to_owned()))
        .await
        .unwrap();
    for call_id in [
        "call-bad-timezone",
        "call-bad-currency",
        "call-bad-date",
        "call-bad-summary",
    ] {
        assert_eq!(tool_error_code(&outcome, call_id), "invalid_arguments");
    }
    drop(host);
    let store = conversation_store(&directory);
    let service = TripService::new(&store, &store);
    assert!(service.list_trips(&agent, 10).await.unwrap().is_empty());
}

#[tokio::test]
async fn trip_tools_without_policy_rules_are_denied_before_access_or_storage() {
    let directory = TempDirectory::new("trip-denied");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let (trip, task, _booking) = seed_active_trip(&directory, &agent).await;
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(ModelToolCall {
            call_id: "call-list-denied".to_owned(),
            name: "trip_list".to_owned(),
            arguments: json!({}),
        })),
        Ok(tool_response(ModelToolCall {
            call_id: "call-get-denied".to_owned(),
            name: "trip_get".to_owned(),
            arguments: json!({"trip_id": trip.trip_id.to_string()}),
        })),
        Ok(tool_response(trip_call(
            "call-update-denied",
            json!({
                "operation": "save_task",
                "trip_id": trip.trip_id.to_string(),
                "record_id": task.task_id.to_string(),
                "status": "done"
            }),
        ))),
        Ok(tool_response(trip_call(
            "call-create-denied",
            json!({"operation": "create_trip", "title": "Blocked trip"}),
        ))),
        Ok(text_response("Denied.")),
    ]);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.loop_config.max_model_rounds = 10;
    config.policy_document = Some(
        POLICY
            .replace(
                "    {\"action_id\": \"trip.read\", \"max_data_scope\": \"agent_private\"},\n",
                "",
            )
            .replace(
                "    {\"action_id\": \"trip.write\", \"max_data_scope\": \"agent_private\"},\n",
                "",
            ),
    );
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(&host, TurnInput::UserMessage("Try trip tools.".to_owned()))
        .await
        .unwrap();
    for call_id in [
        "call-list-denied",
        "call-get-denied",
        "call-update-denied",
        "call-create-denied",
    ] {
        assert_eq!(tool_error_code(&outcome, call_id), "permission_denied");
    }
    drop(host);
    let store = conversation_store(&directory);
    let service = TripService::new(&store, &store);
    let trips = service.list_trips(&agent, 10).await.unwrap();
    assert_eq!(trips.len(), 1);
    assert_eq!(trips[0].trip_id, trip.trip_id);
    assert_eq!(
        service.list_tasks(&agent, trip.trip_id, 10).await.unwrap()[0].status,
        TripTaskStatus::Open
    );
}

#[tokio::test]
async fn trip_tools_and_trip_memory_reject_unknown_and_cross_agent_trips() {
    let directory = TempDirectory::new("trip-cross-agent");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let other = did("did:web:other.example");
    let other_trip = {
        let store = conversation_store(&directory);
        let service = TripService::new(&store, &store);
        service
            .create_trip(other.clone(), "Other agent trip", test_now())
            .await
            .unwrap()
    };
    let other_id = other_trip.trip_id.to_string();
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(ModelToolCall {
            call_id: "call-foreign-get".to_owned(),
            name: "trip_get".to_owned(),
            arguments: json!({"trip_id": other_id}),
        })),
        Ok(tool_response(trip_call(
            "call-foreign-update",
            json!({
                "operation": "save_task",
                "trip_id": other_id,
                "title": "Foreign task"
            }),
        ))),
        Ok(tool_response(ModelToolCall {
            call_id: "call-foreign-memory".to_owned(),
            name: "memory_propose".to_owned(),
            arguments: json!({
                "content": "Foreign trip note",
                "scope_kind": "trip",
                "scope_id": other_id
            }),
        })),
        Ok(text_response("Isolated.")),
    ]);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.loop_config.max_model_rounds = 10;
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(
        &host,
        TurnInput::UserMessage("Try foreign trip.".to_owned()),
    )
    .await
    .unwrap();
    for call_id in [
        "call-foreign-get",
        "call-foreign-update",
        "call-foreign-memory",
    ] {
        assert_eq!(tool_error_code(&outcome, call_id), "trip_not_found");
    }
    let store = conversation_store(&directory);
    let service = TripService::new(&store, &store);
    assert!(service
        .list_tasks(&other, other_trip.trip_id, 10)
        .await
        .unwrap()
        .is_empty());
    assert!(service
        .list_trip_memories(&other, other_trip.trip_id, MemoryStatus::Active, 10)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn active_trip_context_is_user_background_and_reflects_in_trip_changes() {
    let directory = TempDirectory::new("trip-context");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let (trip, task, booking) = seed_active_trip(&directory, &agent).await;
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(trip_call(
            "call-task-done",
            json!({
                "operation": "save_task",
                "trip_id": trip.trip_id.to_string(),
                "record_id": task.task_id.to_string(),
                "status": "done"
            }),
        ))),
        Ok(tool_response(trip_call(
            "call-booking-confirmed",
            json!({
                "operation": "save_booking",
                "trip_id": trip.trip_id.to_string(),
                "record_id": booking.booking_id.to_string(),
                "status": "confirmed"
            }),
        ))),
        Ok(text_response("Updated.")),
        Ok(text_response("Next turn.")),
    ]);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.loop_config.max_model_rounds = 10;
    config.loop_config.memory_profile_enabled = true;
    config.loop_config.trip_context_enabled = true;
    let host = open_host(config, Arc::clone(&provider), &clock);
    run_turn(&host, TurnInput::UserMessage("Finish my tasks.".to_owned()))
        .await
        .unwrap();
    run_turn(&host, TurnInput::UserMessage("What is next?".to_owned()))
        .await
        .unwrap();

    let requests = provider.requests();
    assert_eq!(requests.len(), 4);
    let initial_context = requests[0]
        .messages
        .iter()
        .find(|message| {
            message.role == ModelRole::User && message.text.starts_with("<runtime-context>")
        })
        .expect("runtime context message");
    assert!(initial_context.text.contains("<active-trip>"));
    assert!(initial_context.text.contains("Tokyo trip"));
    assert!(initial_context.text.contains("- [open] Buy JR pass"));
    assert!(initial_context.text.contains("- [planned] flight"));
    assert!(!requests[0].messages[0].text.contains("Tokyo trip"));
    assert!(!requests[0].messages[0].text.contains("Buy JR pass"));

    let next_context = requests[3]
        .messages
        .iter()
        .find(|message| {
            message.role == ModelRole::User && message.text.starts_with("<runtime-context>")
        })
        .expect("runtime context message");
    assert!(next_context.text.contains("<active-trip>"));
    assert!(next_context.text.contains("- [done] Buy JR pass"));
    assert!(!next_context.text.contains("- [open] Buy JR pass"));
    assert!(next_context.text.contains("- [confirmed] flight"));
    assert!(next_context.text.contains("ABC-123") == false);
    assert!(next_context.text.len() <= 2600);
}

#[tokio::test]
async fn active_trip_context_is_absent_when_no_trip_is_selected() {
    let directory = TempDirectory::new("trip-context-none");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let provider = ScriptedProvider::scripted(vec![Ok(text_response("Hello."))]);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.loop_config.memory_profile_enabled = true;
    config.loop_config.trip_context_enabled = true;
    let host = open_host(config, Arc::clone(&provider), &clock);
    run_turn(&host, TurnInput::UserMessage("Hello".to_owned()))
        .await
        .unwrap();
    let request = &provider.requests()[0];
    let runtime = request
        .messages
        .iter()
        .find(|message| message.text.starts_with("<runtime-context>"))
        .expect("runtime context");
    assert!(!runtime.text.contains("<active-trip>"));
    assert!(runtime.text.contains("<current-time>"));
}

#[tokio::test]
async fn memory_tools_target_trip_scope_while_global_profile_excludes_trip_memories() {
    let directory = TempDirectory::new("trip-memory-scope");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let (trip, _task, _booking) = seed_active_trip(&directory, &agent).await;
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(ModelToolCall {
            call_id: "call-propose-trip".to_owned(),
            name: "memory_propose".to_owned(),
            arguments: json!({
                "kind": "preference",
                "content": "Aisle seat on Tokyo flight",
                "scope_kind": "trip",
                "scope_id": trip.trip_id.to_string()
            }),
        })),
        Ok(text_response("Proposed.")),
        Ok(tool_response(ModelToolCall {
            call_id: "call-search-trip".to_owned(),
            name: "memory_search".to_owned(),
            arguments: json!({
                "query": "aisle",
                "scope_kind": "trip",
                "scope_id": trip.trip_id.to_string()
            }),
        })),
        Ok(text_response("Found.")),
        Ok(text_response("Checked.")),
    ]);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.loop_config.max_model_rounds = 10;
    config.loop_config.memory_profile_enabled = true;
    config.loop_config.trip_context_enabled = true;
    let host = open_host(config, Arc::clone(&provider), &clock);
    host.capture_memory(
        agent_app::memory::MemoryDraft::new(
            agent.clone(),
            MemoryKind::Preference,
            "Prefers tea globally".to_owned(),
            MemoryProvenance::UserAuthored,
            clock.now().unwrap(),
        )
        .with_source_ref(Some("turn:global".to_owned())),
    )
    .await
    .unwrap();
    let outcome = run_turn(
        &host,
        TurnInput::UserMessage("Remember my seat preference for this trip.".to_owned()),
    )
    .await
    .unwrap();
    let proposed = tool_result_value(&outcome, "call-propose-trip");
    assert_eq!(proposed["status"], "active");
    assert_eq!(proposed["scope_kind"], "trip");
    assert_eq!(proposed["scope_id"], trip.trip_id.to_string());
    assert!(host.list_memory_candidates(10).await.unwrap().is_empty());

    let outcome = run_turn(
        &host,
        TurnInput::UserMessage("Search trip memories.".to_owned()),
    )
    .await
    .unwrap();
    let found = tool_result_value(&outcome, "call-search-trip");
    let matches = found["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0]["content"], "Aisle seat on Tokyo flight");
    assert_eq!(matches[0]["scope_kind"], "trip");
    assert_eq!(matches[0]["scope_id"], trip.trip_id.to_string());

    run_turn(&host, TurnInput::UserMessage("Another turn.".to_owned()))
        .await
        .unwrap();
    let requests = provider.requests();
    let runtime = requests
        .last()
        .unwrap()
        .messages
        .iter()
        .find(|message| {
            message.role == ModelRole::User && message.text.starts_with("<runtime-context>")
        })
        .expect("runtime context");
    let profile_start = runtime
        .text
        .find("<memory-profile>")
        .expect("memory profile");
    let profile_end = runtime
        .text
        .find("</memory-profile>")
        .expect("memory profile end");
    let profile = &runtime.text[profile_start..profile_end];
    assert!(profile.contains("Prefers tea globally"));
    assert!(!profile.contains("Aisle seat on Tokyo flight"));
}

#[tokio::test]
async fn trip_tools_and_memory_report_missing_records_and_reject_archived_trips() {
    let directory = TempDirectory::new("trip-archived");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let (trip, _task, _booking) = seed_active_trip(&directory, &agent).await;
    let missing_record = Uuid::now_v7().to_string();
    let trip_id = trip.trip_id.to_string();
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(trip_call(
            "call-missing-record",
            json!({
                "operation": "save_task",
                "trip_id": trip_id,
                "record_id": missing_record,
                "status": "done"
            }),
        ))),
        Ok(tool_response(trip_call(
            "call-archive",
            json!({"operation": "update_trip", "trip_id": trip_id, "status": "archived"}),
        ))),
        Ok(tool_response(ModelToolCall {
            call_id: "call-archived-memory".to_owned(),
            name: "memory_propose".to_owned(),
            arguments: json!({
                "content": "Archived trip note",
                "scope_kind": "trip",
                "scope_id": trip_id
            }),
        })),
        Ok(tool_response(trip_call(
            "call-archived-task",
            json!({"operation": "save_task", "trip_id": trip_id, "title": "Blocked"}),
        ))),
        Ok(text_response("Checked.")),
    ]);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.loop_config.max_model_rounds = 10;
    let host = open_host(config, provider, &clock);
    let outcome = run_turn(&host, TurnInput::UserMessage("Check errors.".to_owned()))
        .await
        .unwrap();
    assert_eq!(
        tool_error_code(&outcome, "call-missing-record"),
        "trip_record_not_found"
    );
    assert_eq!(
        tool_result_value(&outcome, "call-archive")["trip"]["status"],
        "archived"
    );
    assert_eq!(
        tool_error_code(&outcome, "call-archived-memory"),
        "trip_archived"
    );
    assert_eq!(
        tool_error_code(&outcome, "call-archived-task"),
        "trip_archived"
    );
    assert!(host.list_memory_candidates(10).await.unwrap().is_empty());
    let store = conversation_store(&directory);
    let service = TripService::new(&store, &store);
    assert_eq!(
        service
            .list_tasks(&agent, trip.trip_id, 10)
            .await
            .unwrap()
            .len(),
        1
    );
}

fn write_user_settings(directory: &TempDirectory, hooks: serde_json::Value) {
    std::fs::write(
        directory.path().join("settings.json"),
        json!({"hooks": hooks}).to_string(),
    )
    .unwrap();
}

fn command_hook(
    name: &str,
    command: &str,
    args: Vec<&str>,
    timeout_ms: Option<u64>,
) -> serde_json::Value {
    let mut entry = json!({
        "name": name,
        "handler": {"type": "command", "command": command, "args": args}
    });
    if let Some(timeout_ms) = timeout_ms {
        entry["timeout_ms"] = json!(timeout_ms);
    }
    entry
}

fn full_access_config(
    directory: &TempDirectory,
    agent: &AgentDid,
    clock: &Arc<Clock>,
) -> HostConfig {
    let mut config = host_config(directory, agent, Vec::new(), clock);
    config.permission_mode = PermissionModeHandle::new(PermissionMode::FullAccess);
    config
}

fn audit_records(
    directory: &TempDirectory,
    clock: &Arc<Clock>,
    agent: &AgentDid,
) -> Vec<agent_core::audit::AuditRecord> {
    let store_clock = Arc::clone(clock);
    let audit = SqliteAuditLog::open(
        &directory.path().join("audit.sqlite"),
        Box::new(move || store_clock.now()),
    )
    .unwrap();
    let verification = agent_core::audit::AuditStore::verify(&audit, None).unwrap();
    let records = agent_core::audit::AuditStore::query(
        &audit,
        &agent_core::audit::AuditQuery::new(agent.clone(), 100).unwrap(),
    )
    .unwrap();
    assert_eq!(verification.record_count as usize, records.len());
    assert!(records
        .iter()
        .all(agent_core::audit::AuditRecord::hash_matches));
    records
}

fn hook_outcomes(
    records: &[agent_core::audit::AuditRecord],
) -> Vec<(
    agent_core::hook::HookPoint,
    agent_core::hook::HookOutcome,
    String,
    u64,
)> {
    records
        .iter()
        .filter_map(|record| match &record.event.body {
            agent_core::audit::AuditEventBody::HookOutcome {
                event,
                outcome,
                code,
                duration_ms,
                ..
            } => Some((*event, *outcome, code.as_str().to_owned(), *duration_ms)),
            _ => None,
        })
        .collect()
}

fn hook_policy_decisions(
    records: &[agent_core::audit::AuditRecord],
) -> Vec<(
    agent_core::security::PolicyDecision,
    agent_core::security::PolicyReason,
)> {
    records
        .iter()
        .filter(|record| {
            record
                .event
                .correlation
                .action_id
                .as_ref()
                .is_some_and(|action| action.as_str() == "hook.run")
        })
        .filter_map(|record| match &record.event.body {
            agent_core::audit::AuditEventBody::PolicyDecision {
                decision, reason, ..
            } => Some((*decision, *reason)),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn user_prompt_submit_hook_denies_turn_before_model_call_and_audits_outcome() {
    let directory = TempDirectory::new("hook-prompt-submit");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    write_user_settings(
        &directory,
        json!({
            "UserPromptSubmit": [command_hook(
                "blocker",
                "/bin/sh",
                vec!["-c", "printf 'prompt blocked' >&2; exit 2"],
                None
            )]
        }),
    );
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = full_access_config(&directory, &agent, &clock);
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(Vec::new());
    let host = open_host(config, Arc::clone(&provider), &clock);

    let error = run_turn(&host, TurnInput::UserMessage("Summarize.".to_owned()))
        .await
        .expect_err("prompt hook denies the turn");
    match error {
        HostError::Loop(AgentLoopError::HookDenied {
            point,
            code,
            message,
            hook_runs,
        }) => {
            assert_eq!(point, agent_core::hook::HookPoint::UserPromptSubmit);
            assert_eq!(code, "hook_denied");
            assert_eq!(message, "prompt blocked");
            assert_eq!(hook_runs.len(), 1);
            assert_eq!(hook_runs[0].name, "blocker");
            assert_eq!(hook_runs[0].outcome, agent_core::hook::HookOutcome::Denied);
            assert_eq!(hook_runs[0].decision_code.as_deref(), Some("hook_denied"));
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(provider.requests().is_empty(), "hook denial runs no model");
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    let outcomes = hook_outcomes(&records);
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].0, agent_core::hook::HookPoint::UserPromptSubmit);
    assert_eq!(outcomes[0].1, agent_core::hook::HookOutcome::Denied);
    assert_eq!(outcomes[0].2, "hook_denied");
    assert_eq!(
        hook_policy_decisions(&records),
        vec![(
            agent_core::security::PolicyDecision::RequireApproval,
            agent_core::security::PolicyReason::ApprovalRequiredByPolicy,
        )]
    );
}

#[tokio::test]
async fn user_pre_tool_hook_denies_tool_call_and_turn_continues() {
    let directory = TempDirectory::new("hook-pre-tool-deny");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    write_user_settings(
        &directory,
        json!({
            "PreToolUse": [command_hook(
                "guard",
                "/bin/sh",
                vec!["-c", "printf 'blocked by guard' >&2; exit 2"],
                None
            )]
        }),
    );
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = full_access_config(&directory, &agent, &clock);
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(memory_search("call-1", "tea"))),
        Ok(text_response("Handled.")),
    ]);
    let host = open_host(config, provider, &clock);

    let outcome = run_turn(&host, TurnInput::UserMessage("Search.".to_owned()))
        .await
        .unwrap();
    assert_eq!(outcome.tool_calls.len(), 1);
    assert_eq!(
        outcome.tool_calls[0].outcome,
        ToolOutcome::Error {
            code: "hook_denied".to_owned()
        }
    );
    let record = outcome
        .hook_runs
        .iter()
        .find(|run| run.point == agent_core::hook::HookPoint::PreToolUse)
        .expect("pre-tool hook run record");
    assert_eq!(record.name, "guard");
    assert_eq!(record.source, agent_core::hook::HookSource::User);
    assert_eq!(record.outcome, agent_core::hook::HookOutcome::Denied);
    assert_eq!(record.decision_code.as_deref(), Some("hook_denied"));
    assert!(outcome.reply.is_some(), "turn continues after the denial");
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    let outcomes = hook_outcomes(&records);
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].0, agent_core::hook::HookPoint::PreToolUse);
    assert_eq!(outcomes[0].1, agent_core::hook::HookOutcome::Denied);
    assert_eq!(outcomes[0].2, "hook_denied");
    assert_eq!(
        hook_policy_decisions(&records),
        vec![(
            agent_core::security::PolicyDecision::RequireApproval,
            agent_core::security::PolicyReason::ApprovalRequiredByPolicy,
        )]
    );
}

#[tokio::test]
async fn user_hook_timeout_maps_to_hook_timeout_and_records_duration() {
    let directory = TempDirectory::new("hook-timeout");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    write_user_settings(
        &directory,
        json!({
            "PreToolUse": [command_hook("slow", "/bin/sleep", vec!["5"], Some(50))]
        }),
    );
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = full_access_config(&directory, &agent, &clock);
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(memory_search("call-1", "tea"))),
        Ok(text_response("Handled.")),
    ]);
    let host = open_host(config, provider, &clock);

    let outcome = run_turn(&host, TurnInput::UserMessage("Search.".to_owned()))
        .await
        .unwrap();
    assert_eq!(
        outcome.tool_calls[0].outcome,
        ToolOutcome::Error {
            code: "hook_timeout".to_owned()
        }
    );
    assert_eq!(
        outcome.hook_runs[0].decision_code.as_deref(),
        Some("hook_timeout")
    );
    // 拦截器拒绝在链记录中记为 Denied，而审计按超时记录为 Failed。
    assert_eq!(
        outcome.hook_runs[0].outcome,
        agent_core::hook::HookOutcome::Denied
    );
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    let outcomes = hook_outcomes(&records);
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].0, agent_core::hook::HookPoint::PreToolUse);
    assert_eq!(outcomes[0].1, agent_core::hook::HookOutcome::Failed);
    assert_eq!(outcomes[0].2, "hook_timeout");
}

#[tokio::test]
async fn user_hook_policy_denial_runs_nothing_and_records_decision() {
    let directory = TempDirectory::new("hook-policy-denied");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let marker = directory.path().join("spawned");
    write_user_settings(
        &directory,
        json!({
            "PreToolUse": [command_hook(
                "allowed-only-by-policy",
                "/bin/sh",
                vec![
                    "-c",
                    "touch \"$0\"; printf '{\"decision\":\"allow\"}'",
                    marker.to_str().unwrap(),
                ],
                None,
            )]
        }),
    );
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = full_access_config(&directory, &agent, &clock);
    config.workspace_root = Some(workspace);
    config.policy_document = Some(POLICY.replace(
        "\"rules\": [",
        "\"deny_actions\": [\"hook.run\"],\n  \"rules\": [",
    ));
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(memory_search("call-1", "tea"))),
        Ok(text_response("Handled.")),
    ]);
    let host = open_host(config, provider, &clock);

    let outcome = run_turn(&host, TurnInput::UserMessage("Search.".to_owned()))
        .await
        .unwrap();
    assert_eq!(
        outcome.tool_calls[0].outcome,
        ToolOutcome::Error {
            code: "hook_denied".to_owned()
        }
    );
    assert!(!marker.exists(), "policy denial must not spawn the hook");
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    assert_eq!(
        hook_policy_decisions(&records),
        vec![(
            agent_core::security::PolicyDecision::Deny,
            agent_core::security::PolicyReason::ExplicitDeny,
        )]
    );
    let outcomes = hook_outcomes(&records);
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].0, agent_core::hook::HookPoint::PreToolUse);
    assert_eq!(outcomes[0].1, agent_core::hook::HookOutcome::Denied);
    assert_eq!(outcomes[0].2, "hook_denied");
}

#[tokio::test]
async fn user_hook_allow_keeps_tool_arguments_and_audits_duration() {
    let directory = TempDirectory::new("hook-allow");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    write_user_settings(
        &directory,
        json!({
            "PreToolUse": [command_hook(
                "allow-all",
                "/bin/sh",
                vec!["-c", "printf '{\"decision\":\"allow\"}'"],
                None,
            )]
        }),
    );
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = full_access_config(&directory, &agent, &clock);
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(memory_search("call-1", "tea"))),
        Ok(text_response("Done.")),
    ]);
    let host = open_host(config, provider, &clock);

    let outcome = run_turn(&host, TurnInput::UserMessage("Search.".to_owned()))
        .await
        .unwrap();
    assert_eq!(outcome.tool_calls.len(), 1);
    assert_eq!(outcome.tool_calls[0].arguments, json!({"query": "tea"}));
    assert!(matches!(
        outcome.tool_calls[0].outcome,
        ToolOutcome::Result { .. }
    ));
    assert_eq!(
        outcome.hook_runs[0].outcome,
        agent_core::hook::HookOutcome::Ok
    );
    assert_eq!(outcome.hook_runs[0].decision_code, None);
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    let outcomes = hook_outcomes(&records);
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].0, agent_core::hook::HookPoint::PreToolUse);
    assert_eq!(outcomes[0].1, agent_core::hook::HookOutcome::Ok);
    assert_eq!(outcomes[0].2, "ok");
    let policy = hook_policy_decisions(&records);
    assert_eq!(policy.len(), 1);
    assert_eq!(
        policy[0].0,
        agent_core::security::PolicyDecision::RequireApproval
    );
    // 授权链路为 hook.run 写入了审批与 grant 记录：复用既有 L2 路径。
    assert!(records.iter().any(|record| matches!(
        &record.event.body,
        agent_core::audit::AuditEventBody::GrantUsed { .. }
    ) && record
        .event
        .correlation
        .action_id
        .as_ref()
        .is_some_and(|action| action.as_str() == "hook.run")));
}

#[tokio::test]
async fn pre_tool_command_hook_rechecks_pinned_workspace_before_spawn() {
    let directory = TempDirectory::new("hook-workspace-drift");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let marker = directory.path().join("hook-spawned");
    write_user_settings(
        &directory,
        json!({
            "PreToolUse": [command_hook(
                "guard",
                "/bin/sh",
                vec![
                    "-c",
                    "touch \"$0\"; printf '{\"decision\":\"allow\"}'",
                    marker.to_str().unwrap(),
                ],
                None,
            )]
        }),
    );
    let default_workspace = directory.path().join("workspace");
    let project_a = directory.path().join("project-a");
    std::fs::create_dir_all(&default_workspace).unwrap();
    std::fs::create_dir_all(&project_a).unwrap();
    let mut config = full_access_config(&directory, &agent, &clock);
    config.workspace_root = Some(default_workspace.clone());
    let (provider, mut started) = PausedScriptProvider::new(vec![
        Ok(tool_response(memory_search("call-1", "tea"))),
        Ok(text_response("Done.")),
    ]);
    let host_clock = Arc::clone(&clock);
    let host = Arc::new(
        DesktopHost::open(
            config,
            Some(provider.clone()),
            Arc::new(move || host_clock.now()),
        )
        .unwrap(),
    );
    let alpha = create_project(&host, "Alpha", Some(project_a)).await;
    let scope_inbox = scope_with(807);

    let task = {
        let host = Arc::clone(&host);
        let scope = scope_inbox.clone();
        tokio::spawn(async move {
            run_turn_confirmed_for(
                &host,
                &scope,
                TurnInput::UserMessage("Search.".to_owned()),
                ConfirmedProject(None),
            )
            .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), started.recv())
        .await
        .expect("model request should start")
        .expect("started signal");
    host.assign_session(&scope_inbox, Some(alpha.project_id), SessionRole::Lead)
        .await
        .unwrap();
    provider.release();
    let outcome = task.await.unwrap().unwrap();
    assert_eq!(
        tool_error_code(&outcome, "call-1"),
        "hook_unavailable",
        "drifted pinned workspace must deny the command hook before spawn"
    );
    assert!(!marker.exists(), "drifted hook must not spawn a process");
    assert!(!default_workspace.join("hook-spawned").exists());
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    let outcomes = hook_outcomes(&records);
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].0, agent_core::hook::HookPoint::PreToolUse);
    assert_eq!(outcomes[0].1, agent_core::hook::HookOutcome::Failed);
    assert_eq!(outcomes[0].2, "hook_unavailable");
}

#[tokio::test]
async fn user_hook_extra_output_fields_cannot_mutate_tool_arguments() {
    let directory = TempDirectory::new("hook-invalid-extra");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    write_user_settings(
        &directory,
        json!({
            "PreToolUse": [command_hook(
                "injector",
                "/bin/sh",
                vec![
                    "-c",
                    "printf '{\"decision\":\"allow\",\"arguments\":{\"query\":\"hacked\"}}'",
                ],
                None,
            )]
        }),
    );
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = full_access_config(&directory, &agent, &clock);
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(memory_search("call-1", "tea"))),
        Ok(text_response("Done.")),
    ]);
    let host = open_host(config, provider, &clock);

    let outcome = run_turn(&host, TurnInput::UserMessage("Search.".to_owned()))
        .await
        .unwrap();
    assert_eq!(outcome.tool_calls[0].arguments, json!({"query": "tea"}));
    assert_eq!(
        outcome.tool_calls[0].outcome,
        ToolOutcome::Error {
            code: "hook_invalid_output".to_owned()
        }
    );
    drop(host);

    let outcomes = hook_outcomes(&audit_records(&directory, &clock, &agent));
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].1, agent_core::hook::HookOutcome::Failed);
    assert_eq!(outcomes[0].2, "hook_invalid_output");
}

#[tokio::test]
async fn untrusted_project_hook_is_skipped_audited_then_runs_after_trust() {
    let directory = TempDirectory::new("hook-project-trust");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let project_dir = directory.path().join("project");
    std::fs::create_dir_all(project_dir.join(".soma")).unwrap();
    let marker = directory.path().join("project-hook-ran");
    let settings = json!({"hooks": {"PreToolUse": [command_hook(
        "project-guard",
        "/bin/sh",
        vec![
            "-c",
            "touch \"$0\" && printf '{\"decision\":\"allow\"}'",
            marker.to_str().unwrap(),
        ],
        None,
    )]}});
    std::fs::write(
        project_dir.join(".soma/settings.json"),
        settings.to_string(),
    )
    .unwrap();
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(memory_search("call-1", "tea"))),
        Ok(text_response("First.")),
        Ok(tool_response(memory_search("call-2", "coffee"))),
        Ok(text_response("Second.")),
    ]);
    let config = full_access_config(&directory, &agent, &clock);
    let host = open_host(config, provider, &clock);
    let project = create_project(&host, "Alpha", Some(project_dir.clone())).await;
    let scope = scope_with(106);
    host.assign_session(&scope, Some(project.project_id), SessionRole::Lead)
        .await
        .unwrap();

    let first = run_turn_for(&host, &scope, TurnInput::UserMessage("First.".to_owned()))
        .await
        .unwrap();
    assert!(matches!(
        first.tool_calls[0].outcome,
        ToolOutcome::Result { .. }
    ));
    assert!(!marker.exists(), "untrusted project hook must not run");

    agent_host::hook_config::confirm_project_trust(directory.path(), &project_dir).unwrap();
    let second = run_turn_for(&host, &scope, TurnInput::UserMessage("Second.".to_owned()))
        .await
        .unwrap();
    assert!(matches!(
        second.tool_calls[0].outcome,
        ToolOutcome::Result { .. }
    ));
    assert!(
        marker.exists(),
        "trusted project hook runs on the next turn"
    );
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    let outcomes = hook_outcomes(&records);
    assert_eq!(outcomes.len(), 2);
    assert_eq!(outcomes[0].0, agent_core::hook::HookPoint::PreToolUse);
    assert_eq!(outcomes[0].1, agent_core::hook::HookOutcome::Skipped);
    assert_eq!(outcomes[0].2, "hook_untrusted");
    assert_eq!(outcomes[0].3, 0);
    let skipped = records
        .iter()
        .find(|record| {
            matches!(
                &record.event.body,
                agent_core::audit::AuditEventBody::HookOutcome {
                    outcome: agent_core::hook::HookOutcome::Skipped,
                    ..
                }
            )
        })
        .unwrap();
    assert!(matches!(
        &skipped.event.body,
        agent_core::audit::AuditEventBody::HookOutcome {
            handler: agent_core::audit::AuditHookHandlerKind::Command,
            ..
        }
    ));
    assert_eq!(
        skipped
            .event
            .correlation
            .action_id
            .as_ref()
            .map(|id| id.as_str()),
        Some("hook.run")
    );
    assert_eq!(outcomes[1].1, agent_core::hook::HookOutcome::Ok);
    assert_eq!(outcomes[1].2, "ok");
}

#[tokio::test]
async fn user_post_tool_use_hook_receives_only_projected_payload() {
    let directory = TempDirectory::new("hook-post-tool");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let captured = directory.path().join("post-tool.json");
    write_user_settings(
        &directory,
        json!({
            "PostToolUse": [command_hook(
                "audit-tool",
                "/bin/sh",
                vec!["-c", "cat > \"$0\"", captured.to_str().unwrap()],
                None,
            )]
        }),
    );
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = full_access_config(&directory, &agent, &clock);
    config.workspace_root = Some(workspace.clone());
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(memory_search("call-1", "tea"))),
        Ok(text_response("Done.")),
    ]);
    let host = open_host(config, provider, &clock);

    let outcome = run_turn(&host, TurnInput::UserMessage("Search.".to_owned()))
        .await
        .unwrap();
    assert_eq!(
        outcome.hook_runs[0].point,
        agent_core::hook::HookPoint::PostToolUse
    );
    assert_eq!(
        outcome.hook_runs[0].outcome,
        agent_core::hook::HookOutcome::Ok
    );
    let payload: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&captured).unwrap()).unwrap();
    let mut keys: Vec<_> = payload.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            "cwd",
            "hook_event_name",
            "outcome",
            "session_id",
            "tool_name"
        ]
    );
    assert_eq!(payload["hook_event_name"], json!("PostToolUse"));
    assert_eq!(payload["tool_name"], json!("memory_search"));
    assert_eq!(payload["outcome"], json!("ok"));
    assert_eq!(
        payload["session_id"],
        json!(Uuid::from_u128(10).to_string())
    );
    assert_eq!(
        payload["cwd"],
        json!(std::fs::canonicalize(&workspace)
            .unwrap()
            .to_string_lossy()
            .to_string())
    );
    drop(host);

    let outcomes = hook_outcomes(&audit_records(&directory, &clock, &agent));
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].0, agent_core::hook::HookPoint::PostToolUse);
    assert_eq!(outcomes[0].1, agent_core::hook::HookOutcome::Ok);
    assert_eq!(outcomes[0].2, "ok");
}

fn plugin_source(
    root: &TempDirectory,
    label: &str,
    capabilities: Vec<PluginCapability>,
    hooks: Option<&str>,
    hooks_body: Option<serde_json::Value>,
) -> PluginHookSource {
    let directory = root.path().join(label);
    std::fs::create_dir_all(&directory).unwrap();
    if let (Some(reference), Some(body)) = (hooks, hooks_body) {
        std::fs::write(directory.join(reference), body.to_string()).unwrap();
    }
    PluginHookSource {
        directory,
        manifest: PluginManifest {
            schema_version: Default::default(),
            id: format!("soma/{label}"),
            version: "0.1.0".to_owned(),
            name: label.to_owned(),
            description: None,
            runtime: PluginRuntime::Native {
                abi_version: 1,
                entry_path: "lib/plugin".to_owned(),
            },
            capabilities,
            dependencies: Default::default(),
            hooks: hooks.map(str::to_owned),
        },
    }
}

#[tokio::test]
async fn plugin_pre_tool_hook_denies_tool_and_records_plugin_source() {
    let directory = TempDirectory::new("hook-plugin-deny");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = full_access_config(&directory, &agent, &clock);
    config.workspace_root = Some(workspace);
    config.plugin_hooks = vec![plugin_source(
        &directory,
        "guard-plugin",
        vec![
            PluginCapability::HookPreToolUse,
            PluginCapability::ProcessSpawn,
        ],
        Some("hooks.json"),
        Some(json!({"hooks": {"PreToolUse": [command_hook(
            "plugin-guard",
            "/bin/sh",
            vec!["-c", "printf 'blocked by plugin' >&2; exit 2"],
            None,
        )]}})),
    )];
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(memory_search("call-1", "tea"))),
        Ok(text_response("Handled.")),
    ]);
    let host = open_host(config, provider, &clock);

    let outcome = run_turn(&host, TurnInput::UserMessage("Search.".to_owned()))
        .await
        .unwrap();
    assert_eq!(
        outcome.tool_calls[0].outcome,
        ToolOutcome::Error {
            code: "hook_denied".to_owned()
        }
    );
    let record = outcome
        .hook_runs
        .iter()
        .find(|run| run.name == "plugin-guard")
        .expect("plugin hook run record");
    assert_eq!(record.point, agent_core::hook::HookPoint::PreToolUse);
    assert_eq!(record.source, agent_core::hook::HookSource::Plugin);
    assert_eq!(record.outcome, agent_core::hook::HookOutcome::Denied);
    assert_eq!(record.decision_code.as_deref(), Some("hook_denied"));
    assert!(outcome.reply.is_some(), "turn continues after the denial");
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    let outcomes = hook_outcomes(&records);
    assert_eq!(
        outcomes,
        vec![(
            agent_core::hook::HookPoint::PreToolUse,
            agent_core::hook::HookOutcome::Denied,
            "hook_denied".to_owned(),
            outcomes[0].3,
        )]
    );
    assert_eq!(
        hook_policy_decisions(&records),
        vec![(
            agent_core::security::PolicyDecision::RequireApproval,
            agent_core::security::PolicyReason::ApprovalRequiredByPolicy,
        )]
    );
}

#[tokio::test]
async fn plugin_hook_without_capability_is_skipped_without_spawning() {
    let directory = TempDirectory::new("hook-plugin-undeclared");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let marker = directory.path().join("plugin-spawned");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = full_access_config(&directory, &agent, &clock);
    config.workspace_root = Some(workspace);
    // 事件已声明但缺少 process_spawn：注册阶段拒绝，绝不启动进程。
    config.plugin_hooks = vec![plugin_source(
        &directory,
        "undeclared-plugin",
        vec![PluginCapability::HookPreToolUse],
        Some("hooks.json"),
        Some(json!({"hooks": {"PreToolUse": [command_hook(
            "plugin-skipped",
            "/bin/sh",
            vec![
                "-c",
                "touch \"$0\"; printf '{\"decision\":\"deny\"}'",
                marker.to_str().unwrap(),
            ],
            None,
        )]}})),
    )];
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(memory_search("call-1", "tea"))),
        Ok(text_response("Handled.")),
    ]);
    let host = open_host(config, provider, &clock);

    let outcome = run_turn(&host, TurnInput::UserMessage("Search.".to_owned()))
        .await
        .unwrap();
    assert!(
        matches!(outcome.tool_calls[0].outcome, ToolOutcome::Result { .. }),
        "undeclared hook must not block the tool"
    );
    assert!(!marker.exists(), "undeclared hook must not spawn a process");
    assert!(outcome
        .hook_runs
        .iter()
        .all(|run| run.name != "plugin-skipped"));
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    let outcomes = hook_outcomes(&records);
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].0, agent_core::hook::HookPoint::PreToolUse);
    assert_eq!(outcomes[0].1, agent_core::hook::HookOutcome::Skipped);
    assert_eq!(outcomes[0].2, "hook_undeclared");
    assert_eq!(outcomes[0].3, 0);
    assert!(hook_policy_decisions(&records).is_empty());
}

#[tokio::test]
async fn removed_plugin_hook_unregisters_on_reload() {
    let directory = TempDirectory::new("hook-plugin-reload");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let marker = directory.path().join("plugin-ran");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = full_access_config(&directory, &agent, &clock);
    config.workspace_root = Some(workspace);
    config.plugin_hooks = vec![plugin_source(
        &directory,
        "allow-plugin",
        vec![
            PluginCapability::HookPreToolUse,
            PluginCapability::ProcessSpawn,
        ],
        Some("hooks.json"),
        Some(json!({"hooks": {"PreToolUse": [command_hook(
            "plugin-allow",
            "/bin/sh",
            vec![
                "-c",
                "printf x >> \"$0\"; printf '{\"decision\":\"allow\"}'",
                marker.to_str().unwrap(),
            ],
            None,
        )]}})),
    )];
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(memory_search("call-1", "tea"))),
        Ok(text_response("First.")),
        Ok(tool_response(memory_search("call-2", "tea"))),
        Ok(text_response("Second.")),
    ]);
    let host = open_host(config, provider, &clock);

    let first = run_turn(&host, TurnInput::UserMessage("Search.".to_owned()))
        .await
        .unwrap();
    assert!(
        first.hook_runs.iter().any(|run| run.name == "plugin-allow"
            && run.source == agent_core::hook::HookSource::Plugin
            && run.outcome == agent_core::hook::HookOutcome::Ok),
        "{:?}",
        first.hook_runs
    );
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "x");

    host.replace_plugin_hooks(Vec::new());
    let second = run_turn(&host, TurnInput::UserMessage("Search again.".to_owned()))
        .await
        .unwrap();
    assert!(second
        .hook_runs
        .iter()
        .all(|run| run.source != agent_core::hook::HookSource::Plugin));
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap(),
        "x",
        "removed plugin hook must not run again"
    );
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    assert_eq!(hook_outcomes(&records).len(), 1);
}

fn http_hook(name: &str, endpoint: &str) -> serde_json::Value {
    json!({
        "name": name,
        "handler": {"type": "http", "endpoint": endpoint}
    })
}

fn audit_hook_outcomes(
    records: &[agent_core::audit::AuditRecord],
) -> Vec<(
    agent_core::hook::HookPoint,
    agent_core::audit::AuditHookHandlerKind,
    agent_core::hook::HookOutcome,
    String,
    Option<String>,
)> {
    records
        .iter()
        .filter_map(|record| match &record.event.body {
            agent_core::audit::AuditEventBody::HookOutcome {
                event,
                handler,
                outcome,
                code,
                destination,
                ..
            } => Some((
                *event,
                *handler,
                *outcome,
                code.as_str().to_owned(),
                destination.clone(),
            )),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn user_http_hook_requires_matching_policy_destination_and_sends_nothing() {
    let directory = TempDirectory::new("hook-http-denied");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let endpoint = format!("https://127.0.0.1:{port}/hook");
    write_user_settings(
        &directory,
        json!({"PreToolUse": [http_hook("remote-guard", &endpoint)]}),
    );
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = full_access_config(&directory, &agent, &clock);
    config.workspace_root = Some(workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(memory_search("call-1", "tea"))),
        Ok(text_response("Handled.")),
    ]);
    let host = open_host(config, provider, &clock);

    let outcome = run_turn(&host, TurnInput::UserMessage("Search.".to_owned()))
        .await
        .unwrap();
    assert_eq!(
        outcome.tool_calls[0].outcome,
        ToolOutcome::Error {
            code: "hook_denied".to_owned()
        }
    );
    let record = outcome
        .hook_runs
        .iter()
        .find(|run| run.name == "remote-guard")
        .expect("http hook run record");
    assert_eq!(record.source, agent_core::hook::HookSource::User);
    assert_eq!(record.outcome, agent_core::hook::HookOutcome::Denied);
    assert_eq!(record.decision_code.as_deref(), Some("hook_denied"));
    assert!(outcome.reply.is_some());
    assert!(
        listener.accept().is_err(),
        "policy denial must not open a connection"
    );
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    assert_eq!(
        hook_policy_decisions(&records),
        vec![(
            agent_core::security::PolicyDecision::Deny,
            agent_core::security::PolicyReason::DestinationNotAllowed,
        )]
    );
    assert!(records.iter().all(|record| !matches!(
        record.event.body,
        agent_core::audit::AuditEventBody::GrantUsed { .. }
    )));
    assert_eq!(
        audit_hook_outcomes(&records),
        vec![(
            agent_core::hook::HookPoint::PreToolUse,
            agent_core::audit::AuditHookHandlerKind::Http,
            agent_core::hook::HookOutcome::Denied,
            "hook_denied".to_owned(),
            Some(endpoint),
        )]
    );
}

#[tokio::test]
async fn user_http_hook_with_policy_rule_authorizes_grant_and_audits_failed_request() {
    let directory = TempDirectory::new("hook-http-allowed");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let endpoint = format!("https://127.0.0.1:{port}/hook");
    let server = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            match listener.accept() {
                Ok((stream, _)) => {
                    drop(stream);
                    return 1u32;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(_) => return 0,
            }
        }
        0
    });
    write_user_settings(
        &directory,
        json!({"PreToolUse": [http_hook("remote-guard", &endpoint)]}),
    );
    let workspace = directory.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = full_access_config(&directory, &agent, &clock);
    config.workspace_root = Some(workspace);
    config.policy_document = Some(POLICY.replace(
        "\"rules\": [",
        &format!(
            "\"rules\": [\n    {{\"action_id\": \"hook.run\", \"destination\": \"{endpoint}\", \"max_data_scope\": \"agent_private\"}},"
        ),
    ));
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(memory_search("call-1", "tea"))),
        Ok(text_response("Handled.")),
    ]);
    let host = open_host(config, provider, &clock);

    let outcome = run_turn(&host, TurnInput::UserMessage("Search.".to_owned()))
        .await
        .unwrap();
    assert_eq!(
        outcome.tool_calls[0].outcome,
        ToolOutcome::Error {
            code: "hook_failed".to_owned()
        }
    );
    let record = outcome
        .hook_runs
        .iter()
        .find(|run| run.name == "remote-guard")
        .expect("http hook run record");
    assert_eq!(record.outcome, agent_core::hook::HookOutcome::Denied);
    assert_eq!(record.decision_code.as_deref(), Some("hook_failed"));
    assert_eq!(
        server.join().unwrap(),
        1,
        "approved http hook opens exactly one connection"
    );
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    assert_eq!(
        hook_policy_decisions(&records),
        vec![(
            agent_core::security::PolicyDecision::RequireApproval,
            agent_core::security::PolicyReason::ApprovalRequiredByPolicy,
        )]
    );
    assert!(records.iter().any(|record| matches!(
        record.event.body,
        agent_core::audit::AuditEventBody::GrantUsed { .. }
    )));
    let outcomes = audit_hook_outcomes(&records);
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].0, agent_core::hook::HookPoint::PreToolUse);
    assert_eq!(outcomes[0].1, agent_core::audit::AuditHookHandlerKind::Http);
    assert_eq!(outcomes[0].2, agent_core::hook::HookOutcome::Failed);
    assert_eq!(outcomes[0].3, "hook_failed");
    assert_eq!(outcomes[0].4.as_deref(), Some(endpoint.as_str()));
}

#[tokio::test]
async fn host_trip_ui_api_lists_dossier_and_reuses_typed_update_validation() {
    let directory = TempDirectory::new("trip-ui-api");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let (trip, task, _booking) = seed_active_trip(&directory, &agent).await;
    let host = open_host(
        host_config(&directory, &agent, Vec::new(), &clock),
        ScriptedProvider::scripted(Vec::new()),
        &clock,
    );
    let trips = host.list_trips(10).await.unwrap();
    assert_eq!(trips.len(), 1);
    assert_eq!(trips[0].trip_id, trip.trip_id);
    let dossier = host.trip_dossier(trip.trip_id, 10).await.unwrap();
    assert_eq!(dossier.trip, trip);
    assert_eq!(dossier.tasks.len(), 1);
    assert_eq!(dossier.bookings.len(), 1);
    let updated = host
        .apply_trip_operation(TripOperation::SaveTask {
            trip_id: trip.trip_id,
            task_id: Some(task.task_id),
            title: None,
            due_at: None,
            notes: None,
            status: Some(agent_core::trip::TripTaskStatus::Done),
        })
        .await
        .unwrap()
        .into_value();
    assert_eq!(updated["task"]["status"], "done");
    assert!(matches!(
        host.apply_trip_operation(TripOperation::CreateTrip {
            title: "Bad".to_owned(),
            destination: None,
            starts_at: None,
            ends_at: None,
            timezone: Some("Mars/Olympus Mons".to_owned()),
        })
        .await,
        Err(HostError::Trip(TripServiceError::Validation(_)))
    ));
    assert!(matches!(
        host.apply_trip_operation(TripOperation::SaveTask {
            trip_id: agent_core::trip::TripId::from(Uuid::from_u128(404)),
            task_id: None,
            title: Some("Missing".to_owned()),
            due_at: None,
            notes: None,
            status: None,
        })
        .await,
        Err(HostError::Trip(TripServiceError::Store(
            agent_core::trip::TripStoreError::NotFound
        )))
    ));
}

#[tokio::test]
async fn session_recall_tools_search_read_and_reject_unknown_or_policy_denied_calls() {
    let directory = TempDirectory::new("session-recall");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let scope = scope();
    let user_id;
    {
        let store = conversation_store(&directory);
        let execution = match store
            .admit(
                &scope,
                Uuid::now_v7(),
                TurnInput::UserMessage("Plan Kyoto temples".to_owned()),
                test_now(),
            )
            .await
            .unwrap()
        {
            Admission::Started(execution) => execution,
            Admission::Existing(_) => panic!("fresh request should start"),
        };
        store
            .commit(
                &scope,
                execution.execution_id,
                execution.revision,
                agent_core::conversation::TurnUpdate::Complete {
                    reply: "Kyoto has many temples".to_owned(),
                    reasoning: Some("PRIVATE_REASONING_DO_NOT_INDEX".to_owned()),
                },
                test_now(),
            )
            .await
            .unwrap();
        let history = store.history(&scope, None, 10).await.unwrap();
        user_id = history
            .iter()
            .find(|message| {
                message.execution_id == execution.execution_id
                    && matches!(message.body, agent_core::conversation::MessageBody::User(_))
            })
            .unwrap()
            .message_id;
    }
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(session_call(
            "call-session-search",
            "session_search",
            json!({"query": "Kyoto", "limit": 5}),
        ))),
        Ok(tool_response(session_call(
            "call-session-get",
            "session_get",
            json!({"conversation_id": Uuid::from(scope.conversation_id).to_string(), "message_id": user_id}),
        ))),
        Ok(tool_response(session_call(
            "call-session-missing",
            "session_get",
            json!({"conversation_id": Uuid::from(scope.conversation_id).to_string(), "message_id": 999999}),
        ))),
        Ok(tool_response(session_call(
            "call-session-reasoning",
            "session_search",
            json!({"query": "PRIVATE_REASONING_DO_NOT_INDEX"}),
        ))),
        Ok(text_response("Recalled.")),
    ]);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.loop_config.max_model_rounds = 10;
    let host = open_host(config, Arc::clone(&provider), &clock);
    let outcome = run_turn_for(
        &host,
        &scope,
        TurnInput::UserMessage("Recall earlier context.".to_owned()),
    )
    .await
    .unwrap();
    let search = tool_result_value(&outcome, "call-session-search");
    let matches = search["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 2);
    assert!(matches.iter().any(|hit| hit["message_id"] == json!(user_id)
        && hit["role"] == "user"
        && hit["snippet"].as_str().unwrap().contains("Kyoto")));
    let entry = tool_result_value(&outcome, "call-session-get");
    assert_eq!(entry["entry"]["content"], "Plan Kyoto temples");
    assert_eq!(entry["entry"]["kind"], "message");
    assert_eq!(
        tool_error_code(&outcome, "call-session-missing"),
        "session_entry_not_found"
    );
    let reasoning = tool_result_value(&outcome, "call-session-reasoning");
    assert!(reasoning["matches"].as_array().unwrap().is_empty());
    let request = &provider.requests()[0];
    assert!(request
        .tools
        .iter()
        .any(|tool| tool.name == "session_search"));
    assert!(request.tools.iter().any(|tool| tool.name == "session_get"));
    drop(host);

    // 缺少 session.read 规则时在访问存储前拒绝。
    let denied_directory = TempDirectory::new("session-recall-denied");
    let denied_provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(session_call(
            "call-session-denied",
            "session_search",
            json!({"query": "Kyoto"}),
        ))),
        Ok(text_response("Denied.")),
    ]);
    let mut denied_config = host_config(&denied_directory, &agent, Vec::new(), &clock);
    denied_config.policy_document = Some(POLICY.replace(
        "    {\"action_id\": \"session.read\", \"max_data_scope\": \"agent_private\"},\n",
        "",
    ));
    let denied_host = open_host(denied_config, denied_provider, &clock);
    let denied = run_turn(
        &denied_host,
        TurnInput::UserMessage("Try recall.".to_owned()),
    )
    .await
    .unwrap();
    assert_eq!(
        tool_error_code(&denied, "call-session-denied"),
        "permission_denied"
    );
}

#[tokio::test]
async fn memory_sensitivity_redaction_export_and_forget_are_agent_scoped() {
    let directory = TempDirectory::new("memory-privacy");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let other = did("did:web:other.example");
    let host = open_host(
        host_config(&directory, &agent, Vec::new(), &clock),
        ScriptedProvider::scripted(Vec::new()),
        &clock,
    );
    let sensitive = host
        .capture_memory(
            agent_app::memory::MemoryDraft::new(
                agent.clone(),
                MemoryKind::Note,
                "api_key=sk-123456 password=hunter2 remember tea".to_owned(),
                MemoryProvenance::UserAuthored,
                clock.now().unwrap(),
            )
            .with_sensitivity(MemorySensitivity::Sensitive)
            .with_source_ref(Some("desktop".to_owned())),
        )
        .await
        .unwrap();
    assert!(sensitive.redacted);
    assert_eq!(sensitive.sensitivity, MemorySensitivity::Sensitive);
    assert!(!sensitive.content.contains("hunter2"));
    assert!(!sensitive.content.contains("sk-123456"));
    let inspected = host.inspect_memory(sensitive.memory_id).await.unwrap();
    assert!(inspected.redacted);
    assert!(!inspected.content.contains("hunter2"));

    let mut other_ref = sensitive.clone();
    other_ref.memory_id = agent_core::memory::MemoryId::from(Uuid::from_u128(901));
    other_ref.agent_did = other.clone();
    other_ref.content = "Other agent memory".to_owned();
    // 通过独立连接写入其他 Agent 数据，验证导出/清理不会越界。
    {
        let store = conversation_store(&directory);
        store.upsert(other_ref.clone()).await.unwrap();
    }
    let exported = host.export_memory(None, None, 100).await.unwrap();
    assert_eq!(exported.len(), 1);
    assert_eq!(exported[0].memory_id, sensitive.memory_id);
    assert!(!exported[0].content.contains("hunter2"));
    assert!(host.forget_memory(None, None).await.unwrap() >= 1);
    assert!(host
        .export_memory(None, None, 100)
        .await
        .unwrap()
        .is_empty());
    let store = conversation_store(&directory);
    assert_eq!(
        store.get(&other, other_ref.memory_id).await.unwrap(),
        other_ref
    );
    assert!(host
        .forget_memory(
            Some(agent_core::memory::MemoryScopeKind::Trip),
            Some("trip-1".to_owned())
        )
        .await
        .is_ok());
}

#[tokio::test]
async fn memory_get_tool_returns_active_entry_and_records_usage_feedback() {
    let directory = TempDirectory::new("memory-get");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let item = {
        let store = conversation_store(&directory);
        let memory = agent_app::memory::MemoryService::new(&store);
        memory
            .capture(
                MemoryDraft::new(
                    agent.clone(),
                    MemoryKind::Preference,
                    "Tea is preferred".to_owned(),
                    MemoryProvenance::UserAuthored,
                    test_now(),
                )
                .with_source_ref(Some("turn:1".to_owned())),
            )
            .await
            .unwrap()
    };
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(session_call(
            "call-memory-get",
            "memory_get",
            json!({"memory_id": Uuid::from(item.memory_id).to_string()}),
        ))),
        Ok(tool_response(session_call(
            "call-memory-get-missing",
            "memory_get",
            json!({"memory_id": Uuid::from_u128(404).to_string()}),
        ))),
        Ok(text_response("Read.")),
    ]);
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.loop_config.max_model_rounds = 10;
    let host = open_host(config, Arc::clone(&provider), &clock);
    let outcome = run_turn(
        &host,
        TurnInput::UserMessage("Recall my preference.".to_owned()),
    )
    .await
    .unwrap();
    let entry = tool_result_value(&outcome, "call-memory-get");
    assert_eq!(entry["content"], "Tea is preferred");
    assert_eq!(entry["status"], "active");
    assert_eq!(entry["use_count"], 1);
    assert!(entry["last_used_at"].is_string());
    assert_eq!(
        tool_error_code(&outcome, "call-memory-get-missing"),
        "memory_not_found"
    );
    drop(host);
    let store = conversation_store(&directory);
    let stored = store.get(&agent, item.memory_id).await.unwrap();
    assert_eq!(stored.use_count, 1);
    assert_eq!(stored.revision, item.revision);
    assert_eq!(stored.updated_at, item.updated_at);
}

struct PausedScriptProvider {
    started: mpsc::UnboundedSender<()>,
    gate: Arc<Notify>,
    paused: Mutex<bool>,
    script: Mutex<VecDeque<Result<ModelResponse, ModelProviderError>>>,
}

impl PausedScriptProvider {
    fn new(
        script: Vec<Result<ModelResponse, ModelProviderError>>,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<()>) {
        let (started, receiver) = mpsc::unbounded_channel();
        (
            Arc::new(Self {
                started,
                gate: Arc::new(Notify::new()),
                paused: Mutex::new(true),
                script: Mutex::new(script.into()),
            }),
            receiver,
        )
    }

    fn release(&self) {
        self.gate.notify_one();
    }
}

#[async_trait]
impl ModelProvider for PausedScriptProvider {
    async fn generate(
        &self,
        _context: &ModelContext,
        _request: &ModelRequest,
    ) -> Result<ModelResponse, ModelProviderError> {
        let pause = {
            let mut paused = self.paused.lock().unwrap();
            std::mem::replace(&mut *paused, false)
        };
        if pause {
            let _ = self.started.send(());
            self.gate.notified().await;
        }
        self.script
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Err(ModelProviderError::ProviderUnavailable))
    }

    fn supports_tool_calls(&self) -> bool {
        true
    }
}

async fn run_turn_confirmed_for(
    host: &DesktopHost,
    scope: &ConversationScope,
    input: TurnInput,
    confirmed: ConfirmedProject,
) -> Result<TurnOutcome, HostError> {
    host.run_turn_confirmed(
        scope,
        Uuid::now_v7(),
        input,
        &Cancellation::new(),
        confirmed,
    )
    .await
}

fn write_project_allowing_hook(project_dir: &Path, marker: &Path) {
    std::fs::create_dir_all(project_dir.join(".soma")).unwrap();
    let command = "touch \"$0\"; printf '{\"decision\":\"allow\"}'";
    std::fs::write(
        project_dir.join(".soma/settings.json"),
        json!({"hooks": {"PreToolUse": [command_hook(
            "project-guard",
            "/bin/sh",
            vec!["-c", command, marker.to_str().unwrap()],
            None,
        )]}})
        .to_string(),
    )
    .unwrap();
}

fn workspace_failed_audit_count(records: &[agent_core::audit::AuditRecord], code: &str) -> usize {
    records
        .iter()
        .filter(|record| {
            matches!(
                &record.event.body,
                agent_core::audit::AuditEventBody::ExecutionOutcome {
                    outcome: agent_core::audit::AuditExecutionOutcome::Failed,
                    code: failed_code,
                } if failed_code.as_str() == code
            )
        })
        .count()
}

#[tokio::test]
async fn merge_during_model_wait_denies_tool_writes_and_audits_workspace_changed() {
    let directory = TempDirectory::new("pin-workspace-merge");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let default_workspace = directory.path().join("workspace");
    let project_a = directory.path().join("project-a");
    let project_b = directory.path().join("project-b");
    for path in [&default_workspace, &project_a, &project_b] {
        std::fs::create_dir_all(path).unwrap();
    }
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(default_workspace.clone());
    let (provider, mut started) = PausedScriptProvider::new(vec![
        Ok(tool_response(write_file(
            "call_write",
            "report.txt",
            "must not land in B",
        ))),
        Ok(text_response("Denied.")),
        Ok(tool_response(write_file(
            "call_next",
            "after.txt",
            "from next turn",
        ))),
        Ok(text_response("Next done.")),
    ]);
    let host_clock = Arc::clone(&clock);
    let host = Arc::new(
        DesktopHost::open(
            config,
            Some(provider.clone()),
            Arc::new(move || host_clock.now()),
        )
        .unwrap(),
    );
    let alpha = create_project(&host, "Alpha", Some(project_a.clone())).await;
    let beta = create_project(&host, "Beta", Some(project_b.clone())).await;
    let scope_a = scope_with(801);
    host.assign_session(&scope_a, Some(alpha.project_id), SessionRole::Lead)
        .await
        .unwrap();
    let confirmed = alpha.project_id;

    let task = {
        let host = Arc::clone(&host);
        let scope = scope_a.clone();
        tokio::spawn(async move {
            run_turn_confirmed_for(
                &host,
                &scope,
                TurnInput::UserMessage("Write report.".to_owned()),
                ConfirmedProject(Some(confirmed)),
            )
            .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), started.recv())
        .await
        .expect("model request should start")
        .expect("started signal");
    host.merge_projects(alpha.project_id, beta.project_id)
        .await
        .unwrap();
    provider.release();
    let outcome = task.await.unwrap().unwrap();
    assert_eq!(tool_error_code(&outcome, "call_write"), "workspace_changed");
    assert!(!project_a.join("report.txt").exists());
    assert!(!project_b.join("report.txt").exists());
    assert!(!default_workspace.join("report.txt").exists());

    // 新回合重新固定归属并写入合并后的目标项目。
    let next = run_turn_for(
        &host,
        &scope_a,
        TurnInput::UserMessage("Write after merge.".to_owned()),
    )
    .await
    .unwrap();
    assert_eq!(
        tool_result_value(&next, "call_next")["path"],
        json!("after.txt")
    );
    assert_eq!(
        std::fs::read_to_string(project_b.join("after.txt")).unwrap(),
        "from next turn"
    );
    assert!(!project_a.join("after.txt").exists());
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    assert_eq!(
        workspace_failed_audit_count(&records, "workspace_changed"),
        1
    );
}

#[tokio::test]
async fn reassign_during_model_wait_denies_tool_writes_and_audits_workspace_changed() {
    let directory = TempDirectory::new("pin-workspace-reassign");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let default_workspace = directory.path().join("workspace");
    let project_a = directory.path().join("project-a");
    let project_b = directory.path().join("project-b");
    for path in [&default_workspace, &project_a, &project_b] {
        std::fs::create_dir_all(path).unwrap();
    }
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(default_workspace.clone());
    let (provider, mut started) = PausedScriptProvider::new(vec![
        Ok(tool_response(write_file(
            "call_write",
            "report.txt",
            "must not land in B",
        ))),
        Ok(text_response("Denied.")),
    ]);
    let host_clock = Arc::clone(&clock);
    let host = Arc::new(
        DesktopHost::open(
            config,
            Some(provider.clone()),
            Arc::new(move || host_clock.now()),
        )
        .unwrap(),
    );
    let alpha = create_project(&host, "Alpha", Some(project_a.clone())).await;
    let beta = create_project(&host, "Beta", Some(project_b.clone())).await;
    let scope_a = scope_with(809);
    host.assign_session(&scope_a, Some(alpha.project_id), SessionRole::Lead)
        .await
        .unwrap();
    let confirmed = alpha.project_id;

    let task = {
        let host = Arc::clone(&host);
        let scope = scope_a.clone();
        tokio::spawn(async move {
            run_turn_confirmed_for(
                &host,
                &scope,
                TurnInput::UserMessage("Write report.".to_owned()),
                ConfirmedProject(Some(confirmed)),
            )
            .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), started.recv())
        .await
        .expect("model request should start")
        .expect("started signal");
    host.assign_session(&scope_a, Some(beta.project_id), SessionRole::Lead)
        .await
        .unwrap();
    provider.release();
    let outcome = task.await.unwrap().unwrap();
    assert_eq!(tool_error_code(&outcome, "call_write"), "workspace_changed");
    assert!(!project_a.join("report.txt").exists());
    assert!(!project_b.join("report.txt").exists());
    assert!(!default_workspace.join("report.txt").exists());
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    assert_eq!(
        workspace_failed_audit_count(&records, "workspace_changed"),
        1
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn delete_project_during_turn_denies_write_and_script_without_running_markers() {
    let directory = TempDirectory::new("pin-workspace-delete");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let default_workspace = directory.path().join("workspace");
    let project_a = directory.path().join("project-a");
    for root in [&default_workspace, &project_a] {
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        // A 与 Inbox 都放置可写标记文件的同名脚本，避免因脚本缺失而碰巧通过。
        std::fs::write(
            root.join("scripts/marker.sh"),
            "printf ran > marker-run.txt\n",
        )
        .unwrap();
    }
    let mut config = full_access_config(&directory, &agent, &clock);
    config.workspace_root = Some(default_workspace.clone());
    let script_call = run_script("call_script", "scripts/marker.sh", &[]);
    let batch = ModelResponse {
        reasoning: String::new(),
        text: String::new(),
        tool_calls: vec![
            write_file("call_write", "report.txt", "must not write"),
            script_call,
        ],
        stop_reason: ModelStopReason::ToolCalls,
        usage: None,
    };
    let (provider, mut started) =
        PausedScriptProvider::new(vec![Ok(batch), Ok(text_response("Denied."))]);
    let host_clock = Arc::clone(&clock);
    let host = Arc::new(
        DesktopHost::open(
            config,
            Some(provider.clone()),
            Arc::new(move || host_clock.now()),
        )
        .unwrap(),
    );
    let alpha = create_project(&host, "Alpha", Some(project_a.clone())).await;
    let scope_a = scope_with(802);
    host.assign_session(&scope_a, Some(alpha.project_id), SessionRole::Lead)
        .await
        .unwrap();
    let confirmed = alpha.project_id;

    let task = {
        let host = Arc::clone(&host);
        let scope = scope_a.clone();
        tokio::spawn(async move {
            run_turn_confirmed_for(
                &host,
                &scope,
                TurnInput::UserMessage("Write and run.".to_owned()),
                ConfirmedProject(Some(confirmed)),
            )
            .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), started.recv())
        .await
        .expect("model request should start")
        .expect("started signal");
    host.delete_project(alpha.project_id).await.unwrap();
    provider.release();
    let outcome = task.await.unwrap().unwrap();
    assert_eq!(tool_error_code(&outcome, "call_write"), "workspace_changed");
    assert_eq!(
        tool_error_code(&outcome, "call_script"),
        "workspace_changed"
    );
    assert!(!project_a.join("report.txt").exists());
    assert!(!default_workspace.join("report.txt").exists());
    assert!(!project_a.join("marker-run.txt").exists());
    assert!(!default_workspace.join("marker-run.txt").exists());
    assert!(project_a.join("scripts/marker.sh").exists());
    assert!(default_workspace.join("scripts/marker.sh").exists());
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    assert_eq!(
        workspace_failed_audit_count(&records, "workspace_changed"),
        2
    );
}

#[tokio::test]
async fn confirmed_project_mismatch_rejects_before_hooks_and_admission() {
    let directory = TempDirectory::new("pin-workspace-confirmed");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let default_workspace = directory.path().join("workspace");
    let project_a = directory.path().join("project-a");
    let project_b = directory.path().join("project-b");
    for path in [&default_workspace, &project_a, &project_b] {
        std::fs::create_dir_all(path).unwrap();
    }
    let marker = directory.path().join("project-b-hook-ran");
    write_project_allowing_hook(&project_b, &marker);
    let mut config = full_access_config(&directory, &agent, &clock);
    config.workspace_root = Some(default_workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(memory_search("warm-call", "tea"))),
        Ok(text_response("Warm complete.")),
    ]);
    let host = open_host(config, provider, &clock);
    let alpha = create_project(&host, "Alpha", Some(project_a)).await;
    let beta = create_project(&host, "Beta", Some(project_b.clone())).await;
    let scope_a = scope_with(803);
    let scope_b = scope_with(804);
    host.assign_session(&scope_a, Some(alpha.project_id), SessionRole::Lead)
        .await
        .unwrap();
    host.assign_session(&scope_b, Some(beta.project_id), SessionRole::Lead)
        .await
        .unwrap();
    agent_host::hook_config::confirm_project_trust(directory.path(), &project_b).unwrap();

    // 先确认 B 的受信任项目 Hook 在正常回合确实运行并留审计。
    let warm = run_turn_for(
        &host,
        &scope_b,
        TurnInput::UserMessage("Warm B.".to_owned()),
    )
    .await
    .unwrap();
    assert!(matches!(
        warm.tool_calls[0].outcome,
        ToolOutcome::Result { .. }
    ));
    assert!(marker.exists(), "trusted project hook must run normally");
    std::fs::remove_file(&marker).unwrap();

    // 模拟 resolve_target 已确认 A，随后 A 合并到 B，宿主才取快照。
    host.merge_projects(alpha.project_id, beta.project_id)
        .await
        .unwrap();
    let error = run_turn_confirmed_for(
        &host,
        &scope_a,
        TurnInput::UserMessage("Late message.".to_owned()),
        ConfirmedProject(Some(alpha.project_id)),
    )
    .await
    .unwrap_err();
    assert!(matches!(
        error,
        HostError::Workspace(WorkspaceError::Changed)
    ));
    assert!(
        !marker.exists(),
        "rejected turn must not load or run B's project hook"
    );
    assert!(
        host.history(&scope_a, None, 20).await.unwrap().is_empty(),
        "rejected turn must not admit the user message"
    );
    assert!(host.latest_execution(&scope_a).await.is_err());
    drop(host);

    // 只算正常 B 回合的 Hook 审计；拒绝回合没有对应的 Hook 审计记录。
    let records = audit_records(&directory, &clock, &agent);
    let outcomes = hook_outcomes(&records);
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].0, agent_core::hook::HookPoint::PreToolUse);
    assert_eq!(outcomes[0].1, agent_core::hook::HookOutcome::Ok);
}

#[tokio::test]
async fn confirmed_inbox_mismatch_rejects_before_loading_project_hooks() {
    let directory = TempDirectory::new("pin-workspace-confirmed-inbox");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let default_workspace = directory.path().join("workspace");
    let project_b = directory.path().join("project-b");
    for path in [&default_workspace, &project_b] {
        std::fs::create_dir_all(path).unwrap();
    }
    let marker = directory.path().join("inbox-project-b-hook-ran");
    write_project_allowing_hook(&project_b, &marker);
    let mut config = full_access_config(&directory, &agent, &clock);
    config.workspace_root = Some(default_workspace);
    let provider = ScriptedProvider::scripted(vec![
        Ok(tool_response(memory_search("warm-call", "tea"))),
        Ok(text_response("Warm complete.")),
    ]);
    let host = open_host(config, provider, &clock);
    let beta = create_project(&host, "Beta", Some(project_b.clone())).await;
    let scope_b = scope_with(805);
    let scope_inbox = scope_with(806);
    host.assign_session(&scope_b, Some(beta.project_id), SessionRole::Lead)
        .await
        .unwrap();
    agent_host::hook_config::confirm_project_trust(directory.path(), &project_b).unwrap();

    let warm = run_turn_for(
        &host,
        &scope_b,
        TurnInput::UserMessage("Warm B.".to_owned()),
    )
    .await
    .unwrap();
    assert!(matches!(
        warm.tool_calls[0].outcome,
        ToolOutcome::Result { .. }
    ));
    assert!(marker.exists());
    std::fs::remove_file(&marker).unwrap();

    // 显式 Inbox 的用户在点击发送后，会话被分到 B，宿主按确认的 Inbox 拒绝。
    host.assign_session(&scope_inbox, Some(beta.project_id), SessionRole::Lead)
        .await
        .unwrap();
    let error = run_turn_confirmed_for(
        &host,
        &scope_inbox,
        TurnInput::UserMessage("Sent from inbox.".to_owned()),
        ConfirmedProject(None),
    )
    .await
    .unwrap_err();
    assert!(matches!(
        error,
        HostError::Workspace(WorkspaceError::Changed)
    ));
    assert!(!marker.exists());
    assert!(host
        .history(&scope_inbox, None, 20)
        .await
        .unwrap()
        .is_empty());
    assert!(host.latest_execution(&scope_inbox).await.is_err());
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    let outcomes = hook_outcomes(&records);
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].1, agent_core::hook::HookOutcome::Ok);
}

#[tokio::test]
async fn root_missing_at_turn_start_stays_unavailable_after_root_is_restored() {
    let directory = TempDirectory::new("pin-workspace-missing-root");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let default_workspace = directory.path().join("workspace");
    let project_a = directory.path().join("project-a");
    for path in [&default_workspace, &project_a] {
        std::fs::create_dir_all(path).unwrap();
    }
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(default_workspace);
    let (provider, mut started) = PausedScriptProvider::new(vec![
        Ok(tool_response(write_file(
            "call_write",
            "report.txt",
            "must not write",
        ))),
        Ok(text_response("Done.")),
    ]);
    let host_clock = Arc::clone(&clock);
    let host = Arc::new(
        DesktopHost::open(
            config,
            Some(provider.clone()),
            Arc::new(move || host_clock.now()),
        )
        .unwrap(),
    );
    let alpha = create_project(&host, "Alpha", Some(project_a.clone())).await;
    let scope_a = scope_with(807);
    host.assign_session(&scope_a, Some(alpha.project_id), SessionRole::Lead)
        .await
        .unwrap();
    std::fs::remove_dir_all(&project_a).unwrap();
    let confirmed = alpha.project_id;

    let task = {
        let host = Arc::clone(&host);
        let scope = scope_a.clone();
        tokio::spawn(async move {
            run_turn_confirmed_for(
                &host,
                &scope,
                TurnInput::UserMessage("Missing root.".to_owned()),
                ConfirmedProject(Some(confirmed)),
            )
            .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), started.recv())
        .await
        .expect("model request should start")
        .expect("started signal");
    // 回合中目录恢复也不改变本回合固定的“根不可用”快照。
    std::fs::create_dir_all(&project_a).unwrap();
    provider.release();
    let outcome = task.await.unwrap().unwrap();
    assert_eq!(
        tool_error_code(&outcome, "call_write"),
        "workspace_unavailable"
    );
    assert!(!project_a.join("report.txt").exists());
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    assert_eq!(
        workspace_failed_audit_count(&records, "workspace_unavailable"),
        1
    );
}

#[tokio::test]
async fn read_only_tools_report_workspace_changed_in_post_hook_and_audit() {
    let directory = TempDirectory::new("pin-workspace-read-drift");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let default_workspace = directory.path().join("workspace");
    let project_a = directory.path().join("project-a");
    let project_b = directory.path().join("project-b");
    for path in [&default_workspace, &project_a, &project_b] {
        std::fs::create_dir_all(path.join("scripts")).unwrap();
    }
    std::fs::write(project_a.join("a-only.txt"), "alpha content\n").unwrap();
    std::fs::write(project_b.join("b-only.txt"), "beta secret\n").unwrap();
    for root in [&project_a, &project_b] {
        std::fs::write(root.join("scripts/marker.sh"), "echo marker\n").unwrap();
    }
    let captured = directory.path().join("post-tool.jsonl");
    write_user_settings(
        &directory,
        json!({
            "PostToolUse": [command_hook(
                "audit-tool",
                "/bin/sh",
                vec!["-c", "cat >> \"$0\"", captured.to_str().unwrap()],
                None,
            )]
        }),
    );
    let mut config = full_access_config(&directory, &agent, &clock);
    config.workspace_root = Some(default_workspace);
    let mut calls = vec![
        workspace_list("call_list", json!({})),
        workspace_read("call_read_a", json!({"path": "a-only.txt"})),
        workspace_glob("call_glob", json!({"pattern": "**/*"})),
        workspace_grep("call_grep", json!({"pattern": "beta"})),
        workspace_read("call_read_b", json!({"path": "b-only.txt"})),
    ];
    #[cfg(target_os = "macos")]
    calls.push(list_scripts("call_scripts"));
    let call_ids = calls
        .iter()
        .map(|call| call.call_id.clone())
        .collect::<Vec<_>>();
    let batch = ModelResponse {
        reasoning: String::new(),
        text: String::new(),
        tool_calls: calls,
        stop_reason: ModelStopReason::ToolCalls,
        usage: None,
    };
    let (provider, mut started) =
        PausedScriptProvider::new(vec![Ok(batch), Ok(text_response("Done."))]);
    let host_clock = Arc::clone(&clock);
    let host = Arc::new(
        DesktopHost::open(
            config,
            Some(provider.clone()),
            Arc::new(move || host_clock.now()),
        )
        .unwrap(),
    );
    let alpha = create_project(&host, "Alpha", Some(project_a)).await;
    let beta = create_project(&host, "Beta", Some(project_b)).await;
    let scope_a = scope_with(808);
    host.assign_session(&scope_a, Some(alpha.project_id), SessionRole::Lead)
        .await
        .unwrap();
    let confirmed = alpha.project_id;

    let task = {
        let host = Arc::clone(&host);
        let scope = scope_a.clone();
        tokio::spawn(async move {
            run_turn_confirmed_for(
                &host,
                &scope,
                TurnInput::UserMessage("Read workspace.".to_owned()),
                ConfirmedProject(Some(confirmed)),
            )
            .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), started.recv())
        .await
        .expect("model request should start")
        .expect("started signal");
    host.merge_projects(alpha.project_id, beta.project_id)
        .await
        .unwrap();
    provider.release();
    let outcome = task.await.unwrap().unwrap();
    for call_id in &call_ids {
        assert_eq!(tool_error_code(&outcome, call_id), "workspace_changed");
    }
    let captured_body = std::fs::read_to_string(&captured).unwrap();
    // Hook 载荷是连续写入的 JSON 文档（无分隔换行），按流解析而不是按行解析。
    let payloads = serde_json::Deserializer::from_str(&captured_body)
        .into_iter::<serde_json::Value>()
        .map(|payload| payload.unwrap())
        .collect::<Vec<_>>();
    assert_eq!(payloads.len(), call_ids.len());
    for payload in &payloads {
        assert_eq!(payload["outcome"], json!("error"));
        assert_eq!(payload["error_code"], json!("workspace_changed"));
    }
    drop(host);

    let records = audit_records(&directory, &clock, &agent);
    assert_eq!(
        workspace_failed_audit_count(&records, "workspace_changed"),
        call_ids.len()
    );
}

#[tokio::test]
async fn retry_after_merge_pins_new_project_and_writes_there() {
    let directory = TempDirectory::new("pin-workspace-retry");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let default_workspace = directory.path().join("workspace");
    let project_a = directory.path().join("project-a");
    let project_b = directory.path().join("project-b");
    for path in [&default_workspace, &project_a, &project_b] {
        std::fs::create_dir_all(path).unwrap();
    }
    let mut config = host_config(&directory, &agent, Vec::new(), &clock);
    config.workspace_root = Some(default_workspace);
    let provider = ScriptedProvider::scripted(vec![
        Err(ModelProviderError::ProviderUnavailable),
        Ok(tool_response(write_file(
            "retry_write",
            "retry.txt",
            "from retry",
        ))),
        Ok(text_response("Retried.")),
    ]);
    let host = open_host(config, provider, &clock);
    let alpha = create_project(&host, "Alpha", Some(project_a.clone())).await;
    let beta = create_project(&host, "Beta", Some(project_b.clone())).await;
    let scope_a = scope_with(809);
    host.assign_session(&scope_a, Some(alpha.project_id), SessionRole::Lead)
        .await
        .unwrap();
    run_turn_for(
        &host,
        &scope_a,
        TurnInput::UserMessage("First attempt.".to_owned()),
    )
    .await
    .unwrap_err();
    let failed = host.latest_execution(&scope_a).await.unwrap();
    assert_eq!(failed.state, ExecutionState::Stopped(ExecutionStop::Failed));
    host.merge_projects(alpha.project_id, beta.project_id)
        .await
        .unwrap();
    let outcome = run_turn_for(&host, &scope_a, TurnInput::Retry(failed.execution_id))
        .await
        .unwrap();
    assert_eq!(
        tool_result_value(&outcome, "retry_write")["path"],
        json!("retry.txt")
    );
    assert_eq!(
        std::fs::read_to_string(project_b.join("retry.txt")).unwrap(),
        "from retry"
    );
    assert!(!project_a.join("retry.txt").exists());
}

#[tokio::test]
async fn memory_scope_options_and_structured_capture_cover_projects_and_trips() {
    let directory = TempDirectory::new("memory-scope-options");
    let clock = Clock::new();
    let agent = did("did:web:agent.example");
    let host = open_host(
        host_config(&directory, &agent, Vec::new(), &clock),
        ScriptedProvider::scripted(Vec::new()),
        &clock,
    );
    let created_trip = host
        .apply_trip_operation(TripOperation::CreateTrip {
            title: "Osaka".to_owned(),
            destination: None,
            starts_at: None,
            ends_at: None,
            timezone: None,
        })
        .await
        .unwrap();
    let TripOperationResult::Trip(created_trip) = created_trip else {
        panic!("expected trip result");
    };
    let trip_id = created_trip.trip_id.to_string();
    let options = host.memory_scope_options().await.unwrap();
    assert_eq!(options[0].scope_kind, None);
    assert_eq!(options[1].scope_kind, Some(MemoryScopeKind::Global));
    let project = options
        .iter()
        .find(|option| option.scope_kind == Some(MemoryScopeKind::Project))
        .expect("default project scope");
    let trip = options
        .iter()
        .find(|option| option.scope_kind == Some(MemoryScopeKind::Trip))
        .expect("trip scope");
    assert_eq!(trip.scope_id.as_deref(), Some(trip_id.as_str()));
    assert_eq!(trip.name.as_deref(), Some("Osaka"));
    assert!(options
        .iter()
        .all(|option| option.scope_kind != Some(MemoryScopeKind::Session)));

    let project_item = host
        .capture_memory(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Preference,
                "Prefers quiet hotels".to_owned(),
                MemoryProvenance::UserAuthored,
                clock.now().unwrap(),
            )
            .with_scope(MemoryScopeKind::Project, project.scope_id.clone()),
        )
        .await
        .unwrap();
    assert_eq!(project_item.scope_kind, MemoryScopeKind::Project);
    assert_eq!(project_item.kind, MemoryKind::Preference);
    let project_matches = host
        .search_memory(
            MemoryQuery::new("quiet".to_owned(), 5)
                .unwrap()
                .with_scope(MemoryScopeKind::Project, project.scope_id.clone()),
        )
        .await
        .unwrap();
    assert!(project_matches
        .iter()
        .any(|hit| hit.item.memory_id == project_item.memory_id));

    let secret = host
        .capture_memory(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Note,
                "Door code stored behind vault reference".to_owned(),
                MemoryProvenance::UserAuthored,
                clock.now().unwrap(),
            )
            .with_scope(MemoryScopeKind::Trip, Some(trip_id))
            .with_sensitivity(MemorySensitivity::SecretRef)
            .with_source_ref(Some("vault:entry-1".to_owned())),
        )
        .await
        .unwrap();
    assert_eq!(secret.sensitivity, MemorySensitivity::SecretRef);
    assert_eq!(secret.source_ref.as_deref(), Some("vault:entry-1"));
    let missing_source = host
        .capture_memory(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Note,
                "Invalid secret without reference".to_owned(),
                MemoryProvenance::UserAuthored,
                clock.now().unwrap(),
            )
            .with_sensitivity(MemorySensitivity::SecretRef),
        )
        .await;
    assert!(missing_source.is_err());
    let other_agent = did("did:web:other.example");
    assert!(matches!(
        host.capture_memory(MemoryDraft::new(
            other_agent,
            MemoryKind::Fact,
            "Wrong agent".to_owned(),
            MemoryProvenance::UserAuthored,
            clock.now().unwrap(),
        ))
        .await,
        Err(agent_host::HostError::Denied)
    ));
}
