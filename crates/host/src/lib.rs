//! 桌面宿主的组合根：把应用用例接到本地 SQLite、审计、授权、技能与模型适配器上。
//!
//! Tauri 或其它本地宿主只依赖本 crate，不直接访问存储、授权或供应商适配器。授权策略由
//! 宿主提供，模型与工具请求都经过同一 `AgentAuthorizer` 端口并写入审计链。

mod guard;
pub mod hook_config;
mod mcp_service;
mod memory;
mod model_setup;
mod projects;
mod question_service;
mod questions;
#[cfg(target_os = "macos")]
mod sandbox;
#[cfg(target_os = "macos")]
mod scripts;
mod session_recall;
mod skill_service;
mod terminal;
mod terminal_service;
mod trip_service;
mod trips;
#[cfg(unix)]
mod user_hooks;
mod workspace;
mod workspace_service;

pub use model_setup::{assemble_model, ModelAssembly, ModelSetup, DEFAULT_INSTRUCTIONS};
pub use terminal::{TerminalError, TerminalOpened, TerminalSnapshot, TerminalStatus};
pub use trips::{trip_contract, trip_error_ipc, TripContract, TripDossier};
pub use workspace::{WorkspaceEntry, WorkspaceError, WorkspaceFile};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use agent_app::agent::{AgentLoop, AgentLoopConfig, Cancellation, TurnOutcome, TurnRequest};
use agent_app::authorization::{
    AgentAuthorizer, AuthorizationError, ModelRequestAuthorization, ToolCallAuthorization,
};
use agent_app::hooks::Hooks;
use agent_app::mcp::{AgentMcpContext, McpServerStatus, McpToolRoute};
use agent_app::memory::{
    MemoryDraft, MemoryExtractor, MemoryRetrievalService, MemoryService, MemoryServiceError,
};
use agent_app::skill::{
    LoadedSkill, SkillCatalog, SkillDiscoveryError, SkillLoadError, SkillResolveError, SkillRoot,
    SkillSource,
};
use agent_app::trip::{
    TripOperation, TripOperationResult, TripService, TripServiceError, MAX_TRIP_QUERY_LIMIT,
};
use agent_app::{
    Invocation, ToolContext, ToolEffect, ToolExecutor, ToolRegistry, INVALID_ARGUMENTS, TIMEOUT,
    TOOL_FAILED, UNKNOWN_TOOL,
};
#[cfg(feature = "wasm-plugins")]
use agent_app::{OUTPUT_TOO_LARGE, UNKNOWN_OUTCOME};
use agent_core::audit::{
    AuditCorrelation, AuditEventBody, AuditEventError, AuditStoreError, AuditSubject,
};
use agent_core::conversation::{
    CompactionCheckpoint, ConversationMessage, ConversationScope, ConversationStore,
    ConversationStoreError, DispatchJournal, DispatchRecord, Execution, ToolOutcome, TurnInput,
};
use agent_core::credentials::{CredentialError, CredentialProxy, CredentialReference};
use agent_core::identity::{
    AgentDid, ConversationId, DeviceId, ExecutionId, ProjectId, QuestionId, TaskId, UserId,
};
use agent_core::memory::{
    MemoryId, MemoryItem, MemoryMaintenanceJob, MemoryMatch, MemoryQuery, MemoryScopeKind,
    MemorySensitivity,
};
use agent_core::model::{ModelProvider, ModelRequest, ModelStreamObserver, ModelToolDefinition};
use agent_core::project::{
    Project, ProjectStatus, ProjectStore, ProjectStoreError, SessionAssignment, SessionFilter,
    SessionRole, SessionSummary,
};
use agent_core::question::{QuestionAnswer, QuestionStore, QuestionStoreError, UserQuestion};
use agent_core::question_batch::{BatchAnswers, QuestionBatch, QuestionBatchStore};
use agent_core::security::approval::{ApprovalError, VerifiedApproval};
use agent_core::security::grants::{GrantId, GrantStore};
use agent_core::security::policy::{LocalPolicy, PolicyEvaluation, SubjectTrust, VerifiedPlugin};
use agent_core::security::{
    ActionDestination, ActionId, ActionPlugin, DataScope, HttpsEndpoint, PermissionMode,
    PermissionModeHandle, PolicyDecision, PreparedAction,
};
use agent_core::skill::{SkillId, SkillMetadata, SkillScope};
use agent_core::trip::{Trip, TripId, MAX_TRIP_LIST_LIMIT};
use agent_infra::audit::SqliteAuditLog;
use agent_infra::credentials::CredentialSecretStore;
use agent_infra::grants::SqliteGrantStore;
use agent_infra::local::SqliteAgentStore;
use agent_infra::mcp::{
    McpCapabilityKind, McpCatalogEvent, McpConnectionState, McpError, McpLoadedRemoteSkill,
    McpManager, McpPromptResult, McpRemoteSkillFileContent, McpResourceContent, McpServerCatalog,
    McpServerConfig, McpServerId, McpToolContent, McpToolOutput, McpTransportError,
    McpTransportFactory,
};
use agent_infra::mcp_transport::InfraMcpTransportFactory;
use agent_infra::model::{ChatCompletionsProvider, ModelTransport, ModelTransportError};
#[cfg(feature = "wasm-plugins")]
use agent_infra::wasm::{normalize_output, WasmError, WasmLimits, WasmModule};
use agent_plugin_sdk::manifest::PluginManifest;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::json;
use thiserror::Error;
use uuid::Uuid;

use crate::guard::{
    prepare_policy_action, AuthorizationFlow, EffectGuard, HostActionIdentity, HostActionRequest,
};

type Clock = Arc<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync>;
type StoreClock = Box<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync>;

