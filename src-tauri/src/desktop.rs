//! 桌面组合根：配置本地目录、模型与宿主运行时。
//!
//! 首次运行由界面通过 `configure_provider` 收集模型配置，密钥写入本地受限权限凭据文件，
//! 非秘密字段写入 `provider.json`；模型可用后才允许发送消息。开发回显 provider
//! 只用于本地验证，不写入持久配置，也不会覆盖环境变量指定的模型。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use agent_app::agent::Cancellation;
use agent_app::catalog::Translator;
use agent_app::skill::SkillRoot;
use agent_core::conversation::ConversationScope;
use agent_core::credentials::CredentialSecret;
use agent_core::identity::{AgentDid, ConversationId, DeviceId, UserId};
use agent_core::security::{HttpsEndpoint, PermissionMode, PermissionModeHandle};
use agent_core::skill::SkillScope;
use agent_host::{
    ActionApprover, DesktopHost, HostConfig, HostError, McpSetup, ModelSetup, ReqwestHttpTransport,
    WorkspaceError,
};
use agent_infra::credentials::ReqwestCredentialTransport;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use uuid::Uuid;

use crate::approval::{ApprovalSigner, AutoApprover, FileApprovalSigner};
use crate::credential_store::LocalCredentialStore;

const PROVIDER_FILE: &str = "provider.json";
const SETTINGS_FILE: &str = "settings.json";
const DEFAULT_PROVIDER_ID: &str = "deepseek";
const DEFAULT_MODEL_NAME: &str = "deepseek-chat";
const DEFAULT_CONTEXT_WINDOW_TOKENS: usize = 64 * 1024;
const DEFAULT_MAX_OUTPUT_TOKENS: usize = 4 * 1024;
/// 重复工具调用由执行层防呆拦截；桌面端把模型轮次放宽到有界的 100 轮。
const DESKTOP_MAX_MODEL_ROUNDS: u32 = 100;
const DEFAULT_SAFETY_MARGIN_TOKENS: usize = 2 * 1024;
const MAX_PROVIDER_ID: usize = 64;
const MAX_MODEL_NAME: usize = 128;
const MAX_API_KEY: usize = 4096;

type Clock = Arc<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync>;

/// 暴露给界面的模型状态；只包含非秘密配置。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ProviderStatus {
    /// `configured`、`development` 或 `unconfigured`。
    pub mode: String,
    pub provider_id: String,
    pub model_name: String,
    pub endpoint: String,
}

impl ProviderStatus {
    fn unconfigured() -> Self {
        Self {
            mode: "unconfigured".to_owned(),
            provider_id: DEFAULT_PROVIDER_ID.to_owned(),
            model_name: DEFAULT_MODEL_NAME.to_owned(),
            endpoint: String::new(),
        }
    }

    fn development() -> Self {
        Self {
            mode: "development".to_owned(),
            provider_id: DEFAULT_PROVIDER_ID.to_owned(),
            model_name: "echo".to_owned(),
            endpoint: String::new(),
        }
    }

    fn configured(settings: &ProviderFile) -> Self {
        Self {
            mode: "configured".to_owned(),
            provider_id: settings.provider_id.clone(),
            model_name: settings.model_name.clone(),
            endpoint: settings.endpoint.clone(),
        }
    }

    /// 界面据此决定是否必须停留在首启配置，以及是否允许发送消息。
    pub fn is_ready(&self) -> bool {
        self.mode == "configured" || self.mode == "development"
    }
}

/// `configure_provider` 的输入。API key 只经 IPC 进入，不写入磁盘。
#[derive(Debug, Deserialize)]
pub struct ProviderInput {
    pub endpoint: String,
    pub model_name: String,
    pub provider_id: Option<String>,
    pub api_key: String,
    #[serde(default)]
    pub context_window_tokens: Option<usize>,
    #[serde(default)]
    pub max_output_tokens: Option<usize>,
}

/// 持久化的非秘密模型配置。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct ProviderFile {
    provider_id: String,
    model_name: String,
    endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    context_window_tokens: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_output_tokens: Option<usize>,
}

