//! 桌面宿主的组合根：把应用用例接到本地 SQLite、审计、授权、技能与模型适配器上。
//!
//! Tauri 或其它本地宿主只依赖本 crate，不直接访问存储、授权或供应商适配器。授权策略由
//! 宿主提供，模型与工具请求都经过同一 `AgentAuthorizer` 端口并写入审计链。

pub mod hook_config;
mod model_setup;
mod questions;
#[cfg(target_os = "macos")]
mod sandbox;
#[cfg(target_os = "macos")]
mod scripts;
mod session_recall;
mod terminal;
mod trips;
#[cfg(unix)]
mod user_hooks;
mod workspace;

pub use model_setup::{assemble_model, ModelAssembly, ModelSetup, DEFAULT_INSTRUCTIONS};
pub use terminal::{TerminalError, TerminalOpened, TerminalSnapshot, TerminalStatus};
pub use trips::TripDossier;
pub use workspace::{WorkspaceEntry, WorkspaceError, WorkspaceFile};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use agent_app::agent::{AgentLoop, AgentLoopConfig, Cancellation, TurnOutcome, TurnRequest};
use agent_app::authorization::{
    AgentAuthorizer, AuthorizationError, ModelRequestAuthorization, ToolCallAuthorization,
};
use agent_app::hooks::Hooks;
use agent_app::mcp::{AgentMcpContext, McpServerStatus, McpToolRoute};
use agent_app::memory::{MemoryService, MemoryServiceError};
use agent_app::security::prepare_action;
use agent_app::skill::{
    LoadedSkill, SkillCatalog, SkillDiscoveryError, SkillLoadError, SkillResolveError, SkillRoot,
    SkillSource,
};
use agent_app::trip::TripService;
use agent_app::{
    Invocation, ToolContext, ToolEffect, ToolExecutor, ToolRegistry, INVALID_ARGUMENTS, TIMEOUT,
    TOOL_FAILED, UNKNOWN_TOOL,
};
#[cfg(feature = "wasm-plugins")]
use agent_app::{OUTPUT_TOO_LARGE, UNKNOWN_OUTCOME};
use agent_core::audit::{
    AuditApprovalOutcome, AuditCode, AuditCorrelation, AuditEventBody, AuditEventDraft,
    AuditEventError, AuditExecutionOutcome, AuditSink, AuditStoreError, AuditSubject,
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
    MemoryId, MemoryItem, MemoryKind, MemoryMatch, MemoryProvenance, MemoryQuery, MemoryScopeKind,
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
use agent_core::security::grants::{GrantAccess, GrantId, GrantIssuance, GrantStore};
use agent_core::security::policy::{LocalPolicy, PolicyEvaluation, SubjectTrust, VerifiedPlugin};
use agent_core::security::{
    ActionContext, ActionDestination, ActionFacts, ActionId, ActionPlugin, ActionProposal,
    ActionResource, ActionTarget, DataScope, HttpsEndpoint, PermissionMode, PermissionModeHandle,
    PolicyDecision, PreparedAction,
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
    #[error("trip operation failed: {0}")]
    TripTool(&'static str),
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

/// 创建或更新 Project 时的宿主输入；工作区目录省略时分配宿主管理的唯一子目录。
#[derive(Debug, Clone)]
pub struct ProjectDraft {
    pub name: String,
    pub summary: String,
    pub aliases: Vec<String>,
    pub workspace_root: Option<PathBuf>,
    pub status: ProjectStatus,
}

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
        })
    }

    pub fn agent_did(&self) -> &AgentDid {
        &self.config.agent_did
    }

    pub fn skill_summaries(&self) -> Vec<SkillMetadata> {
        self.skills
            .read()
            .map(|skills| skills.summaries().to_vec())
            .unwrap_or_default()
    }

    /// 重新发现本地技能目录；刷新后目录与后续请求共用同一份目录。
    pub fn refresh_skills(&self) -> Result<(), HostError> {
        let refreshed = SkillCatalog::discover(self.config.skill_roots.clone())?;
        *self.skills.write().map_err(|_| HostError::InvalidConfig)? = refreshed;
        Ok(())
    }

    /// 按已发现元数据按需读取技能正文；读取时重新校验来源与摘要。
    pub async fn load_skill(
        &self,
        id: &SkillId,
        scope: Option<SkillScope>,
    ) -> Result<LoadedSkill, HostError> {
        let skills = self
            .skills
            .read()
            .map_err(|_| HostError::InvalidConfig)?
            .clone();
        let metadata = skills.resolve(id, scope)?.clone();
        Ok(skills
            .load(&metadata, self.config.loop_config.max_skill_bytes)
            .await?)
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
            policy: &self.policy,
            audit: self.audit.as_ref(),
            grants: self.grants.as_ref(),
            approver: self.approver.as_ref(),
            wasm_plugins: &self.wasm_plugins,
            tool_destinations: &tool_destinations,
            config: &self.config,
        };
        // 权限模式由宿主统一持有；每轮循环都读取共享句柄的实时值再注入模型上下文。
        let mut loop_config = self.config.loop_config.clone();
        loop_config.permission_mode = self.config.permission_mode.clone();
        let hooks = self
            .prepare_hooks(scope, request_id, snapshot.canonical_root.as_deref())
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
        .with_hooks(hooks);
        let agent_loop = match observer {
            Some(observer) => agent_loop.with_model_stream(observer),
            None => agent_loop,
        };
        Ok(agent_loop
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
            .await?)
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

    /// 已配置 MCP 服务器的当前状态；未配置的 id 返回 None。
    pub fn mcp_state(&self, id: &McpServerId) -> Option<McpConnectionState> {
        self.mcp.state(id)
    }

    /// 所有 ready 服务器的目录（含来源与协议版本）。
    pub fn mcp_catalogs(&self) -> Vec<McpServerCatalog> {
        self.mcp.catalog()
    }

    /// 绑定到当前 Agent 的 MCP 状态与目录（应用层只读视图）。
    pub fn mcp_context(&self) -> AgentMcpContext {
        AgentMcpContext::new(
            self.config.agent_did.clone(),
            self.mcp
                .statuses()
                .into_iter()
                .map(|(server_id, state, catalog)| McpServerStatus {
                    server_id,
                    state,
                    catalog,
                })
                .collect(),
        )
    }

    /// 取出待处理的生命周期/目录事件。
    pub fn mcp_take_events(&self) -> Vec<McpCatalogEvent> {
        self.mcp.take_events()
    }

    pub async fn mcp_connect(&self, id: &McpServerId) -> Result<(), HostError> {
        self.mcp.connect(id).await?;
        self.sync_mcp_tools();
        Ok(())
    }

    pub async fn mcp_disconnect(&self, id: &McpServerId) -> Result<(), HostError> {
        self.mcp.disconnect(id).await?;
        self.sync_mcp_tools();
        Ok(())
    }

    pub async fn mcp_reconnect(&self, id: &McpServerId) -> Result<(), HostError> {
        self.mcp.reconnect(id).await?;
        self.sync_mcp_tools();
        Ok(())
    }

    pub async fn mcp_disable(&self, id: &McpServerId) -> Result<(), HostError> {
        self.mcp.disable(id).await?;
        self.sync_mcp_tools();
        Ok(())
    }

    pub async fn mcp_enable(&self, id: &McpServerId) -> Result<(), HostError> {
        self.mcp.enable(id).await?;
        self.sync_mcp_tools();
        Ok(())
    }

    pub async fn mcp_remove(&self, id: &McpServerId) -> Result<(), HostError> {
        self.mcp.remove_server(id).await?;
        self.sync_mcp_tools();
        Ok(())
    }

    /// 凭据变更后关闭受影响连接并清理目录，返回受影响的服务器。
    pub async fn mcp_credential_changed(&self, credential_id: Uuid) -> Vec<McpServerId> {
        let affected = self.mcp.credential_changed(credential_id).await;
        self.sync_mcp_tools();
        affected
    }

    /// 关闭全部 MCP 连接并清理目录（应用关闭时调用）。
    pub async fn mcp_shutdown(&self) {
        self.mcp.shutdown().await;
        self.sync_mcp_tools();
    }

    /// 按当前目录重建 MCP 工具：先注销全部已登记的 MCP 工具，再为 ready 服务器的工具注册执行器。
    /// 工具名使用 server 作用域命名空间，destination 记录在宿主映射中供策略评估使用。
    fn sync_mcp_tools(&self) {
        let Ok(mut tools) = self.tools.lock() else {
            return;
        };
        let old_names = self
            .mcp_tools
            .lock()
            .map(|map| map.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        for name in old_names {
            tools.remove(&name);
        }
        let mut registered = HashMap::new();
        let serde_action = ActionId::try_from("mcp.invoke".to_owned());
        if let Ok(action) = serde_action {
            for (server_id, state, catalog) in self.mcp.statuses() {
                if state != McpConnectionState::Ready {
                    continue;
                }
                let Some(catalog) = catalog else {
                    continue;
                };
                let destination = self.mcp_read_destination(&server_id);
                for capability in catalog
                    .capabilities
                    .iter()
                    .filter(|capability| capability.kind == McpCapabilityKind::Tool)
                {
                    let route = McpToolRoute::new(server_id.as_str(), &capability.name);
                    let definition = route.definition(
                        &capability.description,
                        capability
                            .input_schema
                            .clone()
                            .unwrap_or_else(|| json!({"type": "object"})),
                    );
                    let executor = Arc::new(McpToolExecutor {
                        manager: Arc::clone(&self.mcp),
                        server_id: server_id.clone(),
                        tool: capability.name.clone(),
                    });
                    if tools
                        .register(
                            definition,
                            action.clone(),
                            route.resource,
                            ToolEffect::SideEffecting,
                            executor,
                        )
                        .is_ok()
                    {
                        registered.insert(route.name, destination.clone());
                    }
                }
            }
        }
        if let Ok(mut map) = self.mcp_tools.lock() {
            *map = registered;
        }
    }

    fn mcp_read_destination(&self, server_id: &McpServerId) -> ActionDestination {
        self.config
            .mcp
            .servers
            .iter()
            .find(|server| server.id == *server_id)
            .map(|server| match &server.transport {
                agent_infra::mcp::McpTransportConfig::Http { endpoint } => {
                    ActionDestination::Https(endpoint.clone())
                }
                agent_infra::mcp::McpTransportConfig::Stdio { .. } => ActionDestination::Local,
            })
            .unwrap_or(ActionDestination::Local)
    }

    fn mcp_check_readable(
        &self,
        server_id: &McpServerId,
        kind: McpCapabilityKind,
        name: &str,
    ) -> Result<(), McpError> {
        match self.mcp.state(server_id) {
            None => return Err(McpError::NotFound),
            Some(state) if state != McpConnectionState::Ready => {
                return Err(McpError::Unavailable);
            }
            Some(_) => {}
        }
        let catalog = self
            .mcp
            .server_catalog(server_id)
            .ok_or(McpError::Unavailable)?;
        if !catalog
            .capabilities
            .iter()
            .any(|capability| capability.kind == kind && capability.name == name)
        {
            return Err(McpError::UnknownCapability);
        }
        Ok(())
    }

    /// 资源/prompt/远端 Skill 读取统一走 `mcp.read` 动作与共享授权路径；不进入工具目录。
    async fn authorize_mcp_read(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        server_id: &McpServerId,
        kind: &str,
        name: &str,
        arguments: serde_json::Value,
    ) -> Result<(), HostError> {
        if scope.agent_did != self.config.agent_did {
            return Err(HostError::InvalidConfig);
        }
        let revision = self.policy.revision().ok_or(HostError::PolicyUnavailable)?;
        let action_id =
            ActionId::try_from("mcp.read".to_owned()).map_err(|_| HostError::InvalidConfig)?;
        let context = ActionContext {
            owner: self.config.owner,
            agent_did: self.config.agent_did.clone(),
            device: self.config.device_id,
            task: TaskId::from(Uuid::now_v7()),
            request_id,
            attempt_id: Uuid::now_v7(),
        };
        let resource =
            ActionResource::new(self.config.agent_did.clone(), format!("mcp/{server_id}"))
                .map_err(|_| HostError::InvalidConfig)?;
        let facts = ActionFacts {
            action_id: action_id.clone(),
            context,
            target: ActionTarget {
                resource,
                data_scope: DataScope::AgentPrivate,
                destination: self.mcp_read_destination(server_id),
                plugin: None,
            },
            policy_revision: revision,
        };
        let proposal: ActionProposal =
            serde_json::from_value(json!({ "action_id": action_id.as_str() }))
                .map_err(|_| HostError::InvalidConfig)?;
        let action = prepare_action(
            proposal,
            facts,
            json!({ "kind": kind, "name": name, "arguments": arguments }),
        )
        .map_err(|_| HostError::InvalidConfig)?;
        match authorize_action(
            &self.policy,
            self.audit.as_ref(),
            self.grants.as_ref(),
            self.approver.as_ref(),
            &action,
            None,
            true,
        )
        .await
        {
            Ok(_) => {
                // 审计只记录服务器来源/版本与能力标识，不记录 URL、头或内容。
                let catalog = self.mcp.server_catalog(server_id);
                let server_name = catalog
                    .as_ref()
                    .map(|catalog| catalog.server_name.clone())
                    .unwrap_or_default();
                let server_version = catalog
                    .as_ref()
                    .map(|catalog| catalog.server_version.clone())
                    .unwrap_or_default();
                AuditEvents {
                    sink: self.audit.as_ref(),
                }
                .append(
                    &action,
                    AuditEventBody::McpCapability {
                        server_id: server_id.as_str().to_owned(),
                        server_name,
                        server_version,
                        capability_kind: kind.to_owned(),
                        name: name.to_owned(),
                    },
                )
                .map_err(|_| HostError::PolicyUnavailable)?;
                Ok(())
            }
            Err(
                AuthorizationError::Denied
                | AuthorizationError::Expired
                | AuthorizationError::Revoked,
            ) => Err(HostError::Denied),
            Err(AuthorizationError::Unavailable) => Err(HostError::PolicyUnavailable),
        }
    }

    /// 读取目录中声明的 MCP 资源；先校验能力，再经 `mcp.read` 授权，拒绝路径不触达服务器。
    pub async fn mcp_read_resource(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        server_id: &McpServerId,
        uri: &str,
    ) -> Result<McpResourceContent, HostError> {
        self.mcp_check_readable(server_id, McpCapabilityKind::Resource, uri)?;
        self.authorize_mcp_read(scope, request_id, server_id, "resource", uri, json!({}))
            .await?;
        Ok(self.mcp.read_resource(server_id, uri).await?)
    }

    /// 取得目录中声明的 MCP prompt；先校验能力与参数，再经 `mcp.read` 授权。
    pub async fn mcp_get_prompt(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        server_id: &McpServerId,
        name: &str,
        arguments: serde_json::Value,
    ) -> Result<McpPromptResult, HostError> {
        if !arguments.is_object() {
            return Err(HostError::Mcp(McpError::InvalidArguments));
        }
        self.mcp_check_readable(server_id, McpCapabilityKind::Prompt, name)?;
        self.authorize_mcp_read(
            scope,
            request_id,
            server_id,
            "prompt",
            name,
            arguments.clone(),
        )
        .await?;
        Ok(self.mcp.get_prompt(server_id, name, arguments).await?)
    }

    /// 按需加载目录中声明的远端 Skill；先校验能力，再经 `mcp.read` 授权。
    pub async fn mcp_load_remote_skill(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        server_id: &McpServerId,
        name: &str,
    ) -> Result<McpLoadedRemoteSkill, HostError> {
        self.mcp_check_readable(server_id, McpCapabilityKind::Skill, name)?;
        self.authorize_mcp_read(scope, request_id, server_id, "skill", name, json!({}))
            .await?;
        Ok(self.mcp.load_remote_skill(server_id, name).await?)
    }

    /// 读取远端 Skill 清单内的文件；未列路径在授权前即失败关闭。
    pub async fn mcp_read_remote_skill_file(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        server_id: &McpServerId,
        name: &str,
        path: &str,
    ) -> Result<McpRemoteSkillFileContent, HostError> {
        self.mcp_check_readable(server_id, McpCapabilityKind::Skill, name)?;
        let files = self
            .mcp
            .remote_skill_files(server_id, name)
            .ok_or(HostError::Mcp(McpError::UnknownCapability))?;
        if !files.iter().any(|file| file.path == path) {
            return Err(HostError::Mcp(McpError::UnlistedSkillFile));
        }
        self.authorize_mcp_read(
            scope,
            request_id,
            server_id,
            "skill_file",
            name,
            json!({ "path": path }),
        )
        .await?;
        Ok(self
            .mcp
            .read_remote_skill_file(server_id, name, path)
            .await?)
    }

    /// 只读列出工作区目录；未配置工作区或路径越界时返回稳定错误。
    pub fn workspace_list(&self, relative: Option<&str>) -> Result<Vec<WorkspaceEntry>, HostError> {
        let root = self
            .config
            .workspace_root
            .as_ref()
            .ok_or(HostError::InvalidConfig)?;
        let root = workspace::canonical_root(root)?;
        Ok(workspace::list_entries(&root, relative)?)
    }

    /// 解析工作区内的普通文件为规范化绝对路径，供桌面宿主以系统应用打开。
    pub fn workspace_resolve_file(&self, relative: &str) -> Result<PathBuf, HostError> {
        let root = self
            .config
            .workspace_root
            .as_ref()
            .ok_or(HostError::InvalidConfig)?;
        let root = workspace::canonical_root(root)?;
        Ok(workspace::resolve_file(&root, relative)?)
    }

    /// 只读读取工作区内的文本文件（上限 128 KiB，二进制返回元数据）。
    pub fn workspace_read(&self, relative: &str) -> Result<WorkspaceFile, HostError> {
        let root = self
            .config
            .workspace_root
            .as_ref()
            .ok_or(HostError::InvalidConfig)?;
        let root = workspace::canonical_root(root)?;
        Ok(workspace::read_file(&root, relative)?)
    }

    /// 按 Session 的 Project 归属只读列出工作区目录。
    pub async fn workspace_list_for(
        &self,
        scope: &ConversationScope,
        relative: Option<&str>,
    ) -> Result<Vec<WorkspaceEntry>, HostError> {
        let root = self.scoped_workspace_root(scope).await?;
        Ok(workspace::list_entries(&root, relative)?)
    }

    /// 按 Session 的 Project 归属解析工作区内的普通文件。
    pub async fn workspace_resolve_file_for(
        &self,
        scope: &ConversationScope,
        relative: &str,
    ) -> Result<PathBuf, HostError> {
        let root = self.scoped_workspace_root(scope).await?;
        Ok(workspace::resolve_file(&root, relative)?)
    }

    /// 按 Session 的 Project 归属只读读取工作区内的文本文件。
    pub async fn workspace_read_for(
        &self,
        scope: &ConversationScope,
        relative: &str,
    ) -> Result<WorkspaceFile, HostError> {
        let root = self.scoped_workspace_root(scope).await?;
        Ok(workspace::read_file(&root, relative)?)
    }

    async fn scoped_workspace_root(&self, scope: &ConversationScope) -> Result<PathBuf, HostError> {
        self.ensure_agent(scope)?;
        Ok(self.workspace.resolve_root(scope).await?)
    }

    fn ensure_agent(&self, scope: &ConversationScope) -> Result<(), HostError> {
        if scope.agent_did != self.config.agent_did {
            return Err(HostError::Denied);
        }
        Ok(())
    }

    pub async fn projects(&self) -> Result<Vec<Project>, HostError> {
        Ok(self.store.list_projects(&self.config.agent_did).await?)
    }

    pub async fn project(&self, project_id: ProjectId) -> Result<Project, HostError> {
        Ok(self
            .store
            .get_project(&self.config.agent_did, project_id)
            .await?)
    }

    pub async fn default_project(&self) -> Result<Option<Project>, HostError> {
        Ok(self.store.default_project(&self.config.agent_did).await?)
    }

    /// 为 Project（或 Inbox）取得/创建一个 Lead Session；归档项目拒绝新会话。
    pub async fn ensure_lead_session(
        &self,
        project_id: Option<ProjectId>,
    ) -> Result<ConversationScope, HostError> {
        let now = self.now()?;
        let filter = match project_id {
            Some(project_id) => {
                let project = self
                    .store
                    .get_project(&self.config.agent_did, project_id)
                    .await?;
                if project.status == ProjectStatus::Archived {
                    return Err(ProjectStoreError::Archived.into());
                }
                SessionFilter::Project(project_id)
            }
            None => SessionFilter::Inbox,
        };
        let sessions = self
            .store
            .list_sessions(&self.config.agent_did, filter)
            .await?;
        if let Some(session) = sessions
            .into_iter()
            .find(|session| session.role == SessionRole::Lead)
        {
            return Ok(ConversationScope {
                agent_did: self.config.agent_did.clone(),
                conversation_id: session.conversation_id,
            });
        }
        let scope = ConversationScope {
            agent_did: self.config.agent_did.clone(),
            conversation_id: ConversationId::from(Uuid::now_v7()),
        };
        self.store
            .assign_session(&scope, project_id, SessionRole::Lead, now)
            .await?;
        Ok(scope)
    }

    /// 把 source 项目的 Session 迁移到 target 并归档 source；不移动磁盘文件。
    pub async fn merge_projects(
        &self,
        source_id: ProjectId,
        target_id: ProjectId,
    ) -> Result<Project, HostError> {
        if source_id == target_id {
            return Err(ProjectStoreError::InvalidInput.into());
        }
        let now = self.now()?;
        let source = self
            .store
            .get_project(&self.config.agent_did, source_id)
            .await?;
        let target = self
            .store
            .get_project(&self.config.agent_did, target_id)
            .await?;
        if target.status == ProjectStatus::Archived {
            return Err(ProjectStoreError::Archived.into());
        }
        if self
            .store
            .default_project(&self.config.agent_did)
            .await?
            .is_some_and(|project| project.project_id == source_id)
        {
            return Err(ProjectStoreError::InvalidInput.into());
        }
        let sessions = self
            .store
            .list_sessions(&self.config.agent_did, SessionFilter::Project(source_id))
            .await?;
        for session in sessions {
            let scope = ConversationScope {
                agent_did: self.config.agent_did.clone(),
                conversation_id: session.conversation_id,
            };
            self.store
                .assign_session(&scope, Some(target_id), session.role, now)
                .await?;
        }
        self.store
            .cancel_questions_for_project(&self.config.agent_did, source_id, now)
            .await?;
        let mut archived = source;
        archived.status = ProjectStatus::Archived;
        archived.updated_at = now;
        self.store.update_project(archived).await?;
        Ok(self
            .store
            .get_project(&self.config.agent_did, target_id)
            .await?)
    }

    pub async fn create_project(&self, draft: ProjectDraft) -> Result<Project, HostError> {
        let now = self.now()?;
        let mut project = Project::new(
            self.config.agent_did.clone(),
            draft.name,
            Some(draft.summary.as_str()),
            draft.aliases,
            None,
            draft.status,
            now,
        )?;
        let root = match draft.workspace_root.as_deref() {
            Some(path) => workspace::validate_existing_root(path)?,
            None => workspace::managed_project_root(
                &self.config.conversation_database,
                project.project_id,
            )?,
        };
        let projects = self.store.list_projects(&self.config.agent_did).await?;
        workspace::validate_no_overlap(&root, &projects, None)?;
        project.workspace_root = Some(root.to_str().ok_or(WorkspaceError::InvalidPath)?.to_owned());
        project.validate()?;
        Ok(self.store.create_project(project).await?)
    }

    pub async fn update_project(
        &self,
        project_id: ProjectId,
        draft: ProjectDraft,
    ) -> Result<Project, HostError> {
        let now = self.now()?;
        let existing = self
            .store
            .get_project(&self.config.agent_did, project_id)
            .await?;
        let mut project = Project {
            project_id: existing.project_id,
            agent_did: existing.agent_did,
            name: draft.name.trim().to_owned(),
            aliases: draft
                .aliases
                .into_iter()
                .map(|alias| alias.trim().to_owned())
                .collect(),
            summary: draft.summary.trim().to_owned(),
            workspace_root: existing.workspace_root.clone(),
            status: draft.status,
            created_at: existing.created_at,
            updated_at: now,
        };
        let root = match draft.workspace_root.as_deref() {
            Some(path) => Some(workspace::validate_existing_root(path)?),
            None if project.workspace_root.is_none() => Some(workspace::managed_project_root(
                &self.config.conversation_database,
                project_id,
            )?),
            None => None,
        };
        if let Some(root) = root {
            let projects = self.store.list_projects(&self.config.agent_did).await?;
            workspace::validate_no_overlap(&root, &projects, Some(project_id))?;
            project.workspace_root =
                Some(root.to_str().ok_or(WorkspaceError::InvalidPath)?.to_owned());
        }
        project.validate()?;
        let updated = self.store.update_project(project).await?;
        if updated.status == ProjectStatus::Archived {
            self.store
                .cancel_questions_for_project(&self.config.agent_did, project_id, now)
                .await?;
        }
        Ok(updated)
    }

    /// 删除项目记录并将其 Session 解绑到 Inbox；保留磁盘上的工作区文件。
    pub async fn delete_project(&self, project_id: ProjectId) -> Result<(), HostError> {
        let now = self.now()?;
        self.store
            .cancel_questions_for_project(&self.config.agent_did, project_id, now)
            .await?;
        Ok(self
            .store
            .delete_project(&self.config.agent_did, project_id)
            .await?)
    }

    pub async fn assign_session(
        &self,
        scope: &ConversationScope,
        project_id: Option<ProjectId>,
        role: SessionRole,
    ) -> Result<(), HostError> {
        self.ensure_agent(scope)?;
        let now = self.now()?;
        Ok(self
            .store
            .assign_session(scope, project_id, role, now)
            .await?)
    }

    pub async fn session_assignment(
        &self,
        scope: &ConversationScope,
    ) -> Result<Option<SessionAssignment>, HostError> {
        self.ensure_agent(scope)?;
        Ok(self.store.session_assignment(scope).await?)
    }

    pub async fn sessions(&self, filter: SessionFilter) -> Result<Vec<SessionSummary>, HostError> {
        Ok(self
            .store
            .list_sessions(&self.config.agent_did, filter)
            .await?)
    }

    pub async fn questions(
        &self,
        scope: &ConversationScope,
        include_resolved: bool,
    ) -> Result<Vec<UserQuestion>, HostError> {
        self.ensure_agent(scope)?;
        let now = self.now()?;
        Ok(self
            .store
            .list_questions(scope, include_resolved, now)
            .await?)
    }

    pub async fn question_batches(
        &self,
        scope: &ConversationScope,
    ) -> Result<Vec<QuestionBatch>, HostError> {
        self.ensure_agent(scope)?;
        Ok(self.store.list_batches(scope, self.now()?).await?)
    }

    pub async fn save_question_batch(
        &self,
        scope: &ConversationScope,
        batch_id: agent_core::identity::QuestionBatchId,
        revision: u32,
        answers: BatchAnswers,
    ) -> Result<QuestionBatch, HostError> {
        self.ensure_agent(scope)?;
        Ok(self
            .store
            .save_batch(scope, batch_id, revision, answers, self.now()?)
            .await?)
    }

    async fn scoped_question(
        &self,
        scope: &ConversationScope,
        question_id: QuestionId,
    ) -> Result<UserQuestion, HostError> {
        self.ensure_agent(scope)?;
        let question = self
            .store
            .get_question(&self.config.agent_did, question_id)
            .await?;
        if question.conversation_id != scope.conversation_id {
            return Err(QuestionStoreError::NotFound.into());
        }
        Ok(question)
    }

    pub async fn answer_question(
        &self,
        scope: &ConversationScope,
        question_id: QuestionId,
        answer: QuestionAnswer,
    ) -> Result<UserQuestion, HostError> {
        let _ = self.scoped_question(scope, question_id).await?;
        let now = self.now()?;
        Ok(self
            .store
            .answer_question(&self.config.agent_did, question_id, answer, now)
            .await?)
    }

    pub async fn decline_question(
        &self,
        scope: &ConversationScope,
        question_id: QuestionId,
    ) -> Result<UserQuestion, HostError> {
        let _ = self.scoped_question(scope, question_id).await?;
        let now = self.now()?;
        Ok(self
            .store
            .decline_question(&self.config.agent_did, question_id, now)
            .await?)
    }

    pub async fn cancel_question(
        &self,
        scope: &ConversationScope,
        question_id: QuestionId,
    ) -> Result<UserQuestion, HostError> {
        let _ = self.scoped_question(scope, question_id).await?;
        let now = self.now()?;
        Ok(self
            .store
            .cancel_question(&self.config.agent_did, question_id, now)
            .await?)
    }

    pub async fn cancel_session_questions(
        &self,
        scope: &ConversationScope,
    ) -> Result<usize, HostError> {
        self.ensure_agent(scope)?;
        let now = self.now()?;
        Ok(self.store.cancel_questions_for_scope(scope, now).await?)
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

    fn prepare_terminal_action(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        action_id: &str,
        parameters: serde_json::Value,
    ) -> Result<PreparedAction, HostError> {
        if scope.agent_did != self.config.agent_did {
            return Err(HostError::Denied);
        }
        let revision = self.policy.revision().ok_or(HostError::PolicyUnavailable)?;
        let action_id =
            ActionId::try_from(action_id.to_owned()).map_err(|_| HostError::InvalidConfig)?;
        let context = ActionContext {
            owner: self.config.owner,
            agent_did: self.config.agent_did.clone(),
            device: self.config.device_id,
            task: TaskId::from(Uuid::now_v7()),
            request_id,
            attempt_id: Uuid::now_v7(),
        };
        let resource =
            ActionResource::new(self.config.agent_did.clone(), terminal::RESOURCE.to_owned())
                .map_err(|_| HostError::InvalidConfig)?;
        let facts = ActionFacts {
            action_id: action_id.clone(),
            context,
            target: ActionTarget {
                resource,
                data_scope: DataScope::AgentPrivate,
                destination: ActionDestination::Local,
                plugin: None,
            },
            policy_revision: revision,
        };
        let proposal: ActionProposal =
            serde_json::from_value(json!({ "action_id": action_id.as_str() }))
                .map_err(|_| HostError::InvalidConfig)?;
        prepare_action(proposal, facts, parameters).map_err(|_| HostError::InvalidConfig)
    }

    async fn authorize_terminal_action(&self, action: &PreparedAction) -> Result<(), HostError> {
        match authorize_action(
            &self.policy,
            self.audit.as_ref(),
            self.grants.as_ref(),
            self.approver.as_ref(),
            action,
            None,
            true,
        )
        .await
        {
            Ok(_) => Ok(()),
            Err(
                AuthorizationError::Denied
                | AuthorizationError::Expired
                | AuthorizationError::Revoked,
            ) => Err(HostError::Denied),
            Err(AuthorizationError::Unavailable) => Err(HostError::PolicyUnavailable),
        }
    }

    fn append_terminal_outcome(
        &self,
        action: &PreparedAction,
        outcome_code: &str,
    ) -> Result<(), HostError> {
        let outcome = match outcome_code {
            "completed" => AuditExecutionOutcome::Succeeded,
            "permission_denied" | "policy_denied" => AuditExecutionOutcome::Denied,
            "terminal_closed" => AuditExecutionOutcome::Cancelled,
            _ => AuditExecutionOutcome::Failed,
        };
        let code = AuditCode::new(outcome_code)
            .map_err(|_| HostError::Audit(AuditStoreError::InvalidEvent))?;
        let draft = AuditEventDraft {
            subject: AuditSubject::for_action(action),
            correlation: AuditCorrelation::for_action(action),
            body: AuditEventBody::ExecutionOutcome { outcome, code },
        };
        self.audit
            .append(draft)
            .map(|_| ())
            .map_err(|_| HostError::Audit(AuditStoreError::Unavailable))
    }

    /// 应用新的权限模式：在同一把终端锁内更新共享句柄并关闭启动模式宽于新模式的终端。
    ///
    /// 终端输入、读取、缩放与新开终端都在同一把锁内读取当前模式，因此降级期间到达的
    /// 输入不会进入已不合规的终端，降级后新开的终端也不会沿用旧模式；被关闭的会话按
    /// 现有 `terminal.close` 审计契约记录为取消（`terminal_closed`）。
    pub fn set_permission_mode(&self, mode: PermissionMode) -> Result<(), HostError> {
        let closed = {
            let mut terminals = self
                .terminals
                .lock()
                .map_err(|_| TerminalError::Unavailable)?;
            self.config.permission_mode.set(mode);
            terminals.close_exceeding(mode)
        };
        self.audit_closed_terminals(closed);
        Ok(())
    }

    /// 为模式收紧触发的终端关闭写入现有 terminal.close 取消结果，不新增审计事件类型。
    fn audit_closed_terminals(&self, closed: Vec<terminal::ClosedTerminal>) {
        for terminal in closed {
            let Ok(action) = self.prepare_terminal_action(
                &terminal.scope,
                Uuid::now_v7(),
                terminal::CLOSE_ACTION,
                json!({ "terminal_id": terminal.terminal_id }),
            ) else {
                continue;
            };
            let _ = self.append_terminal_outcome(&action, "terminal_closed");
        }
    }

    /// 在授权与权限模式检查后创建 PTY 终端会话。
    pub async fn open_terminal(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        cols: Option<u16>,
        rows: Option<u16>,
    ) -> Result<TerminalOpened, HostError> {
        let (cols, rows) = terminal::normalize_size(cols, rows)?;
        let action = self.prepare_terminal_action(
            scope,
            request_id,
            terminal::OPEN_ACTION,
            json!({ "cols": cols, "rows": rows }),
        )?;
        if self.config.permission_mode.get() == PermissionMode::ReadOnly {
            self.append_terminal_outcome(&action, "permission_denied")?;
            return Err(TerminalError::PermissionDenied.into());
        }
        self.authorize_terminal_action(&action).await?;
        let workspace = self
            .workspace
            .resolve(scope)
            .await
            .map_err(|_| TerminalError::Unavailable)?;
        let (closed, result) = {
            let mut terminals = self
                .terminals
                .lock()
                .map_err(|_| TerminalError::Unavailable)?;
            let requested_mode = self.config.permission_mode.get();
            let closed = terminals.close_exceeding(requested_mode);
            // Worker 在 Full Access 下仍按 Workspace Write 沙箱启动终端。
            let mode = if workspace.role == SessionRole::Worker
                && requested_mode == PermissionMode::FullAccess
            {
                PermissionMode::WorkspaceWrite
            } else {
                requested_mode
            };
            let result = terminals.open(scope, &workspace.root, mode, cols, rows);
            (closed, result)
        };
        self.audit_closed_terminals(closed);
        match result {
            Ok(opened) => {
                self.append_terminal_outcome(&action, "completed")?;
                Ok(opened)
            }
            Err(error) => {
                let _ = self.append_terminal_outcome(&action, error.code());
                Err(error.into())
            }
        }
    }

    /// 读取终端输出快照（按绝对字节游标），并返回运行/退出状态。
    pub fn read_terminal(
        &self,
        scope: &ConversationScope,
        terminal_id: &str,
        cursor: u64,
    ) -> Result<TerminalSnapshot, HostError> {
        let (closed, result) = {
            let mut terminals = self
                .terminals
                .lock()
                .map_err(|_| TerminalError::Unavailable)?;
            let mode = self.config.permission_mode.get();
            let closed = terminals.close_exceeding(mode);
            let result = terminals.snapshot(scope, terminal_id, cursor);
            (closed, result)
        };
        self.audit_closed_terminals(closed);
        Ok(result?)
    }

    /// 向终端会话写入用户输入；只把字节数等元数据送入策略与审计，不记录原文。
    pub async fn input_terminal(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        terminal_id: &str,
        data: &str,
    ) -> Result<(), HostError> {
        let terminal_id = terminal::normalize_id(terminal_id)?;
        terminal::validate_input(data)?;
        let action = self.prepare_terminal_action(
            scope,
            request_id,
            terminal::INPUT_ACTION,
            json!({ "terminal_id": terminal_id, "bytes": data.len() }),
        )?;
        if self.config.permission_mode.get() == PermissionMode::ReadOnly {
            self.append_terminal_outcome(&action, "permission_denied")?;
            return Err(TerminalError::PermissionDenied.into());
        }
        self.authorize_terminal_action(&action).await?;
        let (closed, result) = {
            let mut terminals = self
                .terminals
                .lock()
                .map_err(|_| TerminalError::Unavailable)?;
            let mode = self.config.permission_mode.get();
            let closed = terminals.close_exceeding(mode);
            let result = terminals.input(scope, &terminal_id, data);
            (closed, result)
        };
        self.audit_closed_terminals(closed);
        match result {
            Ok(()) => {
                self.append_terminal_outcome(&action, "completed")?;
                Ok(())
            }
            Err(error) => {
                let _ = self.append_terminal_outcome(&action, error.code());
                Err(error.into())
            }
        }
    }

    /// 调整 PTY 尺寸；只作用于已存在的本会话终端。
    pub fn resize_terminal(
        &self,
        scope: &ConversationScope,
        terminal_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(), HostError> {
        terminal::validate_size(cols, rows)?;
        let terminal_id = terminal::normalize_id(terminal_id)?;
        let (closed, result) = {
            let mut terminals = self
                .terminals
                .lock()
                .map_err(|_| TerminalError::Unavailable)?;
            let mode = self.config.permission_mode.get();
            let closed = terminals.close_exceeding(mode);
            let result = terminals.resize(scope, &terminal_id, cols, rows);
            (closed, result)
        };
        self.audit_closed_terminals(closed);
        Ok(result?)
    }

    /// 关闭终端并清理其进程组；未知或已关闭的终端按幂等成功处理。
    pub async fn close_terminal(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        terminal_id: &str,
    ) -> Result<(), HostError> {
        let terminal_id = terminal::normalize_id(terminal_id)?;
        let action = self.prepare_terminal_action(
            scope,
            request_id,
            terminal::CLOSE_ACTION,
            json!({ "terminal_id": terminal_id }),
        )?;
        self.authorize_terminal_action(&action).await?;
        let existed = self
            .terminals
            .lock()
            .map_err(|_| TerminalError::Unavailable)?
            .close(scope, &terminal_id)?;
        let _ = self.append_terminal_outcome(
            &action,
            if existed {
                "completed"
            } else {
                "terminal_not_found"
            },
        );
        Ok(())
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

    pub async fn capture_memory(
        &self,
        kind: MemoryKind,
        content: String,
        provenance: MemoryProvenance,
        source_ref: Option<String>,
    ) -> Result<MemoryItem, HostError> {
        self.capture_memory_with_sensitivity(
            kind,
            content,
            MemorySensitivity::Normal,
            provenance,
            source_ref,
        )
        .await
    }

    pub async fn capture_memory_with_sensitivity(
        &self,
        kind: MemoryKind,
        content: String,
        sensitivity: MemorySensitivity,
        provenance: MemoryProvenance,
        source_ref: Option<String>,
    ) -> Result<MemoryItem, HostError> {
        let now = self.now()?;
        Ok(MemoryService::new(&self.store)
            .capture_scoped_with_sensitivity(
                self.config.agent_did.clone(),
                MemoryScopeKind::Global,
                None,
                kind,
                content,
                sensitivity,
                provenance,
                source_ref,
                now,
            )
            .await?)
    }

    pub async fn search_memory(
        &self,
        mut query: MemoryQuery,
    ) -> Result<Vec<MemoryMatch>, HostError> {
        if query.as_of.is_none() {
            query.as_of = Some(self.now()?);
        }
        Ok(MemoryService::new(&self.store)
            .search(&self.config.agent_did, query)
            .await?)
    }

    pub async fn list_memory_candidates(&self, limit: usize) -> Result<Vec<MemoryItem>, HostError> {
        Ok(MemoryService::new(&self.store)
            .list_candidates(&self.config.agent_did, limit)
            .await?)
    }

    pub async fn confirm_memory(&self, memory_id: MemoryId) -> Result<MemoryItem, HostError> {
        let now = self.now()?;
        Ok(MemoryService::new(&self.store)
            .confirm(&self.config.agent_did, memory_id, now)
            .await?)
    }

    pub async fn dismiss_memory(&self, memory_id: MemoryId) -> Result<MemoryItem, HostError> {
        let now = self.now()?;
        Ok(MemoryService::new(&self.store)
            .dismiss(&self.config.agent_did, memory_id, now)
            .await?)
    }

    pub async fn inspect_memory(&self, memory_id: MemoryId) -> Result<MemoryItem, HostError> {
        Ok(MemoryService::new(&self.store)
            .inspect(&self.config.agent_did, memory_id)
            .await?)
    }

    pub async fn delete_memory(&self, memory_id: MemoryId) -> Result<(), HostError> {
        Ok(MemoryService::new(&self.store)
            .delete(&self.config.agent_did, memory_id)
            .await?)
    }

    pub async fn export_memory(
        &self,
        scope_kind: Option<MemoryScopeKind>,
        scope_id: Option<String>,
        limit: usize,
    ) -> Result<Vec<MemoryItem>, HostError> {
        Ok(MemoryService::new(&self.store)
            .export_scope(
                &self.config.agent_did,
                scope_kind,
                scope_id.as_deref(),
                limit.clamp(1, 100),
            )
            .await?)
    }

    pub async fn forget_memory(
        &self,
        scope_kind: Option<MemoryScopeKind>,
        scope_id: Option<String>,
    ) -> Result<usize, HostError> {
        Ok(MemoryService::new(&self.store)
            .forget_scope(&self.config.agent_did, scope_kind, scope_id.as_deref())
            .await?)
    }

    pub async fn list_trips(&self, limit: usize) -> Result<Vec<Trip>, HostError> {
        let limit = limit.clamp(1, MAX_TRIP_LIST_LIMIT);
        let service = TripService::new(&self.store, &self.store);
        service
            .list_trips(&self.config.agent_did, limit)
            .await
            .map_err(|error| HostError::TripTool(trips::trip_service_error_code(error)))
    }

    pub async fn trip_dossier(
        &self,
        trip_id: TripId,
        limit: usize,
    ) -> Result<TripDossier, HostError> {
        let limit = limit.clamp(1, MAX_TRIP_LIST_LIMIT);
        trips::load_dossier(&self.store, &self.config.agent_did, trip_id, limit)
            .await
            .map_err(|error| HostError::TripTool(trips::trip_service_error_code(error)))
    }

    /// 桌面 UI 的行程写入入口，与模型工具共享同一套白名单校验与 TripService 用例。
    pub async fn apply_trip_update(
        &self,
        arguments: serde_json::Value,
    ) -> Result<serde_json::Value, HostError> {
        let now = self.now()?;
        match trips::run_update(&self.store, &self.config.agent_did, now, &arguments).await {
            ToolOutcome::Result { value } => Ok(value),
            ToolOutcome::Error { code } => {
                Err(HostError::TripTool(trips::stable_error_code(&code)))
            }
        }
    }

    fn now(&self) -> Result<DateTime<Utc>, HostError> {
        (self.clock)().ok_or(HostError::ClockUnavailable)
    }
}

/// 共享审计写入：工具与模型路径使用同一套事件构造与执行结果映射。
struct AuditEvents<'a> {
    sink: &'a dyn AuditSink,
}

impl AuditEvents<'_> {
    fn append(&self, action: &PreparedAction, body: AuditEventBody) -> Result<(), ()> {
        let draft = AuditEventDraft {
            subject: AuditSubject::for_action(action),
            correlation: AuditCorrelation::for_action(action),
            body,
        };
        self.sink.append(draft).map(|_| ()).map_err(|_| ())
    }

    fn decision(&self, action: &PreparedAction, evaluation: &PolicyEvaluation) -> Result<(), ()> {
        let revision = evaluation.policy_revision().ok_or(())?;
        self.append(
            action,
            AuditEventBody::PolicyDecision {
                decision: evaluation.decision(),
                reason: evaluation.reason(),
                policy_revision: revision,
            },
        )
    }

    fn approval(&self, action: &PreparedAction, verified: &VerifiedApproval) -> Result<(), ()> {
        self.append(
            action,
            AuditEventBody::ApprovalOutcome {
                outcome: AuditApprovalOutcome::Approved,
                evidence_id: Some(verified.evidence_id()),
                expires_at: Some(verified.expires_at()),
                max_uses: Some(verified.max_uses()),
            },
        )
    }

    fn grant_issued(
        &self,
        action: &PreparedAction,
        grant: GrantId,
        issuance: &GrantIssuance<'_>,
    ) -> Result<(), ()> {
        self.append(
            action,
            AuditEventBody::GrantIssued {
                grant_id: grant,
                evidence_id: issuance.evidence_id(),
                expires_at: issuance.expires_at(),
                max_uses: issuance.max_uses(),
            },
        )
    }

    fn grant_used(&self, action: &PreparedAction, grant: GrantId) -> Result<(), ()> {
        self.append(
            action,
            AuditEventBody::GrantUsed {
                grant_id: grant,
                use_number: 1,
            },
        )
    }

    fn outcome(&self, action: &PreparedAction, code: &str) -> Result<(), ()> {
        let outcome = match code {
            "completed" => AuditExecutionOutcome::Succeeded,
            "policy_denied" => AuditExecutionOutcome::Denied,
            "unknown_outcome" => AuditExecutionOutcome::Unknown,
            "cancelled" => AuditExecutionOutcome::Cancelled,
            _ => AuditExecutionOutcome::Failed,
        };
        let code = AuditCode::new(code).map_err(|_| ())?;
        self.append(action, AuditEventBody::ExecutionOutcome { outcome, code })
    }
}

/// 授权流程结果：Allow 不带 grant；L2 携带已签发（工具路径已消费）的 grant。
enum AuthorizationFlow {
    Allowed,
    Granted {
        evaluation: PolicyEvaluation,
        grant: GrantId,
    },
}

/// 唯一授权实现：策略评估与决策审计、审批与审批审计、签发 grant 与授权审计、可选立即消费。
/// 工具调用（consume_now = true）与模型出站（false，由凭据代理消费）共用这条路径。
async fn authorize_action(
    policy: &LocalPolicy,
    audit: &dyn AuditSink,
    grants: &dyn GrantStore,
    approver: &dyn ActionApprover,
    action: &PreparedAction,
    plugin: Option<VerifiedPlugin<'_>>,
    consume_now: bool,
) -> Result<AuthorizationFlow, AuthorizationError> {
    let revision = policy.revision().ok_or(AuthorizationError::Unavailable)?;
    let evaluation = policy.evaluate(action, SubjectTrust::Verified, plugin);
    if evaluation.policy_revision() != Some(revision)
        || evaluation.policy_revision() != Some(action.facts().policy_revision)
    {
        return Err(AuthorizationError::Unavailable);
    }
    let events = AuditEvents { sink: audit };
    events
        .decision(action, &evaluation)
        .map_err(|_| AuthorizationError::Unavailable)?;
    match evaluation.decision() {
        PolicyDecision::Allow => Ok(AuthorizationFlow::Allowed),
        PolicyDecision::Deny => Err(AuthorizationError::Denied),
        PolicyDecision::RequireApproval => {
            let verified = approver
                .verify(action, &evaluation, chrono::TimeDelta::seconds(90), 1)
                .await
                .map_err(|_| AuthorizationError::Denied)?;
            events
                .approval(action, &verified)
                .map_err(|_| AuthorizationError::Unavailable)?;
            let access = GrantAccess::new(action, &evaluation)
                .map_err(|_| AuthorizationError::Unavailable)?;
            let issuance = GrantIssuance::new(access, verified)
                .map_err(|_| AuthorizationError::Unavailable)?;
            let grant = grants
                .issue(&issuance)
                .map_err(|_| AuthorizationError::Unavailable)?;
            events
                .grant_issued(action, grant, &issuance)
                .map_err(|_| AuthorizationError::Unavailable)?;
            if consume_now {
                grants
                    .consume(
                        grant,
                        &GrantAccess::new(action, &evaluation)
                            .map_err(|_| AuthorizationError::Unavailable)?,
                    )
                    .map_err(|_| AuthorizationError::Unavailable)?;
                events
                    .grant_used(action, grant)
                    .map_err(|_| AuthorizationError::Unavailable)?;
            }
            Ok(AuthorizationFlow::Granted { evaluation, grant })
        }
    }
}

/// 宿主策略授权：为每次出站模型请求和工具调用构造动作事实，评估本地策略并写入审计。
struct PolicyAuthorizer<'a> {
    policy: &'a LocalPolicy,
    audit: &'a dyn AuditSink,
    config: &'a HostConfig,
    grants: &'a dyn GrantStore,
    approver: &'a dyn ActionApprover,
    wasm_plugins: &'a HashMap<String, WasmPluginPolicy>,
    tool_destinations: &'a HashMap<String, ActionDestination>,
}