#[derive(Debug, Error)]
pub enum HostError {
    #[error(transparent)]
    Conversation(#[from] ConversationStoreError),
    #[error(transparent)]
    Project(#[from] ProjectStoreError),
    #[error(transparent)]
    Question(#[from] QuestionStoreError),
    #[error(transparent)]
    Loop(#[from] agent_app::agent::AgentLoopError),
    #[error(transparent)]
    Memory(#[from] MemoryServiceError),
    #[error(transparent)]
    Trip(#[from] TripServiceError),
    #[error(transparent)]
    SkillDiscovery(#[from] SkillDiscoveryError),
    #[error(transparent)]
    SkillResolve(#[from] SkillResolveError),
    #[error(transparent)]
    SkillLoad(#[from] SkillLoadError),
    #[error(transparent)]
    Audit(#[from] AuditStoreError),
    #[error(transparent)]
    Grants(#[from] agent_core::security::grants::GrantError),
    #[error("trusted time is unavailable")]
    ClockUnavailable,
    #[error("the host policy is unavailable or invalid")]
    PolicyUnavailable,
    #[error("the host configuration is invalid")]
    InvalidConfig,
    #[error(transparent)]
    Mcp(#[from] McpError),
    #[error(transparent)]
    Workspace(#[from] WorkspaceError),
    #[error(transparent)]
    Terminal(#[from] TerminalError),
    #[error("the action was denied by policy or approval")]
    Denied,
}

/// 可信审批端口。桌面宿主用平台 verifier 与界面实现；测试用本地 fake 实现。
///
/// 端口只返回已绑定同一动作与当前策略的 `VerifiedApproval`；宿主随后签发并消费一次性
/// 授权。每次 L2 请求都需要一次有效审批（后续可扩展为有界次数的会话审批）。
#[async_trait]
pub trait ActionApprover: Send + Sync {
    async fn verify(
        &self,
        action: &PreparedAction,
        evaluation: &PolicyEvaluation,
        lifetime: chrono::TimeDelta,
        max_uses: u8,
    ) -> Result<VerifiedApproval, ApprovalError>;
}

/// MCP 配置与传输/密钥来源。未注入传输时使用内置 HTTP/stdio 工厂；默认不连接任何服务器。
#[derive(Default)]
pub struct McpSetup {
    pub servers: Vec<McpServerConfig>,
    pub transport: Option<Arc<dyn McpTransportFactory>>,
    pub secrets: Option<Arc<dyn CredentialSecretStore>>,
}

/// 宿主的本地配置。每个数据库使用独立文件；技能根由宿主显式给出。
/// 桌面端在接纳输入前向用户确认的项目归属；`None` 表示显式 Inbox。
///
/// 宿主在回合快照后比对该值，不一致时拒绝输入与 Hook 加载，避免确认后归属变更。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfirmedProject(pub Option<ProjectId>);

pub use agent_app::project::ProjectDraft;

pub struct HostConfig {
    pub agent_did: AgentDid,
    pub owner: UserId,
    pub device_id: DeviceId,
    /// 桌面应用数据目录；用户级 hook 设置与信任记录都存放在这里。
    pub data_directory: PathBuf,
    pub conversation_database: PathBuf,
    pub audit_database: PathBuf,
    pub grant_database: PathBuf,
    /// 工作区根目录。配置后注册 `write_file` 工具，宿主只允许写入该目录。
    pub workspace_root: Option<PathBuf>,
    /// 当前桌面权限模式；工作区写入执行器和审批路由共享同一选择。
    pub permission_mode: PermissionModeHandle,
    pub skill_roots: Vec<SkillRoot>,
    pub policy_document: Option<String>,
    /// L2 模型请求的目标端点；进入动作绑定与策略评估。
    pub model_destination: HttpsEndpoint,
    pub instructions: String,
    pub loop_config: AgentLoopConfig,
    pub approver: Arc<dyn ActionApprover>,
    /// 配置化模型请求的凭据绑定；提供后宿主自行构造 provider 并走凭据代理。
    pub model_credential: Option<ModelCredential>,
    /// 已配置的本地 Wasm 工具；每个工具声明策略动作、资源与制品。
    pub wasm_tools: Vec<WasmToolSetup>,
    /// 可声明 hook 的插件来源；每个来源解析清单中的 hooks 文件并按清单能力过滤。
    pub plugin_hooks: Vec<PluginHookSource>,
    /// 网络工具使用的宿主传输；含 destination 的 Wasm 工具需要它。
    pub http_transport: Option<Arc<dyn HttpTransport>>,
    /// 已配置的 MCP 服务器与连接依赖。
    pub mcp: McpSetup,
}

/// 生产 HTTPS 传输：禁止重定向、仅 TLS、请求超时由调用方给定。
pub struct ReqwestHttpTransport {
    client: reqwest::Client,
}

impl ReqwestHttpTransport {
    pub fn new() -> Result<Self, HostError> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|_| HostError::InvalidConfig)?;
        Ok(Self { client })
    }
}

#[async_trait]
impl HttpTransport for ReqwestHttpTransport {
    async fn post(
        &self,
        destination: &HttpsEndpoint,
        body: Vec<u8>,
        timeout: Duration,
    ) -> Result<Vec<u8>, ()> {
        let response = self
            .client
            .post(destination.as_str())
            .timeout(timeout)
            .body(body)
            .send()
            .await
            .map_err(|_| ())?;
        if !response.status().is_success() {
            return Err(());
        }
        response
            .bytes()
            .await
            .map(|bytes| bytes.to_vec())
            .map_err(|_| ())
    }
}

/// 宿主中介的 HTTPS 传输：模块本身没有网络权限，只有已授权的目标可被发送。
#[async_trait]
pub trait HttpTransport: Send + Sync {
    async fn post(
        &self,
        destination: &HttpsEndpoint,
        body: Vec<u8>,
        timeout: Duration,
    ) -> Result<Vec<u8>, ()>;
}

/// 可声明 hook 的插件来源：插件目录与已解析清单；hooks 文件路径相对插件目录解析。
#[derive(Debug, Clone)]
pub struct PluginHookSource {
    pub directory: PathBuf,
    pub manifest: PluginManifest,
}

/// 一个 Wasm 工具的注册参数；制品摘要与清单由宿主提供并参与策略评估。
pub struct WasmToolSetup {
    pub definition: ModelToolDefinition,
    pub action: ActionId,
    pub resource: String,
    /// 读取类工具为 ReadOnly；网络/修改类工具必须声明 SideEffecting。
    pub effect: ToolEffect,
    /// 网络工具的授权目标；None 表示仅本地执行。
    pub destination: Option<HttpsEndpoint>,
    pub artifact: ActionPlugin,
    pub manifest: PluginManifest,
    pub module_bytes: Vec<u8>,
}

pub struct ModelCredential {
    pub reference: CredentialReference,
    pub proxy: Arc<dyn CredentialProxy>,
    pub model_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryScopeOption {
    pub scope_kind: Option<MemoryScopeKind>,
    pub scope_id: Option<String>,
    pub name: Option<String>,
}

pub struct DesktopHost {
    config: HostConfig,
    store: SqliteAgentStore,
    audit: Arc<SqliteAuditLog<StoreClock>>,
    grants: Arc<SqliteGrantStore<StoreClock>>,
    skills: RwLock<SkillCatalog>,
    policy: Arc<LocalPolicy>,
    provider: Arc<dyn ModelProvider>,
    clock: Clock,
    approver: Arc<dyn ActionApprover>,
    tools: Mutex<ToolRegistry>,
    workspace: workspace::WorkspaceResolver,
    /// 每回合快照的插件 hook 来源；替换后下一回合生效。
    plugin_hooks: RwLock<Vec<PluginHookSource>>,
    wasm_plugins: HashMap<String, WasmPluginPolicy>,
    mcp: Arc<McpManager>,
    /// 已注册 MCP 工具名到策略 destination 的映射；目录同步时整体替换。
    mcp_tools: Mutex<HashMap<String, ActionDestination>>,
    terminals: Mutex<terminal::TerminalRegistry>,
    memory_worker: Arc<MemoryMaintenanceWorker>,
}

struct MemoryMaintenanceWorker {
    store: SqliteAgentStore,
    agent_did: AgentDid,
    clock: Clock,
    max_candidates: usize,
    extractor: Option<Arc<dyn MemoryExtractor>>,
    running: AtomicBool,
}

impl MemoryMaintenanceWorker {
    fn start(self: &Arc<Self>) {
        if self
            .running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let worker = Arc::clone(self);
        tokio::spawn(async move {
            worker.run().await;
            worker.running.store(false, Ordering::Release);
        });
    }

    async fn run(&self) {
        while let Some(now) = (self.clock)() {
            let job = match self
                .store
                .claim_memory_maintenance(&self.agent_did, now)
                .await
            {
                Ok(Some(job)) => job,
                Ok(None) | Err(_) => break,
            };
            let result = self.process(&job).await;
            let finish_now = (self.clock)().unwrap_or(now);
            let error = result.err().map(|error| error.to_string());
            let _ = self
                .store
                .finish_memory_maintenance(job.job_id, finish_now, error.as_deref())
                .await;
        }
    }

    async fn process(&self, job: &MemoryMaintenanceJob) -> Result<(), MemoryServiceError> {
        let service = MemoryService::new(&self.store);
        service
            .extract_candidates_from_summary(
                &job.request.agent_did,
                job.request.checkpoint_id,
                &job.request.summary,
                job.request.created_at,
                self.max_candidates,
                self.extractor.as_deref(),
            )
            .await?;
        service
            .consolidate(&job.request.agent_did, job.request.created_at, 100)
            .await?;
        Ok(())
    }
}

struct WasmPluginPolicy {
    artifact: ActionPlugin,
    manifest: PluginManifest,
    destination: Option<HttpsEndpoint>,
}

/// 工作区工具清单：`open` 注册与每回合绑定共用同一份定义，替换失败即视为配置错误，
/// 也避免按名称替换时误伤同名插件工具。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkspaceToolKind {
    List,
    Read,
    Glob,
    Grep,
    Write,
    #[cfg(target_os = "macos")]
    ListScripts,
    #[cfg(target_os = "macos")]
    RunScript,
}

impl WorkspaceToolKind {
    /// 工作区工具仅在配置了默认根时注册；脚本工具还要求 macOS。
    fn configured(has_default_root: bool) -> Vec<Self> {
        if !has_default_root {
            return Vec::new();
        }
        #[cfg(target_os = "macos")]
        {
            vec![
                Self::List,
                Self::Read,
                Self::Glob,
                Self::Grep,
                Self::Write,
                Self::ListScripts,
                Self::RunScript,
            ]
        }
        #[cfg(not(target_os = "macos"))]
        {
            vec![Self::List, Self::Read, Self::Glob, Self::Grep, Self::Write]
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::List => workspace::WORKSPACE_LIST_TOOL,
            Self::Read => workspace::WORKSPACE_READ_TOOL,
            Self::Glob => workspace::WORKSPACE_GLOB_TOOL,
            Self::Grep => workspace::WORKSPACE_GREP_TOOL,
            Self::Write => workspace::WRITE_FILE_TOOL,
            #[cfg(target_os = "macos")]
            Self::ListScripts => scripts::LIST_SCRIPTS_TOOL,
            #[cfg(target_os = "macos")]
            Self::RunScript => scripts::RUN_SCRIPT_TOOL,
        }
    }

    fn action(self) -> &'static str {
        match self {
            Self::List => workspace::WORKSPACE_LIST_ACTION,
            Self::Read => workspace::WORKSPACE_READ_ACTION,
            Self::Glob => workspace::WORKSPACE_GLOB_ACTION,
            Self::Grep => workspace::WORKSPACE_GREP_ACTION,
            Self::Write => workspace::WRITE_FILE_ACTION,
            #[cfg(target_os = "macos")]
            Self::ListScripts => scripts::LIST_SCRIPTS_ACTION,
            #[cfg(target_os = "macos")]
            Self::RunScript => scripts::RUN_SCRIPT_ACTION,
        }
    }

    fn resource(self) -> &'static str {
        match self {
            Self::List => workspace::WORKSPACE_LIST_RESOURCE,
            Self::Read => workspace::WORKSPACE_READ_RESOURCE,
            Self::Glob | Self::Grep => workspace::WORKSPACE_SEARCH_RESOURCE,
            Self::Write => workspace::WRITE_FILE_RESOURCE,
            #[cfg(target_os = "macos")]
            Self::ListScripts => scripts::LIST_SCRIPTS_RESOURCE,
            #[cfg(target_os = "macos")]
            Self::RunScript => scripts::RUN_SCRIPT_RESOURCE,
        }
    }

    fn definition(self) -> ModelToolDefinition {
        match self {
            Self::List => workspace::workspace_list_definition(),
            Self::Read => workspace::workspace_read_definition(),
            Self::Glob => workspace::workspace_glob_definition(),
            Self::Grep => workspace::workspace_grep_definition(),
            Self::Write => workspace::write_file_definition(),
            #[cfg(target_os = "macos")]
            Self::ListScripts => scripts::list_scripts_definition(),
            #[cfg(target_os = "macos")]
            Self::RunScript => scripts::run_script_definition(),
        }
    }

    fn effect(self) -> ToolEffect {
        match self {
            Self::List | Self::Read | Self::Glob | Self::Grep => ToolEffect::ReadOnly,
            Self::Write => ToolEffect::SideEffecting,
            #[cfg(target_os = "macos")]
            Self::ListScripts => ToolEffect::ReadOnly,
            #[cfg(target_os = "macos")]
            Self::RunScript => ToolEffect::SideEffecting,
        }
    }

    fn executor(
        self,
        workspace: workspace::WorkspaceBinding,
        config: &HostConfig,
    ) -> Arc<dyn ToolExecutor> {
        match self {
            Self::List => Arc::new(workspace::WorkspaceReadExecutor::new(
                workspace,
                workspace::WorkspaceReadTool::List,
                config.loop_config.max_tool_output_bytes,
            )),
            Self::Read => Arc::new(workspace::WorkspaceReadExecutor::new(
                workspace,
                workspace::WorkspaceReadTool::Read,
                config.loop_config.max_tool_output_bytes,
            )),
            Self::Glob => Arc::new(workspace::WorkspaceReadExecutor::new(
                workspace,
                workspace::WorkspaceReadTool::Glob,
                config.loop_config.max_tool_output_bytes,
            )),
            Self::Grep => Arc::new(workspace::WorkspaceReadExecutor::new(
                workspace,
                workspace::WorkspaceReadTool::Grep,
                config.loop_config.max_tool_output_bytes,
            )),
            Self::Write => Arc::new(workspace::WorkspaceFileExecutor::new(
                workspace,
                config.permission_mode.clone(),
            )),
            #[cfg(target_os = "macos")]
            Self::ListScripts => Arc::new(scripts::ListScriptsExecutor::new(workspace)),
            #[cfg(target_os = "macos")]
            Self::RunScript => Arc::new(scripts::ScriptExecutor::new(
                workspace,
                config.permission_mode.clone(),
                config.loop_config.max_tool_output_bytes,
            )),
        }
    }

    fn register(
        self,
        tools: &mut ToolRegistry,
        workspace: workspace::WorkspaceBinding,
        config: &HostConfig,
    ) -> Result<(), HostError> {
        let action =
            ActionId::try_from(self.action().to_owned()).map_err(|_| HostError::InvalidConfig)?;
        tools
            .register(
                self.definition(),
                action,
                self.resource().to_owned(),
                self.effect(),
                self.executor(workspace, config),
            )
            .map_err(|_| HostError::InvalidConfig)
    }
}

impl DesktopHost {
    pub fn open(
        config: HostConfig,
        provider: Option<Arc<dyn ModelProvider>>,
        clock: Clock,
    ) -> Result<Self, HostError> {
        let plugin_hook_sources = config.plugin_hooks.clone();
        let policy = Arc::new(LocalPolicy::load(config.policy_document.as_deref()));
        if policy.revision().is_none() {
            return Err(HostError::PolicyUnavailable);
        }
        // 未编译 Wasm 运行时（wasm-plugins 关闭）时拒绝带 Wasm 工具的配置，
        // 避免调用方误以为工具已可用。
        #[cfg(not(feature = "wasm-plugins"))]
        if !config.wasm_tools.is_empty() {
            return Err(HostError::InvalidConfig);
        }
        let default_root = match &config.workspace_root {
            Some(root) => Some(workspace::canonical_root(root)?),
            None => None,
        };
        let store = SqliteAgentStore::open(&config.conversation_database)?;
        // 单进程桌面宿主：启动时回收上一进程遗留的 running 执行，避免永久阻塞重试。
        let recovery_clock = clock();
        let now = recovery_clock.ok_or(HostError::InvalidConfig)?;
        store.recover_interrupted_blocking(now)?;
        if let Some(root) = &default_root {
            let projects = store.list_projects_blocking(&config.agent_did)?;
            let default_id = store
                .default_project_blocking(&config.agent_did)?
                .map(|project| project.project_id);
            workspace::validate_no_overlap(root, &projects, default_id)?;
        }
        let default_workspace = default_root
            .as_ref()
            .map(|root| {
                root.to_str()
                    .map(str::to_owned)
                    .ok_or(WorkspaceError::InvalidPath)
            })
            .transpose()?;
        store.ensure_default_project_blocking(
            &config.agent_did,
            default_workspace.as_deref(),
            now,
        )?;
        let audit = Arc::new(SqliteAuditLog::open(
            &config.audit_database,
            store_clock(&clock),
        )?);
        let grants = Arc::new(SqliteGrantStore::open(
            &config.grant_database,
            store_clock(&clock),
        )?);
        grants
            .activate_policy(policy.revision().ok_or(HostError::PolicyUnavailable)?)
            .map_err(|_| HostError::PolicyUnavailable)?;
        let skills = SkillCatalog::discover(config.skill_roots.clone())?;
        let mcp_factory: Arc<dyn McpTransportFactory> = match config.mcp.transport.clone() {
            Some(factory) => factory,
            None => {
                Arc::new(InfraMcpTransportFactory::new().map_err(|_| HostError::InvalidConfig)?)
            }
        };
        let mcp = Arc::new(McpManager::new(mcp_factory, config.mcp.secrets.clone()));
        for server in &config.mcp.servers {
            mcp.add_server(server.clone())?;
        }
        let approver = Arc::clone(&config.approver);
        let provider = match provider {
            Some(provider) => provider,
            None => {
                let credential = config
                    .model_credential
                    .as_ref()
                    .ok_or(HostError::InvalidConfig)?;
                let transport = HostModelTransport {
                    owner: config.owner,
                    agent_did: config.agent_did.clone(),
                    device: config.device_id,
                    policy: Arc::clone(&policy),
                    audit: Arc::clone(&audit),
                    grants: Arc::clone(&grants),
                    approver: Arc::clone(&approver),
                    proxy: Arc::clone(&credential.proxy),
                    reference: credential.reference.clone(),
                };
                Arc::new(ChatCompletionsProvider::new(
                    transport,
                    credential.model_name.clone(),
                ))
            }
        };
        let workspace_resolver =
            workspace::WorkspaceResolver::new(store.clone(), default_root.clone());
        let mut tools = ToolRegistry::builtin(&config.loop_config);
        let trip_read_action = ActionId::try_from(trips::TRIP_READ_ACTION.to_owned())
            .map_err(|_| HostError::InvalidConfig)?;
        tools
            .register(
                trips::trip_list_definition(),
                trip_read_action.clone(),
                trips::TRIP_LIST_RESOURCE.to_owned(),
                ToolEffect::ReadOnly,
                Arc::new(trips::TripExecutor::new(
                    store.clone(),
                    trips::TripTool::List,
                )),
            )
            .map_err(|_| HostError::InvalidConfig)?;
        tools
            .register(
                trips::trip_get_definition(),
                trip_read_action,
                trips::TRIP_DOSSIER_RESOURCE.to_owned(),
                ToolEffect::ReadOnly,
                Arc::new(trips::TripExecutor::new(
                    store.clone(),
                    trips::TripTool::Get,
                )),
            )
            .map_err(|_| HostError::InvalidConfig)?;
        let session_read_action =
            ActionId::try_from(session_recall::SESSION_READ_ACTION.to_owned())
                .map_err(|_| HostError::InvalidConfig)?;
        for (definition, tool) in [
            (
                session_recall::session_search_definition(),
                session_recall::SessionTool::Search,
            ),
            (
                session_recall::session_get_definition(),
                session_recall::SessionTool::Get,
            ),
        ] {
            tools
                .register(
                    definition,
                    session_read_action.clone(),
                    session_recall::SESSION_HISTORY_RESOURCE.to_owned(),
                    ToolEffect::ReadOnly,
                    Arc::new(session_recall::SessionRecallExecutor::new(
                        store.clone(),
                        tool,
                    )),
                )
                .map_err(|_| HostError::InvalidConfig)?;
        }
        let trip_write_action = ActionId::try_from(trips::TRIP_WRITE_ACTION.to_owned())
            .map_err(|_| HostError::InvalidConfig)?;
        tools
            .register(
                trips::trip_update_definition(),
                trip_write_action,
                trips::TRIP_DOSSIER_RESOURCE.to_owned(),
                ToolEffect::SideEffecting,
                Arc::new(trips::TripExecutor::new(
                    store.clone(),
                    trips::TripTool::Update,
                )),
            )
            .map_err(|_| HostError::InvalidConfig)?;
        let question_action = ActionId::try_from(questions::ASK_QUESTION_ACTION.to_owned())
            .map_err(|_| HostError::InvalidConfig)?;
        tools
            .register(
                questions::ask_question_definition(),
                question_action,
                questions::ASK_QUESTION_RESOURCE.to_owned(),
                ToolEffect::SideEffecting,
                Arc::new(questions::AskQuestionExecutor::new(
                    store.clone(),
                    Arc::clone(&clock),
                )),
            )
            .map_err(|_| HostError::InvalidConfig)?;
        // 注册与每回合绑定共用同一份工作区工具清单；占位执行器未绑定回合快照，拒绝执行。
        let workspace_binding = workspace::WorkspaceBinding::unbound(workspace_resolver.clone());
        for tool in WorkspaceToolKind::configured(default_root.is_some()) {
            tool.register(&mut tools, workspace_binding.clone(), &config)?;
        }
        #[cfg(feature = "wasm-plugins")]
        let wasm_plugins = {
            let mut wasm_plugins = HashMap::new();
            for setup in &config.wasm_tools {
                let executor: Arc<dyn ToolExecutor> = match &setup.destination {
                    Some(destination) => Arc::new(HostNetworkExecutor {
                        destination: destination.clone(),
                        transport: Arc::clone(
                            config
                                .http_transport
                                .as_ref()
                                .ok_or(HostError::InvalidConfig)?,
                        ),
                        timeout: config.loop_config.tool_call_timeout,
                        max_output: config.loop_config.max_tool_output_bytes,
                    }),
                    None => {
                        let module =
                            WasmModule::compile(&setup.module_bytes, WasmLimits::default())
                                .map_err(|_| HostError::InvalidConfig)?;
                        Arc::new(HostWasmExecutor {
                            module,
                            timeout: config.loop_config.tool_call_timeout,
                            max_output: config.loop_config.max_tool_output_bytes,
                        })
                    }
                };
                tools
                    .register(
                        setup.definition.clone(),
                        setup.action.clone(),
                        setup.resource.clone(),
                        setup.effect,
                        executor,
                    )
                    .map_err(|_| HostError::InvalidConfig)?;
                wasm_plugins.insert(
                    setup.definition.name.clone(),
                    WasmPluginPolicy {
                        artifact: setup.artifact.clone(),
                        manifest: setup.manifest.clone(),
                        destination: setup.destination.clone(),
                    },
                );
            }
            wasm_plugins
        };
        #[cfg(not(feature = "wasm-plugins"))]
        let wasm_plugins = HashMap::new();
        let memory_worker = Arc::new(MemoryMaintenanceWorker {
            store: store.clone(),
            agent_did: config.agent_did.clone(),
            clock: Arc::clone(&clock),
            max_candidates: config.loop_config.max_extracted_memory_candidates,
            extractor: config.loop_config.memory_extractor.clone(),
            running: AtomicBool::new(false),
        });
        Ok(Self {
            config,
            store,
            audit,
            grants,
            skills: RwLock::new(skills),
            policy,
            provider,
            clock,
            approver,
            tools: Mutex::new(tools),
            workspace: workspace_resolver,
            plugin_hooks: RwLock::new(plugin_hook_sources),
            wasm_plugins,
            mcp,
            mcp_tools: Mutex::new(HashMap::new()),
            terminals: Mutex::new(terminal::TerminalRegistry::new()),
            memory_worker,
        })
    }

    pub fn agent_did(&self) -> &AgentDid {
        &self.config.agent_did
    }

    /// 一次完整的回合：接纳输入、策略授权、模型/工具循环、提交与审计。
    pub async fn run_turn(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        input: TurnInput,
        cancellation: &Cancellation,
    ) -> Result<TurnOutcome, HostError> {
        self.run_turn_inner(scope, request_id, input, cancellation, None, None)
            .await
    }

    /// 以用户确认的项目归属运行回合；归属与回合快照不一致时在加载 Hook 与接纳输入前拒绝。
    pub async fn run_turn_confirmed(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        input: TurnInput,
        cancellation: &Cancellation,
        confirmed: ConfirmedProject,
    ) -> Result<TurnOutcome, HostError> {
        self.run_turn_inner(
            scope,
            request_id,
            input,
            cancellation,
            None,
            Some(confirmed),
        )
        .await
    }

    /// 以用户确认的项目归属运行回合，同时把模型文本增量转发给观察者。
    pub async fn run_turn_confirmed_streaming(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        input: TurnInput,
        cancellation: &Cancellation,
        confirmed: ConfirmedProject,
        observer: &dyn ModelStreamObserver,
    ) -> Result<TurnOutcome, HostError> {
        self.run_turn_inner(
            scope,
            request_id,
            input,
            cancellation,
            Some(observer),
            Some(confirmed),
        )
        .await
    }

    /// 运行一个回合，并把模型读取路径中的临时文本增量转发给观察者。
    pub async fn run_turn_streaming(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        input: TurnInput,
        cancellation: &Cancellation,
        observer: &dyn ModelStreamObserver,
    ) -> Result<TurnOutcome, HostError> {
        self.run_turn_inner(scope, request_id, input, cancellation, Some(observer), None)
            .await
    }

    async fn run_turn_inner(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        input: TurnInput,
        cancellation: &Cancellation,
        observer: Option<&dyn ModelStreamObserver>,
        confirmed: Option<ConfirmedProject>,
    ) -> Result<TurnOutcome, HostError> {
        let now = self.now()?;
        if self.config.loop_config.memory_extraction_enabled {
            self.memory_worker.start();
        }
        // 回合开始时固定归属与工作区根；确认记录不一致时不加载 Hook、不接纳输入。
        let snapshot = self.workspace.snapshot(scope).await?;
        if let Some(confirmed) = confirmed {
            if confirmed.0 != snapshot.assignment.project_id {
                return Err(WorkspaceError::Changed.into());
            }
        }
        // 在一回合开始时固定技能目录快照，避免刷新与回合内加载交错。
        let skills = self
            .skills
            .read()
            .map_err(|_| HostError::InvalidConfig)?
            .clone();
        let mut tools = self
            .tools
            .lock()
            .map_err(|_| HostError::InvalidConfig)?
            .clone();
        if snapshot.assignment.role == SessionRole::Worker {
            tools.remove(questions::ASK_QUESTION_TOOL);
        }
        let binding = workspace::WorkspaceBinding::pinned(self.workspace.clone(), snapshot.clone());
        self.bind_turn_workspace(&mut tools, &binding)?;
        let mut tool_destinations: HashMap<String, ActionDestination> = self
            .wasm_plugins
            .iter()
            .map(|(name, plugin)| {
                let destination = match &plugin.destination {
                    Some(endpoint) => ActionDestination::Https(endpoint.clone()),
                    None => ActionDestination::Local,
                };
                (name.clone(), destination)
            })
            .collect();
        if let Ok(mcp_tools) = self.mcp_tools.lock() {
            tool_destinations.extend(
                mcp_tools
                    .iter()
                    .map(|(name, dest)| (name.clone(), dest.clone())),
            );
        }
        let authorizer = PolicyAuthorizer {
            guard: EffectGuard::new(
                self.policy.as_ref(),
                self.audit.as_ref(),
                self.grants.as_ref(),
                self.approver.as_ref(),
            ),
            wasm_plugins: &self.wasm_plugins,
            tool_destinations: &tool_destinations,
            config: &self.config,
        };
        // 权限模式由宿主统一持有；每轮循环都读取共享句柄的实时值再注入模型上下文。
        let mut loop_config = self.config.loop_config.clone();
        loop_config.permission_mode = self.config.permission_mode.clone();
        let hooks = self
            .prepare_hooks(
                scope,
                request_id,
                snapshot.canonical_root.as_deref(),
                &binding,
            )
            .await?;
        let agent_loop = AgentLoop::with_dispatch(
            self.provider.as_ref(),
            &self.store,
            &self.store,
            &skills,
            &authorizer,
            loop_config,
            tools,
            Some(&self.store),
        )
        .with_trips(&self.store)
        .with_memory_maintenance(&self.store)
        .with_hooks(hooks);
        let agent_loop = match observer {
            Some(observer) => agent_loop.with_model_stream(observer),
            None => agent_loop,
        };
        let outcome = agent_loop
            .run_turn(
                TurnRequest {
                    scope,
                    device_id: self.config.device_id,
                    request_id,
                    input,
                    instructions: &self.config.instructions,
                    now,
                },
                cancellation,
            )
            .await?;
        if self.config.loop_config.memory_extraction_enabled {
            self.memory_worker.start();
        }
        Ok(outcome)
    }

    /// 替换插件 hook 来源；被禁用或移除的插件在下一回合不再注册其 hook。
    pub fn replace_plugin_hooks(&self, plugins: Vec<PluginHookSource>) {
        *self
            .plugin_hooks
            .write()
            .unwrap_or_else(|error| error.into_inner()) = plugins;
    }

    /// 每回合快照用户与插件 hook 配置（设置与插件变更立即生效），并注册跳过条目的审计记录。
    /// 工作区根使用回合快照，避免 Hook 加载与工具执行使用不同目录。
    #[cfg(unix)]
    async fn prepare_hooks<'a>(
        &'a self,
        scope: &ConversationScope,
        request_id: Uuid,
        project_directory: Option<&Path>,
        binding: &workspace::WorkspaceBinding,
    ) -> Result<Hooks<'a>, HostError> {
        let mut outcome =
            hook_config::load_user_hooks(&self.config.data_directory, project_directory);
        let plugin_sources = self
            .plugin_hooks
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        for source in &plugin_sources {
            let plugin_outcome =
                hook_config::load_plugin_hooks(&source.directory, &source.manifest);
            outcome.hooks.extend(plugin_outcome.hooks);
            outcome.diagnostics.extend(plugin_outcome.diagnostics);
            outcome.skipped.extend(plugin_outcome.skipped);
        }
        if !outcome.skipped.is_empty() {
            let action_id = ActionId::try_from(user_hooks::HOOK_RUN_ACTION.to_owned())
                .map_err(|_| HostError::InvalidConfig)?;
            let subject = AuditSubject {
                owner: self.config.owner,
                agent_did: self.config.agent_did.clone(),
                device: Some(self.config.device_id),
                task: None,
            };
            let correlation = AuditCorrelation {
                request_id: Some(request_id),
                conversation_id: Some(scope.conversation_id),
                action_id: Some(action_id),
                ..AuditCorrelation::default()
            };
            user_hooks::record_skipped(
                self.audit.as_ref(),
                &subject,
                &correlation,
                &outcome.skipped,
            )?;
        }
        if outcome.hooks.is_empty() {
            return Ok(Hooks::new());
        }
        let runtime = Arc::new(user_hooks::UserHookRuntime::new(
            self.policy.as_ref(),
            self.audit.as_ref(),
            self.grants.as_ref(),
            self.approver.as_ref(),
            self.config.owner,
            self.config.agent_did.clone(),
            self.config.device_id,
            request_id,
            project_directory.map(Path::to_path_buf),
            Some(binding.clone()),
            self.config.permission_mode.get(),
        ));
        Ok(user_hooks::register(Hooks::new(), runtime, &outcome.hooks))
    }

    /// 非 Unix 平台暂无命令 hook 沙箱：保持零 hook 恒等。
    #[cfg(not(unix))]
    async fn prepare_hooks<'a>(
        &'a self,
        _scope: &ConversationScope,
        _request_id: Uuid,
        _project_directory: Option<&Path>,
        _binding: &workspace::WorkspaceBinding,
    ) -> Result<Hooks<'a>, HostError> {
        Ok(Hooks::new())
    }

    /// 把本回合固定的工作区快照绑定到全部已注册的工作区工具执行器。
    fn bind_turn_workspace(
        &self,
        tools: &mut ToolRegistry,
        binding: &workspace::WorkspaceBinding,
    ) -> Result<(), HostError> {
        for tool in WorkspaceToolKind::configured(self.config.workspace_root.is_some()) {
            if !tools.replace_executor(tool.name(), tool.executor(binding.clone(), &self.config)) {
                return Err(HostError::InvalidConfig);
            }
        }
        Ok(())
    }

    pub async fn history(
        &self,
        scope: &ConversationScope,
        before: Option<i64>,
        limit: u32,
    ) -> Result<Vec<ConversationMessage>, HostError> {
        Ok(self.store.history(scope, before, limit).await?)
    }

    pub async fn latest_execution(
        &self,
        scope: &ConversationScope,
    ) -> Result<Execution, HostError> {
        Ok(self.store.latest_execution(scope).await?)
    }

    /// 读取当前会话最新压缩 checkpoint；没有时返回 None，不加载历史消息。
    pub async fn latest_checkpoint(
        &self,
        scope: &ConversationScope,
    ) -> Result<Option<CompactionCheckpoint>, HostError> {
        Ok(self.store.latest_checkpoint(scope).await?)
    }

    /// 某次执行的全部派发记录（pending 与已确认），供恢复界面展示与解决。
    pub async fn dispatches(
        &self,
        scope: &ConversationScope,
        execution_id: ExecutionId,
    ) -> Result<Vec<DispatchRecord>, HostError> {
        Ok(DispatchJournal::dispatches(&self.store, scope, execution_id).await?)
    }

    /// 用用户确认的结果解决一个未决派发；未找到 pending 尝试时返回 StaleExecution。
    pub async fn resolve_dispatch(
        &self,
        scope: &ConversationScope,
        execution_id: ExecutionId,
        call_id: &str,
        outcome: ToolOutcome,
    ) -> Result<(), HostError> {
        let records = DispatchJournal::dispatches(&self.store, scope, execution_id).await?;
        let attempt = records
            .into_iter()
            .find(|record| record.outcome.is_none() && record.attempt.call_id == call_id)
            .map(|record| record.attempt)
            .ok_or(HostError::Conversation(
                ConversationStoreError::StaleExecution,
            ))?;
        DispatchJournal::finish_dispatch(&self.store, scope, &attempt, &outcome).await?;
        Ok(())
    }

    pub fn current_time(&self) -> Result<DateTime<Utc>, HostError> {
        self.now()
    }

    fn now(&self) -> Result<DateTime<Utc>, HostError> {
        (self.clock)().ok_or(HostError::ClockUnavailable)
    }
}

#[async_trait]
impl agent_app::session::SessionAssignments for DesktopHost {
    async fn session_assignment(
        &self,
        scope: &ConversationScope,
    ) -> Result<Option<SessionAssignment>, ProjectStoreError> {
        ProjectStore::session_assignment(&self.store, scope).await
    }
}

#[async_trait]
impl agent_app::session::TurnExecutor for DesktopHost {
    type Error = HostError;

    async fn latest_execution(
        &self,
        scope: &ConversationScope,
    ) -> Result<Execution, ConversationStoreError> {
        ConversationStore::latest_execution(&self.store, scope).await
    }

    async fn run_turn(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        input: TurnInput,
        cancellation: &Cancellation,
        confirmed_project: Option<ProjectId>,
        observer: Option<&dyn ModelStreamObserver>,
    ) -> Result<TurnOutcome, HostError> {
        self.run_turn_inner(
            scope,
            request_id,
            input,
            cancellation,
            observer,
            Some(ConfirmedProject(confirmed_project)),
        )
        .await
    }
}

#[async_trait]
impl agent_app::project::ProjectOperations for DesktopHost {
    type Error = HostError;

    async fn list_projects(&self) -> Result<Vec<Project>, HostError> {
        self.projects().await
    }

    async fn default_project(&self) -> Result<Option<Project>, HostError> {
        self.default_project().await
    }

    async fn project(&self, project_id: ProjectId) -> Result<Project, HostError> {
        self.project(project_id).await
    }

    async fn create_project(&self, draft: ProjectDraft) -> Result<Project, HostError> {
        DesktopHost::create_project(self, draft).await
    }

    async fn update_project(
        &self,
        project_id: ProjectId,
        draft: ProjectDraft,
    ) -> Result<Project, HostError> {
        DesktopHost::update_project(self, project_id, draft).await
    }

    async fn delete_project(&self, project_id: ProjectId) -> Result<(), HostError> {
        DesktopHost::delete_project(self, project_id).await
    }

    async fn merge_projects(
        &self,
        source_id: ProjectId,
        target_id: ProjectId,
    ) -> Result<Project, HostError> {
        DesktopHost::merge_projects(self, source_id, target_id).await
    }
}

/// 宿主策略授权：为每次出站模型请求和工具调用构造动作事实，评估本地策略并写入审计。
struct PolicyAuthorizer<'a> {
    guard: EffectGuard<'a>,
    config: &'a HostConfig,
    wasm_plugins: &'a HashMap<String, WasmPluginPolicy>,
    tool_destinations: &'a HashMap<String, ActionDestination>,
}

impl<'a> PolicyAuthorizer<'a> {
    fn build_action<'s>(
        &'s self,
        facts: AuthFacts<'_>,
    ) -> Result<(PreparedAction, Option<VerifiedPlugin<'s>>), AuthorizationError> {
        let plugin = match &facts.kind {
            AuthKind::Tool(tool) => self.wasm_plugins.get(tool.tool),
            AuthKind::Model(_) => None,
        };
        let (action_id, resource, destination, parameters) = match facts.kind {
            AuthKind::Model(request) => {
                let bytes =
                    serde_json::to_vec(request).map_err(|_| AuthorizationError::Unavailable)?;
                (
                    "model.invoke",
                    format!("conversation/{}", Uuid::from(facts.conversation)),
                    ActionDestination::Https(self.config.model_destination.clone()),
                    json!({
                        "request_bytes": bytes.len(),
                        "tools": request.tools.len(),
                        "messages": request.messages.len(),
                    }),
                )
            }
            AuthKind::Tool(tool) => {
                // 动作身份由工具目录声明，宿主不再按工具名称硬编码；destination 来自工具注册时记录的映射。
                let destination = self
                    .tool_destinations
                    .get(tool.tool)
                    .cloned()
                    .unwrap_or(ActionDestination::Local);
                (
                    tool.action.as_str(),
                    tool.resource.to_owned(),
                    destination,
                    tool.arguments.clone(),
                )
            }
        };
        let action = prepare_policy_action(
            self.guard.policy(),
            &HostActionIdentity::new(
                self.config.owner,
                self.config.agent_did.clone(),
                self.config.device_id,
            ),
            HostActionRequest {
                task: facts.task,
                request_id: Uuid::from(facts.execution),
                action_id,
                resource,
                destination,
                data_scope: DataScope::AgentPrivate,
                plugin: plugin.map(|plugin| plugin.artifact.clone()),
                parameters,
            },
        )?;
        let verified_plugin = plugin.map(|plugin| VerifiedPlugin {
            artifact: &plugin.artifact,
            manifest: &plugin.manifest,
        });
        Ok((action, verified_plugin))
    }
}

enum AuthKind<'a> {
    Model(&'a ModelRequest),
    Tool(&'a ToolCallAuthorization<'a>),
}

struct AuthFacts<'a> {
    task: TaskId,
    conversation: ConversationId,
    execution: ExecutionId,
    kind: AuthKind<'a>,
}

#[async_trait::async_trait]
impl AgentAuthorizer for PolicyAuthorizer<'_> {
    async fn authorize_model_request(
        &self,
        facts: ModelRequestAuthorization<'_>,
    ) -> Result<(), AuthorizationError> {
        // 预检不写审计也不审批：实际出站由传输用同一动作完成唯一一次评估与审计。
        let (action, _) = self.build_action(AuthFacts {
            task: facts.task_id,
            conversation: facts.conversation_id,
            execution: facts.execution_id,
            kind: AuthKind::Model(facts.request),
        })?;
        let evaluation = self
            .guard
            .policy()
            .evaluate(&action, SubjectTrust::Verified, None);
        if evaluation.policy_revision() != Some(action.facts().policy_revision) {
            return Err(AuthorizationError::Unavailable);
        }
        // 这是有意的非决策预检：不写决策审计、不审批、不签发 grant。模型请求的唯一授权动作
        // 由 HostModelTransport 在序列化后构造并完成评估、审批、grant 与结果审计，避免同一请求
        // 产生两份不同的 PreparedAction 决策记录。
        match evaluation.decision() {
            PolicyDecision::Allow | PolicyDecision::RequireApproval => Ok(()),
            PolicyDecision::Deny => Err(AuthorizationError::Denied),
        }
    }

    async fn authorize_tool_call(
        &self,
        facts: ToolCallAuthorization<'_>,
    ) -> Result<(), AuthorizationError> {
        let (action, plugin) = self.build_action(AuthFacts {
            task: facts.task_id,
            conversation: facts.conversation_id,
            execution: facts.execution_id,
            kind: AuthKind::Tool(&facts),
        })?;
        self.guard
            .authorize(&action, plugin, true)
            .await
            .map(|_| ())
    }

    async fn record_tool_outcome(
        &self,
        facts: ToolCallAuthorization<'_>,
        outcome: &ToolOutcome,
    ) -> Result<(), AuthorizationError> {
        let (action, _) = self.build_action(AuthFacts {
            task: facts.task_id,
            conversation: facts.conversation_id,
            execution: facts.execution_id,
            kind: AuthKind::Tool(&facts),
        })?;
        let code = match outcome {
            ToolOutcome::Result { .. } => "completed",
            ToolOutcome::Error { code } => code.as_str(),
        };
        self.guard.record_outcome(&action, code)
    }
}

/// 配置化模型的出站传输：先完成动作授权与审批，再通过凭据代理发送。
///
/// 传输不持有秘密，也不直接连接网络；秘密注入、端点校验与 grant 消费都由代理完成。
struct HostModelTransport {
    owner: UserId,
    agent_did: AgentDid,
    device: DeviceId,
    policy: Arc<LocalPolicy>,
    audit: Arc<SqliteAuditLog<StoreClock>>,
    grants: Arc<SqliteGrantStore<StoreClock>>,
    approver: Arc<dyn ActionApprover>,
    proxy: Arc<dyn CredentialProxy>,
    reference: CredentialReference,
}

impl HostModelTransport {
    async fn prepare_authorized(
        &self,
        body: Vec<u8>,
    ) -> Result<(PreparedAction, PolicyEvaluation, GrantId), ModelTransportError> {
        let payload: serde_json::Value =
            serde_json::from_slice(&body).map_err(|_| ModelTransportError::Unavailable)?;
        let scope = self.reference.scope();
        if self.policy.revision().is_none() {
            return Err(ModelTransportError::Unavailable);
        }
        let action = prepare_policy_action(
            self.policy.as_ref(),
            &HostActionIdentity::new(self.owner, self.agent_did.clone(), self.device),
            HostActionRequest {
                task: TaskId::from(Uuid::now_v7()),
                request_id: Uuid::now_v7(),
                action_id: scope.action_id().as_str(),
                resource: scope.provider().resource_reference(),
                destination: ActionDestination::Https(scope.destination().clone()),
                data_scope: DataScope::AgentPrivate,
                plugin: None,
                parameters: json!({
                    "payload": payload,
                    "credential_reference": self.reference.id().to_string(),
                }),
            },
        )
        .map_err(|_| ModelTransportError::Unavailable)?;
        let guard = EffectGuard::new(
            self.policy.as_ref(),
            self.audit.as_ref(),
            self.grants.as_ref(),
            self.approver.as_ref(),
        );
        // 模型动作固定为 L2：只有签发了 grant 才能调用凭据代理；评估、审批与审计由共享授权实现完成。
        let AuthorizationFlow::Granted { evaluation, grant } = guard
            .authorize(&action, None, false)
            .await
            .map_err(|_| ModelTransportError::Unavailable)?
        else {
            return Err(ModelTransportError::Unavailable);
        };
        Ok((action, evaluation, grant))
    }
}

#[async_trait]
impl ModelTransport for HostModelTransport {
    async fn send(&self, body: Vec<u8>) -> Result<Vec<u8>, ModelTransportError> {
        let (action, evaluation, grant) = self.prepare_authorized(body).await?;
        let guard = EffectGuard::new(
            self.policy.as_ref(),
            self.audit.as_ref(),
            self.grants.as_ref(),
            self.approver.as_ref(),
        );
        let response = self
            .proxy
            .execute_authorized(
                self.grants.as_ref(),
                grant,
                &action,
                &evaluation,
                &self.reference,
            )
            .await
            .map_err(|error| {
                // 凭据代理失败时请求可能已到达目标；尽力写入失败结果，但不自动重试。
                let _ = guard.record_outcome(&action, "failed");
                map_credential_error(error)
            })?;
        guard
            .record_grant_used(&action, grant)
            .map_err(|_| ModelTransportError::Unavailable)?;
        let result = classify_model_response(response.status(), response.body());
        let code = if result.is_ok() {
            "completed"
        } else {
            "failed"
        };
        guard
            .record_outcome(&action, code)
            .map_err(|_| ModelTransportError::Unavailable)?;
        result
    }

    async fn send_stream(
        &self,
        body: Vec<u8>,
        on_chunk: &(dyn for<'a> Fn(&'a [u8]) -> bool + Send + Sync),
    ) -> Result<(), ModelTransportError> {
        let (action, evaluation, grant) = self.prepare_authorized(body).await?;
        let guard = EffectGuard::new(
            self.policy.as_ref(),
            self.audit.as_ref(),
            self.grants.as_ref(),
            self.approver.as_ref(),
        );
        let response = self
            .proxy
            .execute_authorized_stream(
                self.grants.as_ref(),
                grant,
                &action,
                &evaluation,
                &self.reference,
                on_chunk,
            )
            .await
            .map_err(|error| {
                let _ = guard.record_outcome(&action, "failed");
                map_credential_error(error)
            })?;
        guard
            .record_grant_used(&action, grant)
            .map_err(|_| ModelTransportError::Unavailable)?;
        let result = classify_model_response(response.status(), response.body()).map(|_| ());
        let code = if result.is_ok() {
            "completed"
        } else {
            "failed"
        };
        guard
            .record_outcome(&action, code)
            .map_err(|_| ModelTransportError::Unavailable)?;
        result
    }
}

/// 只根据状态码与已脱敏正文分类稳定错误码，不把供应商正文带出传输边界。
fn classify_model_response(status: u16, body: &[u8]) -> Result<Vec<u8>, ModelTransportError> {
    match status {
        200..=299 => Ok(body.to_vec()),
        401 | 403 => Err(ModelTransportError::CredentialUnavailable),
        413 => Err(ModelTransportError::ContextOverflow),
        400 if looks_like_context_overflow(body) => Err(ModelTransportError::ContextOverflow),
        _ => Err(ModelTransportError::Unavailable),
    }
}

fn looks_like_context_overflow(body: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(body) else {
        return false;
    };
    let text = text.to_ascii_lowercase();
    [
        "context_length_exceeded",
        "context_window_exceeded",
        "model_context_window_exceeded",
        "maximum context length",
        "context length",
        "prompt is too long",
        "input is too long",
        "too many tokens",
    ]
    .iter()
    .any(|needle| text.contains(needle))
}

fn map_credential_error(error: CredentialError) -> ModelTransportError {
    match error {
        CredentialError::CredentialUnavailable
        | CredentialError::Revoked
        | CredentialError::Expired
        | CredentialError::ScopeMismatch
        | CredentialError::AccessDenied => ModelTransportError::CredentialUnavailable,
        _ => ModelTransportError::Unavailable,
    }
}

/// 本地 Wasm 工具执行器：输入/输出为 JSON 字符串，错误映射为稳定工具错误码。
struct McpToolExecutor {
    manager: Arc<McpManager>,
    server_id: McpServerId,
    tool: String,
}

#[async_trait]
impl ToolExecutor for McpToolExecutor {
    fn prepare(
        &self,
        arguments: &serde_json::Value,
        _config: &agent_app::agent::AgentLoopConfig,
    ) -> Result<Invocation, &'static str> {
        Ok(Invocation::External {
            name: "mcp".to_owned(),
            arguments: arguments.clone(),
        })
    }