impl ProviderFile {
    fn fields(
        provider_id: Option<&str>,
        model_name: &str,
        endpoint: &str,
        context_window_tokens: Option<usize>,
        max_output_tokens: Option<usize>,
    ) -> Result<Self, HostError> {
        let endpoint = endpoint.trim();
        let model_name = model_name.trim();
        let provider_id = provider_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(DEFAULT_PROVIDER_ID);
        let context_window = context_window_tokens.unwrap_or(DEFAULT_CONTEXT_WINDOW_TOKENS);
        let max_output = max_output_tokens.unwrap_or(DEFAULT_MAX_OUTPUT_TOKENS);
        if endpoint.is_empty()
            || endpoint.len() > 2048
            || model_name.is_empty()
            || model_name.len() > MAX_MODEL_NAME
            || provider_id.is_empty()
            || provider_id.len() > MAX_PROVIDER_ID
            || model_name.chars().any(char::is_control)
            || !provider_id.bytes().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'.' | b'_' | b'-')
            })
            || context_window_tokens == Some(0)
            || context_window_tokens.is_some_and(|window| window > 10_000_000)
            || max_output_tokens == Some(0)
            || max_output_tokens.is_some_and(|output| output > 1_000_000)
            || context_window <= max_output.saturating_add(DEFAULT_SAFETY_MARGIN_TOKENS)
        {
            return Err(HostError::InvalidConfig);
        }
        HttpsEndpoint::try_from(endpoint).map_err(|_| HostError::InvalidConfig)?;
        Ok(Self {
            provider_id: provider_id.to_owned(),
            model_name: model_name.to_owned(),
            endpoint: endpoint.to_owned(),
            context_window_tokens,
            max_output_tokens,
        })
    }

    fn validate(input: ProviderInput) -> Result<(Self, String), HostError> {
        let settings = Self::fields(
            input.provider_id.as_deref(),
            &input.model_name,
            &input.endpoint,
            input.context_window_tokens,
            input.max_output_tokens,
        )?;
        let api_key = input.api_key.trim();
        if api_key.is_empty()
            || api_key.len() > MAX_API_KEY
            || api_key.chars().any(char::is_control)
        {
            return Err(HostError::InvalidConfig);
        }
        Ok((settings, api_key.to_owned()))
    }

    fn validate_loaded(self) -> Result<Self, HostError> {
        Self::fields(
            Some(self.provider_id.as_str()),
            self.model_name.as_str(),
            self.endpoint.as_str(),
            self.context_window_tokens,
            self.max_output_tokens,
        )
    }
}

fn provider_path(data_directory: &Path) -> PathBuf {
    data_directory.join(PROVIDER_FILE)
}

/// 原子写入非秘密模型配置；不会写入 API key。
fn write_provider_file(data_directory: &Path, settings: &ProviderFile) -> std::io::Result<()> {
    std::fs::create_dir_all(data_directory)?;
    let temporary = data_directory.join(format!(".provider-{}.tmp", Uuid::now_v7()));
    let body = serde_json::to_vec_pretty(settings).map_err(std::io::Error::other)?;
    std::fs::write(&temporary, body)?;
    std::fs::rename(&temporary, provider_path(data_directory))?;
    Ok(())
}

/// 读取持久化配置；缺失或损坏时按未配置处理，由界面重新收集。
fn read_provider_file(data_directory: &Path) -> Option<ProviderFile> {
    let body = std::fs::read(provider_path(data_directory)).ok()?;
    match serde_json::from_slice::<ProviderFile>(&body)
        .ok()
        .and_then(|settings| settings.validate_loaded().ok())
    {
        Some(settings) => Some(settings),
        None => {
            eprintln!("The saved provider configuration is invalid; first-run setup is required.");
            None
        }
    }
}

/// 持久化的桌面用户设置（非秘密）。默认权限模式为 `workspace_write`。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
struct DesktopSettings {
    /// 三态权限模式；缺少时按下方的旧版 `external_tools_trusted` 迁移。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    permission_mode: Option<PermissionMode>,
    /// 旧版双态设置，只用于读取既有 settings.json，保存新设置时移除。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    external_tools_trusted: Option<bool>,
    /// 可选的工作区根目录；配置必须使用绝对路径，缺省使用用户主目录下的 SomaWorkspace。
    #[serde(default)]
    workspace_root: Option<PathBuf>,
}