impl<'a> PolicyAuthorizer<'a> {
    fn build_action<'s>(
        &'s self,
        facts: AuthFacts<'_>,
    ) -> Result<(PreparedAction, Option<VerifiedPlugin<'s>>), AuthorizationError> {
        let revision = self
            .policy
            .revision()
            .ok_or(AuthorizationError::Unavailable)?;
        let plugin = match &facts.kind {
            AuthKind::Tool(tool) => self.wasm_plugins.get(tool.tool),
            AuthKind::Model(_) => None,
        };
        let (action_id, resource, destination, data_scope, parameters) = match facts.kind {
            AuthKind::Model(request) => {
                let bytes =
                    serde_json::to_vec(request).map_err(|_| AuthorizationError::Unavailable)?;
                (
                    "model.invoke",
                    format!("conversation/{}", Uuid::from(facts.conversation)),
                    ActionDestination::Https(self.config.model_destination.clone()),
                    DataScope::AgentPrivate,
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
                    DataScope::AgentPrivate,
                    tool.arguments.clone(),
                )
            }
        };
        let action_id = ActionId::try_from(action_id.to_owned())
            .map_err(|_| AuthorizationError::Unavailable)?;
        let context = ActionContext {
            owner: self.config.owner,
            agent_did: self.config.agent_did.clone(),
            device: self.config.device_id,
            task: facts.task,
            request_id: Uuid::from(facts.execution),
            attempt_id: Uuid::now_v7(),
        };
        let resource = ActionResource::new(self.config.agent_did.clone(), resource)
            .map_err(|_| AuthorizationError::Unavailable)?;
        let facts = ActionFacts {
            action_id: action_id.clone(),
            context,
            target: ActionTarget {
                resource,
                data_scope,
                destination,
                plugin: plugin.map(|plugin| plugin.artifact.clone()),
            },
            policy_revision: revision,
        };
        let proposal: ActionProposal =
            serde_json::from_value(json!({ "action_id": action_id.as_str() }))
                .map_err(|_| AuthorizationError::Unavailable)?;
        let action = prepare_action(proposal, facts, parameters)
            .map_err(|_| AuthorizationError::Unavailable)?;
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
        let evaluation = self.policy.evaluate(&action, SubjectTrust::Verified, None);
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
        authorize_action(
            self.policy,
            self.audit,
            self.grants,
            self.approver,
            &action,
            plugin,
            true,
        )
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
        AuditEvents { sink: self.audit }
            .outcome(&action, code)
            .map_err(|_| AuthorizationError::Unavailable)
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
        let revision = self
            .policy
            .revision()
            .ok_or(ModelTransportError::Unavailable)?;
        let context = ActionContext {
            owner: self.owner,
            agent_did: self.agent_did.clone(),
            device: self.device,
            task: TaskId::from(Uuid::now_v7()),
            request_id: Uuid::now_v7(),
            attempt_id: Uuid::now_v7(),
        };
        let resource = ActionResource::new(
            self.agent_did.clone(),
            scope.provider().resource_reference(),
        )
        .map_err(|_| ModelTransportError::Unavailable)?;
        let facts = ActionFacts {
            action_id: scope.action_id().clone(),
            context,
            target: ActionTarget {
                resource,
                data_scope: DataScope::AgentPrivate,
                destination: ActionDestination::Https(scope.destination().clone()),
                plugin: None,
            },
            policy_revision: revision,
        };
        let proposal: ActionProposal =
            serde_json::from_value(json!({ "action_id": scope.action_id().as_str() }))
                .map_err(|_| ModelTransportError::Unavailable)?;
        let parameters = json!({
            "payload": payload,
            "credential_reference": self.reference.id().to_string(),
        });
        let action = prepare_action(proposal, facts, parameters)
            .map_err(|_| ModelTransportError::Unavailable)?;
        // 模型动作固定为 L2：只有签发了 grant 才能调用凭据代理；评估、审批与审计由共享授权实现完成。
        let AuthorizationFlow::Granted { evaluation, grant } = authorize_action(
            self.policy.as_ref(),
            self.audit.as_ref(),
            self.grants.as_ref(),
            self.approver.as_ref(),
            &action,
            None,
            false,
        )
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
        let events = AuditEvents {
            sink: self.audit.as_ref(),
        };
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
                let _ = events.outcome(&action, "failed");
                map_credential_error(error)
            })?;
        events
            .grant_used(&action, grant)
            .map_err(|_| ModelTransportError::Unavailable)?;
        let result = classify_model_response(response.status(), response.body());
        let code = if result.is_ok() {
            "completed"
        } else {
            "failed"
        };
        events
            .outcome(&action, code)
            .map_err(|_| ModelTransportError::Unavailable)?;
        result
    }

    async fn send_stream(
        &self,
        body: Vec<u8>,
        on_chunk: &(dyn for<'a> Fn(&'a [u8]) -> bool + Send + Sync),
    ) -> Result<(), ModelTransportError> {
        let (action, evaluation, grant) = self.prepare_authorized(body).await?;
        let events = AuditEvents {
            sink: self.audit.as_ref(),
        };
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
                let _ = events.outcome(&action, "failed");
                map_credential_error(error)
            })?;
        events
            .grant_used(&action, grant)
            .map_err(|_| ModelTransportError::Unavailable)?;
        let result = classify_model_response(response.status(), response.body()).map(|_| ());
        let code = if result.is_ok() {
            "completed"
        } else {
            "failed"
        };
        events
            .outcome(&action, code)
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