    async fn execute(
        &self,
        _context: &ToolContext<'_>,
        invocation: &Invocation,
        _skill: Option<&SkillMetadata>,
    ) -> ToolOutcome {
        let Invocation::External { arguments, .. } = invocation else {
            return ToolOutcome::Error {
                code: TOOL_FAILED.to_owned(),
            };
        };
        match self
            .manager
            .call_tool(&self.server_id, &self.tool, arguments.clone())
            .await
        {
            Ok(output) => ToolOutcome::Result {
                value: mcp_output_value(output),
            },
            Err(error) => ToolOutcome::Error {
                code: match error {
                    McpError::InvalidArguments => INVALID_ARGUMENTS,
                    McpError::UnknownCapability => UNKNOWN_TOOL,
                    McpError::Transport(McpTransportError::Timeout) => TIMEOUT,
                    _ => TOOL_FAILED,
                }
                .to_owned(),
            },
        }
    }
}

fn mcp_output_value(output: McpToolOutput) -> serde_json::Value {
    let content = output
        .content
        .into_iter()
        .map(|item| match item {
            McpToolContent::Text(text) => json!({"type": "text", "text": text}),
            McpToolContent::ResourceText { uri, text } => {
                json!({"type": "resource", "resource": {"uri": uri, "text": text}})
            }
            McpToolContent::Binary {
                kind,
                mime_type,
                bytes,
            } => json!({"type": kind, "mimeType": mime_type, "bytes": bytes}),
            McpToolContent::Unsupported => json!({"type": "unsupported"}),
        })
        .collect::<Vec<_>>();
    json!({
        "content": content,
        "isError": output.is_error,
        "truncated": output.truncated,
    })
}