impl DesktopSettings {
    fn effective_permission_mode(&self) -> PermissionMode {
        self.permission_mode.unwrap_or_else(|| {
            if self.external_tools_trusted == Some(true) {
                PermissionMode::FullAccess
            } else {
                PermissionMode::WorkspaceWrite
            }
        })
    }

    fn set_permission_mode(&mut self, mode: PermissionMode) {
        self.permission_mode = Some(mode);
        self.external_tools_trusted = None;
    }
}

fn settings_path(data_directory: &Path) -> PathBuf {
    data_directory.join(SETTINGS_FILE)
}

fn read_settings(data_directory: &Path) -> DesktopSettings {
    std::fs::read(settings_path(data_directory))
        .ok()
        .and_then(|body| serde_json::from_slice(&body).ok())
        .unwrap_or_default()
}

fn write_settings(data_directory: &Path, settings: &DesktopSettings) -> std::io::Result<()> {
    std::fs::create_dir_all(data_directory)?;
    let temporary = data_directory.join(format!(".settings-{}.tmp", Uuid::now_v7()));
    let body = serde_json::to_vec_pretty(settings).map_err(std::io::Error::other)?;
    std::fs::write(&temporary, body)?;
    std::fs::rename(&temporary, settings_path(data_directory))?;
    Ok(())
}

/// 校验工作区根目录：必须是已存在的绝对目录，返回规范化的路径。
fn normalize_workspace_root(path: &Path) -> Result<PathBuf, HostError> {
    if path.as_os_str().is_empty() || !path.is_absolute() {
        return Err(HostError::Workspace(WorkspaceError::InvalidPath));
    }
    let metadata = std::fs::metadata(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            HostError::Workspace(WorkspaceError::NotFound)
        } else {
            HostError::Workspace(WorkspaceError::Unavailable)
        }
    })?;
    if !metadata.is_dir() {
        return Err(HostError::Workspace(WorkspaceError::InvalidPath));
    }
    let canonical = std::fs::canonicalize(path)
        .map_err(|_| HostError::Workspace(WorkspaceError::Unavailable))?;
    if canonical.is_dir() {
        Ok(canonical)
    } else {
        Err(HostError::Workspace(WorkspaceError::InvalidPath))
    }
}

/// 当前生效的桌面运行时；更换模型时整体替换，避免两个宿主同时持有同一组数据库连接。
pub struct DesktopRuntime {
    pub host: Arc<DesktopHost>,
    pub provider: ProviderStatus,
    /// 启动时 `mcp.json` 未通过校验；服务器被禁用，界面只显示通用错误。
    pub mcp_config_error: bool,
}

struct DesktopSeed {
    app: AppHandle,
    agent_did: AgentDid,
    owner: UserId,
    device_id: DeviceId,
    data_directory: PathBuf,
    user_skills: PathBuf,
    project_skills: PathBuf,
    clock: Clock,
    permission_mode: PermissionModeHandle,
}

/// 当前正在运行的回合；请求 ID 防止迟到的清理误删下一轮。
pub struct ActiveTurn {
    pub request_id: Uuid,
    pub cancellation: Cancellation,
}

/// 前端命令共享的宿主状态。
pub struct AppState {
    seed: DesktopSeed,
    workspace_root: RwLock<PathBuf>,
    runtime: RwLock<DesktopRuntime>,
    pub translator: Translator,
    pub conversation: ConversationScope,
    /// 每个 Session 至多一个运行中的回合；不同 Session 可并发执行。
    pub active: Mutex<HashMap<ConversationId, ActiveTurn>>,
}

impl AppState {
    pub fn host(&self) -> Arc<DesktopHost> {
        self.runtime
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .host
            .clone()
    }

    pub fn app_handle(&self) -> AppHandle {
        self.seed.app.clone()
    }

    pub fn data_directory(&self) -> &Path {
        &self.seed.data_directory
    }