#[cfg(feature = "wasm-plugins")]
struct HostWasmExecutor {
    module: WasmModule,
    timeout: Duration,
    max_output: usize,
}

#[cfg(feature = "wasm-plugins")]
#[async_trait]
impl ToolExecutor for HostWasmExecutor {
    fn prepare(
        &self,
        arguments: &serde_json::Value,
        _config: &agent_app::agent::AgentLoopConfig,
    ) -> Result<Invocation, &'static str> {
        let input = arguments
            .get("input")
            .and_then(serde_json::Value::as_str)
            .ok_or(INVALID_ARGUMENTS)?;
        Ok(Invocation::External {
            name: "wasm".to_owned(),
            arguments: json!({ "input": input }),
        })
    }

    async fn execute(
        &self,
        _context: &ToolContext<'_>,
        invocation: &Invocation,
        _skill: Option<&SkillMetadata>,
    ) -> ToolOutcome {
        let Invocation::External { arguments, .. } = invocation else {
            return ToolOutcome::Error {
                code: TOOL_FAILED.to_owned(),
            };
        };
        let input = arguments
            .get("input")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        match self.module.execute(input.as_bytes(), self.timeout).await {
            Ok(bytes) => match normalize_output(&bytes, self.max_output) {
                Ok(output) => ToolOutcome::Result {
                    value: json!({ "output": output }),
                },
                Err(WasmError::OutputTooLarge) => ToolOutcome::Error {
                    code: OUTPUT_TOO_LARGE.to_owned(),
                },
                Err(_) => ToolOutcome::Error {
                    code: TOOL_FAILED.to_owned(),
                },
            },
            Err(WasmError::Timeout | WasmError::FuelExhausted) => ToolOutcome::Error {
                code: TIMEOUT.to_owned(),
            },
            Err(WasmError::OutputTooLarge) => ToolOutcome::Error {
                code: OUTPUT_TOO_LARGE.to_owned(),
            },
            Err(_) => ToolOutcome::Error {
                code: TOOL_FAILED.to_owned(),
            },
        }
    }
}

/// 已授权目标的宿主网络执行器；输入/输出为 JSON 字符串。
#[cfg(feature = "wasm-plugins")]
struct HostNetworkExecutor {
    destination: HttpsEndpoint,
    transport: Arc<dyn HttpTransport>,
    timeout: Duration,
    max_output: usize,
}

#[cfg(feature = "wasm-plugins")]
#[async_trait]
impl ToolExecutor for HostNetworkExecutor {
    fn prepare(
        &self,
        arguments: &serde_json::Value,
        _config: &agent_app::agent::AgentLoopConfig,
    ) -> Result<Invocation, &'static str> {
        let input = arguments
            .get("input")
            .and_then(serde_json::Value::as_str)
            .ok_or(INVALID_ARGUMENTS)?;
        Ok(Invocation::External {
            name: "network".to_owned(),
            arguments: json!({ "input": input }),
        })
    }

    async fn execute(
        &self,
        _context: &ToolContext<'_>,
        invocation: &Invocation,
        _skill: Option<&SkillMetadata>,
    ) -> ToolOutcome {
        let Invocation::External { arguments, .. } = invocation else {
            return ToolOutcome::Error {
                code: TOOL_FAILED.to_owned(),
            };
        };
        let input = arguments
            .get("input")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        match self
            .transport
            .post(&self.destination, input.as_bytes().to_vec(), self.timeout)
            .await
        {
            Ok(bytes) => match normalize_output(&bytes, self.max_output) {
                Ok(output) => ToolOutcome::Result {
                    value: json!({ "output": output }),
                },
                Err(WasmError::OutputTooLarge) => ToolOutcome::Error {
                    code: OUTPUT_TOO_LARGE.to_owned(),
                },
                Err(_) => ToolOutcome::Error {
                    code: TOOL_FAILED.to_owned(),
                },
            },
            // 请求可能已到达目标；副作用工具不得自动重试。
            Err(()) => ToolOutcome::Error {
                code: UNKNOWN_OUTCOME.to_owned(),
            },
        }
    }
}