    /// 当前工作区根目录（绝对路径，可能已解析符号链接）。
    pub fn workspace_root(&self) -> PathBuf {
        self.workspace_root
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn provider(&self) -> ProviderStatus {
        self.runtime
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .provider
            .clone()
    }

    /// 当前运行时是否因 `mcp.json` 无效而禁用了 MCP。
    pub fn mcp_config_error(&self) -> bool {
        self.runtime
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .mcp_config_error
    }

    /// 当前权限模式。
    pub fn permission_mode(&self) -> PermissionMode {
        self.seed.permission_mode.get()
    }

    /// 持久化权限模式；切换后清除既有会话委托，下一次动作按新权限处理。
    /// 由宿主在同一把终端锁内更新模式并关闭超出新模式的终端。
    pub fn set_permission_mode(&self, mode: PermissionMode) -> Result<(), HostError> {
        self.ensure_idle()?;
        let mut settings = read_settings(&self.seed.data_directory);
        settings.set_permission_mode(mode);
        write_settings(&self.seed.data_directory, &settings)
            .map_err(|_| HostError::InvalidConfig)?;
        self.host().set_permission_mode(mode)
    }

    /// 切换工作区根目录：仅允许空闲时选择已存在的绝对目录。
    /// 先构建指向新根目录的运行时并持久化，再替换当前运行时，避免半更新状态。
    pub fn set_workspace_root(&self, path: &Path) -> Result<PathBuf, HostError> {
        self.ensure_idle()?;
        let root = normalize_workspace_root(path)?;
        let provider = self.provider();
        let (runtime, fell_back) = match provider.mode.as_str() {
            "configured" => {
                let source = select_startup_source(&self.seed.data_directory)?;
                match source {
                    StartupSource::Environment {
                        settings, api_key, ..
                    } => {
                        let setup =
                            configured_setup(&self.seed.data_directory, &settings, api_key)?;
                        let (runtime, fell_back) = build_runtime(
                            &self.seed,
                            &root,
                            setup,
                            ProviderStatus::configured(&settings),
                        )?;
                        (runtime, fell_back)
                    }
                    StartupSource::Persisted(settings) => {
                        let setup = configured_setup(&self.seed.data_directory, &settings, None)?;
                        let (runtime, fell_back) = build_runtime(
                            &self.seed,
                            &root,
                            setup,
                            ProviderStatus::configured(&settings),
                        )?;
                        (runtime, fell_back)
                    }
                    StartupSource::None => return Err(HostError::InvalidConfig),
                }
            }
            "development" => build_runtime(
                &self.seed,
                &root,
                ModelSetup::Development,
                ProviderStatus::development(),
            )?,
            _ => build_runtime(
                &self.seed,
                &root,
                ModelSetup::Development,
                ProviderStatus::unconfigured(),
            )?,
        };
        if fell_back && provider.mode == "configured" {
            return Err(HostError::InvalidConfig);
        }
        let mut settings = read_settings(&self.seed.data_directory);
        settings.workspace_root = Some(root.clone());
        write_settings(&self.seed.data_directory, &settings)
            .map_err(|_| HostError::InvalidConfig)?;
        self.replace_runtime(runtime);
        *self
            .workspace_root
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = root.clone();
        Ok(root)
    }

    fn ensure_idle(&self) -> Result<(), HostError> {
        let active = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !active.is_empty() {
            return Err(HostError::InvalidConfig);
        }
        Ok(())
    }

    /// 首启或更换模型：先组装并验证新宿主，再写持久配置并替换运行时。
    pub fn configure_provider(&self, input: ProviderInput) -> Result<(), HostError> {
        self.ensure_idle()?;
        let (settings, api_key) = ProviderFile::validate(input)?;
        let setup = configured_setup(&self.seed.data_directory, &settings, Some(api_key))?;
        let status = ProviderStatus::configured(&settings);
        let workspace_root = self.workspace_root();
        let (runtime, fell_back) = build_runtime(&self.seed, &workspace_root, setup, status)?;
        if fell_back {
            // 提供了新密钥仍然回落说明配置无法启用；不写文件，让界面留在首启页。
            return Err(HostError::InvalidConfig);
        }
        write_provider_file(&self.seed.data_directory, &settings)
            .map_err(|_| HostError::InvalidConfig)?;
        self.replace_runtime(runtime);
        Ok(())
    }

    /// 开发回显 provider：只在本次运行有效，不覆盖已保存的模型配置。
    pub fn use_development_provider(&self) -> Result<(), HostError> {
        self.ensure_idle()?;
        let workspace_root = self.workspace_root();
        let (runtime, _) = build_runtime(
            &self.seed,
            &workspace_root,
            ModelSetup::Development,
            ProviderStatus::development(),
        )?;
        self.replace_runtime(runtime);
        Ok(())
    }

    fn replace_runtime(&self, runtime: DesktopRuntime) {
        let previous = {
            let mut current = self
                .runtime
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            std::mem::replace(&mut *current, runtime)
        };
        // 旧宿主在替换后释放；调用方已确认没有进行中的回合。
        drop(previous);
    }
}

fn configured_setup(
    data_directory: &Path,
    settings: &ProviderFile,
    api_key: Option<String>,
) -> Result<ModelSetup, HostError> {
    let destination = HttpsEndpoint::try_from(settings.endpoint.as_str())
        .map_err(|_| HostError::InvalidConfig)?;
    let secret = match api_key {
        Some(value) => {
            Some(CredentialSecret::new(value.into_bytes()).map_err(|_| HostError::InvalidConfig)?)
        }
        None => None,
    };
    let store = Arc::new(LocalCredentialStore::new(data_directory));
    Ok(ModelSetup::Configured {
        provider_id: settings.provider_id.clone(),
        model_name: settings.model_name.clone(),
        destination,
        api_key: secret,
        catalog: Arc::clone(&store) as Arc<dyn agent_core::credentials::CredentialCatalog>,
        secrets: store as Arc<dyn agent_infra::credentials::CredentialSecretStore>,
        transport: Arc::new(
            ReqwestCredentialTransport::new().map_err(|_| HostError::InvalidConfig)?,
        ),
        context_window_tokens: settings.context_window_tokens,
        max_output_tokens: settings.max_output_tokens,
    })
}

fn build_runtime(
    seed: &DesktopSeed,
    workspace_root: &Path,
    setup: ModelSetup,
    provider: ProviderStatus,
) -> Result<(DesktopRuntime, bool), HostError> {
    let assembly =
        agent_host::assemble_model(setup, seed.owner, &seed.agent_did, Arc::clone(&seed.clock))?;
    let fell_back = assembly.fell_back_to_development;
    let (mcp_servers, mcp_config_error) = match crate::mcp_config::load(&seed.data_directory) {
        Ok(servers) => (servers, false),
        Err(error) => {
            eprintln!("Soma {error}; MCP servers are disabled for this launch.");
            (Vec::new(), true)
        }
    };
    let policy_document =
        crate::mcp_config::policy_with_mcp_rules(assembly.policy_document.clone(), &mcp_servers)
            .map_err(|_| HostError::InvalidConfig)?;
    let signer: Arc<dyn ApprovalSigner> = Arc::new(
        FileApprovalSigner::open(&seed.data_directory).map_err(|_| HostError::InvalidConfig)?,
    );
    // 所有 L2 动作自动签发审批证据，不展示审批卡片、不触发系统在场确认；policy、grant、
    // 凭据边界和审计仍走同一条授权路径。
    let action_approver: Arc<dyn ActionApprover> =
        Arc::new(AutoApprover::new(signer, Arc::clone(&seed.clock)));
    let loop_config = agent_app::agent::AgentLoopConfig {
        model_name: provider.model_name.clone(),
        max_model_rounds: DESKTOP_MAX_MODEL_ROUNDS,
        context_window_tokens: assembly
            .context_window_tokens
            .or(Some(DEFAULT_CONTEXT_WINDOW_TOKENS)),
        reserved_output_tokens: assembly
            .max_output_tokens
            .unwrap_or(DEFAULT_MAX_OUTPUT_TOKENS),
        memory_profile_enabled: true,
        memory_recall_enabled: true,
        trip_context_enabled: true,
        memory_extraction_enabled: true,
        ..Default::default()
    };
    let config = HostConfig {
        agent_did: seed.agent_did.clone(),
        owner: seed.owner,
        device_id: seed.device_id,
        data_directory: seed.data_directory.clone(),
        conversation_database: seed.data_directory.join("conversation.sqlite"),
        audit_database: seed.data_directory.join("audit.sqlite"),
        grant_database: seed.data_directory.join("grants.sqlite"),
        workspace_root: Some(workspace_root.to_path_buf()),
        permission_mode: seed.permission_mode.clone(),
        skill_roots: vec![
            SkillRoot {
                scope: SkillScope::User,
                directory: seed.user_skills.clone(),
            },
            SkillRoot {
                scope: SkillScope::Project,
                directory: seed.project_skills.clone(),
            },
        ],
        policy_document,
        model_destination: assembly.destination,
        instructions: agent_host::DEFAULT_INSTRUCTIONS.to_owned(),
        loop_config,
        approver: action_approver,
        model_credential: assembly.credential,
        wasm_tools: Vec::new(),
        plugin_hooks: Vec::new(),
        http_transport: Some(Arc::new(ReqwestHttpTransport::new()?)),
        mcp: McpSetup {
            servers: mcp_servers,
            transport: None,
            secrets: None,
        },
    };
    let host = DesktopHost::open(config, assembly.provider, Arc::clone(&seed.clock))?;
    Ok((
        DesktopRuntime {
            host: Arc::new(host),
            provider,
            mcp_config_error,
        },
        fell_back,
    ))
}

/// 启动时的模型来源；环境变量优先，其次是 `provider.json`，否则等待首启配置。
enum StartupSource {
    Environment {
        settings: ProviderFile,
        api_key: Option<String>,
        explicit_key: bool,
    },
    Persisted(ProviderFile),
    None,
}

fn select_startup_source(data_directory: &Path) -> Result<StartupSource, HostError> {
    let endpoint = std::env::var("SOMA_MODEL_ENDPOINT")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    if let Some(endpoint) = endpoint {
        let provider_id = std::env::var("SOMA_MODEL_PROVIDER")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        let model_name = std::env::var("SOMA_MODEL_NAME")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_MODEL_NAME.to_owned());
        let api_key = std::env::var("SOMA_MODEL_API_KEY")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        let explicit_key = api_key.is_some();
        let settings =
            ProviderFile::fields(provider_id.as_deref(), &model_name, &endpoint, None, None)?;
        if let Some(key) = api_key.as_deref() {
            if key.len() > MAX_API_KEY || key.chars().any(char::is_control) {
                return Err(HostError::InvalidConfig);
            }
        }
        return Ok(StartupSource::Environment {
            settings,
            api_key,
            explicit_key,
        });
    }
    if let Some(settings) = read_provider_file(data_directory) {
        return Ok(StartupSource::Persisted(settings));
    }
    Ok(StartupSource::None)
}

fn build_startup_runtime(
    seed: &DesktopSeed,
    workspace_root: &Path,
) -> Result<DesktopRuntime, HostError> {
    let source = select_startup_source(&seed.data_directory)?;
    match source {
        StartupSource::Environment {
            settings,
            api_key,
            explicit_key,
        } => {
            let setup = configured_setup(&seed.data_directory, &settings, api_key)?;
            let (mut runtime, fell_back) = build_runtime(
                seed,
                workspace_root,
                setup,
                ProviderStatus::configured(&settings),
            )?;
            if fell_back {
                eprintln!(
                    "SOMA_MODEL_ENDPOINT is set but {}; using the development echo provider. \
                     Set SOMA_MODEL_API_KEY once to provision the local credential file.",
                    if explicit_key {
                        "the provided key could not be stored"
                    } else {
                        "no API key is available"
                    }
                );
                runtime.provider = ProviderStatus::development();
            } else {
                eprintln!(
                    "Soma desktop is using the configured model provider at {} (credential in the local credential file).",
                    settings.endpoint
                );
            }
            Ok(runtime)
        }
        StartupSource::Persisted(settings) => {
            let setup = configured_setup(&seed.data_directory, &settings, None)?;
            let (mut runtime, fell_back) = build_runtime(
                seed,
                workspace_root,
                setup,
                ProviderStatus::configured(&settings),
            )?;
            if fell_back {
                eprintln!(
                    "The saved model configuration could not be loaded from the local credential file; first-run setup is required."
                );
                runtime.provider = ProviderStatus::unconfigured();
            }
            Ok(runtime)
        }
        StartupSource::None => {
            let (runtime, _) = build_runtime(
                seed,
                workspace_root,
                ModelSetup::Development,
                ProviderStatus::unconfigured(),
            )?;
            Ok(runtime)
        }
    }
}