fn store_clock(clock: &Clock) -> StoreClock {
    let clock = Arc::clone(clock);
    Box::new(move || clock())
}

/// 把审计事件转换成稳定的宿主错误码，供后续 IPC 展示。
pub fn audit_event_error(error: AuditEventError) -> &'static str {
    match error {
        AuditEventError::InvalidEvent
        | AuditEventError::EncodingFailed
        | AuditEventError::UnsupportedVersion
        | AuditEventError::InvalidSequence
        | AuditEventError::InvalidHash
        | AuditEventError::InvalidBinding
        | AuditEventError::InvalidCode => "audit_invalid_event",
    }
}

/// 暴露给宿主的技能作用域名称，供 IPC 与消息目录使用。
pub fn skill_scope_name(scope: SkillScope) -> &'static str {
    match scope {
        SkillScope::User => "user",
        SkillScope::Project => "project",
    }
}

#[cfg(test)]
mod tests {
    use super::{
        classify_model_response, looks_like_context_overflow, ModelTransportError,
        WorkspaceToolKind,
    };

    #[test]
    fn workspace_tool_catalog_requires_default_root_and_macos_for_scripts() {
        assert!(WorkspaceToolKind::configured(false).is_empty());
        let names = WorkspaceToolKind::configured(true)
            .into_iter()
            .map(WorkspaceToolKind::name)
            .collect::<Vec<_>>();
        #[cfg(target_os = "macos")]
        assert_eq!(
            names,
            vec![
                "workspace_list",
                "workspace_read",
                "workspace_glob",
                "workspace_grep",
                "write_file",
                "list_scripts",
                "run_script",
            ]
        );
        #[cfg(not(target_os = "macos"))]
        assert_eq!(
            names,
            vec![
                "workspace_list",
                "workspace_read",
                "workspace_glob",
                "workspace_grep",
                "write_file",
            ]
        );
    }

    #[test]
    fn classifies_provider_statuses_without_leaking_error_bodies() {
        assert_eq!(
            classify_model_response(200, b"{\"ok\":true}"),
            Ok(b"{\"ok\":true}".to_vec())
        );
        assert_eq!(
            classify_model_response(401, b"secret body"),
            Err(ModelTransportError::CredentialUnavailable)
        );
        assert_eq!(
            classify_model_response(400, br#"{"error":{"code":"context_length_exceeded"}}"#),
            Err(ModelTransportError::ContextOverflow)
        );
        assert_eq!(
            classify_model_response(413, b"payload too large"),
            Err(ModelTransportError::ContextOverflow)
        );
        assert_eq!(
            classify_model_response(500, b"internal"),
            Err(ModelTransportError::Unavailable)
        );
        assert_eq!(
            classify_model_response(400, b"invalid model"),
            Err(ModelTransportError::Unavailable)
        );
    }

    #[test]
    fn recognizes_common_context_length_error_shapes() {
        for body in [
            br#"{"error":{"message":"This model's maximum context length is 8192 tokens"}}"#
                .as_slice(),
            br#"{"error":{"code":"context_window_exceeded"}}"#,
            br#"{"error":"prompt is too long"}"#,
        ] {
            assert!(looks_like_context_overflow(body), "{body:?}");
        }
        assert!(!looks_like_context_overflow(b""));
        assert!(!looks_like_context_overflow(b"invalid credentials"));
        assert!(!looks_like_context_overflow(&[0xff, 0xfe]));
    }
}