pub fn init(app: &tauri::AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let data_directory = app.path().app_data_dir()?;
    let user_skills = data_directory.join("skills").join("user");
    let project_skills = data_directory.join("skills").join("project");
    std::fs::create_dir_all(&user_skills)?;
    std::fs::create_dir_all(&project_skills)?;

    let agent_did = AgentDid::try_from("did:web:local.soma".to_owned())?;
    let clock: Clock = Arc::new(|| Some(Utc::now()));
    let owner = UserId::from(Uuid::from_u128(1));
    let device_id = DeviceId::from(Uuid::from_u128(2));
    let settings = read_settings(&data_directory);
    let permission_mode = PermissionModeHandle::new(settings.effective_permission_mode());
    let default_workspace = app.path().home_dir()?.join("SomaWorkspace");
    let workspace_root = match settings.workspace_root.clone() {
        Some(path) if path.is_absolute() => {
            if path.is_dir() {
                path
            } else {
                eprintln!(
                    "Soma workspace_root is not an existing folder; using the default workspace."
                );
                default_workspace
            }
        }
        Some(_) => {
            eprintln!("Soma workspace_root must be an absolute path; using the default workspace.");
            default_workspace
        }
        None => default_workspace,
    };
    std::fs::create_dir_all(&workspace_root)?;
    let workspace_root = std::fs::canonicalize(&workspace_root).unwrap_or(workspace_root);
    let seed = DesktopSeed {
        app: app.clone(),
        agent_did: agent_did.clone(),
        owner,
        device_id,
        data_directory,
        user_skills,
        project_skills,
        clock,
        permission_mode,
    };
    let runtime = build_startup_runtime(&seed, &workspace_root)?;
    eprintln!("Soma workspace: {}", workspace_root.display());
    let provider = runtime.provider.clone();
    app.manage(AppState {
        seed,
        workspace_root: RwLock::new(workspace_root),
        runtime: RwLock::new(runtime),
        translator: Translator::default(),
        conversation: ConversationScope {
            agent_did,
            conversation_id: ConversationId::from(Uuid::from_u128(
                0x5f3a_0000_0000_0000_0000_0000_0000_0001,
            )),
        },
        active: Mutex::new(HashMap::new()),
    });
    eprintln!("Soma desktop is ready (provider mode: {}).", provider.mode);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_directory() -> PathBuf {
        let directory = std::env::temp_dir().join(format!("soma-provider-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn input(endpoint: &str, model: &str, key: &str) -> ProviderInput {
        ProviderInput {
            endpoint: endpoint.to_owned(),
            model_name: model.to_owned(),
            provider_id: None,
            api_key: key.to_owned(),
            context_window_tokens: None,
            max_output_tokens: None,
        }
    }

    #[test]
    fn validates_model_input_without_storing_the_key() {
        let (settings, key) = ProviderFile::validate(input(
            " https://api.deepseek.com/chat/completions ",
            " deepseek-chat ",
            " sk-example ",
        ))
        .unwrap();
        assert_eq!(settings.provider_id, "deepseek");
        assert_eq!(settings.model_name, "deepseek-chat");
        assert_eq!(
            settings.endpoint,
            "https://api.deepseek.com/chat/completions"
        );
        assert_eq!(key, "sk-example");
        assert!(ProviderFile::validate(input("http://insecure.example/chat", "m", "k")).is_err());
        assert!(ProviderFile::validate(input("https://api.example/chat", "", "k")).is_err());
        assert!(ProviderFile::validate(input("https://api.example/chat", "m", " ")).is_err());
        assert!(ProviderFile::validate(ProviderInput {
            endpoint: "https://api.example/chat".to_owned(),
            model_name: "m".to_owned(),
            provider_id: Some("provider/bad".to_owned()),
            api_key: "k".to_owned(),
            context_window_tokens: None,
            max_output_tokens: None,
        })
        .is_err());
    }

    #[test]
    fn provider_file_round_trips_and_omits_secrets() {
        let directory = temp_directory();
        let (settings, _) = ProviderFile::validate(input(
            "https://api.deepseek.com/chat/completions",
            "deepseek-chat",
            "sk-never-written",
        ))
        .unwrap();
        write_provider_file(&directory, &settings).unwrap();
        let raw = std::fs::read_to_string(directory.join(PROVIDER_FILE)).unwrap();
        assert!(!raw.contains("sk-never-written"));
        assert!(!raw.contains("api_key"));
        assert_eq!(read_provider_file(&directory), Some(settings));
        let leftovers: Vec<_> = std::fs::read_dir(&directory)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn damaged_provider_file_falls_back_to_setup() {
        let directory = temp_directory();
        std::fs::write(directory.join(PROVIDER_FILE), b"{not-json").unwrap();
        assert!(read_provider_file(&directory).is_none());
        std::fs::write(
            directory.join(PROVIDER_FILE),
            br#"{"provider_id":"deepseek","model_name":"m","endpoint":"http://insecure.example/chat"}"#,
        )
        .unwrap();
        assert!(read_provider_file(&directory).is_none());
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn provider_status_modes_are_explicit() {
        assert!(!ProviderStatus::unconfigured().is_ready());
        assert!(ProviderStatus::development().is_ready());
        let configured = ProviderStatus::configured(&ProviderFile {
            provider_id: "deepseek".to_owned(),
            model_name: "deepseek-chat".to_owned(),
            endpoint: "https://api.deepseek.com/chat/completions".to_owned(),
            context_window_tokens: None,
            max_output_tokens: None,
        });
        assert!(configured.is_ready());
        assert_eq!(configured.mode, "configured");
        assert!(!configured.endpoint.is_empty());
    }

    #[test]
    fn permission_mode_defaults_round_trips_and_migrates_legacy_trust() {
        let directory = temp_directory();
        assert_eq!(
            read_settings(&directory).effective_permission_mode(),
            PermissionMode::WorkspaceWrite
        );

        let workspace = directory.join("workspace");
        let mut settings = DesktopSettings {
            permission_mode: None,
            external_tools_trusted: None,
            workspace_root: Some(workspace.clone()),
        };
        settings.set_permission_mode(PermissionMode::ReadOnly);
        write_settings(&directory, &settings).unwrap();
        let saved = read_settings(&directory);
        assert_eq!(saved.effective_permission_mode(), PermissionMode::ReadOnly);
        assert_eq!(saved.workspace_root, Some(workspace));
        let raw = std::fs::read_to_string(settings_path(&directory)).unwrap();
        assert!(raw.contains("\"permission_mode\": \"read_only\""));
        assert!(!raw.contains("external_tools_trusted"));

        // 旧版 settings.json 的两态值按 DSH 预设迁移为三态。
        std::fs::write(
            settings_path(&directory),
            br#"{"external_tools_trusted":true}"#,
        )
        .unwrap();
        assert_eq!(
            read_settings(&directory).effective_permission_mode(),
            PermissionMode::FullAccess
        );
        std::fs::write(
            settings_path(&directory),
            br#"{"external_tools_trusted":false}"#,
        )
        .unwrap();
        assert_eq!(
            read_settings(&directory).effective_permission_mode(),
            PermissionMode::WorkspaceWrite
        );

        std::fs::write(settings_path(&directory), b"{not-json").unwrap();
        assert_eq!(
            read_settings(&directory).effective_permission_mode(),
            PermissionMode::WorkspaceWrite
        );
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn workspace_root_validation_requires_an_existing_absolute_folder() {
        let directory = temp_directory();
        let folder = directory.join("workspace");
        std::fs::create_dir_all(&folder).unwrap();
        let file = directory.join("not-a-folder.txt");
        std::fs::write(&file, b"x").unwrap();

        let resolved = normalize_workspace_root(&folder).unwrap();
        assert_eq!(resolved, std::fs::canonicalize(&folder).unwrap());
        assert!(normalize_workspace_root(Path::new("relative/folder")).is_err());
        assert!(normalize_workspace_root(Path::new("")).is_err());
        assert!(normalize_workspace_root(&directory.join("missing")).is_err());
        assert!(normalize_workspace_root(&file).is_err());
        let _ = std::fs::remove_dir_all(&directory);
    }
}
