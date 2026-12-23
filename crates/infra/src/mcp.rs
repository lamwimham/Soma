//! Configured MCP connections: explicit lifecycle, capability discovery and catalog state.
//!
//! The protocol client is transport-agnostic; HTTP and stdio adapters implement
//! `McpTransport`. Credentials are resolved by the manager from the platform secret store and
//! handed only to the transport factory, never to catalogs, states or errors.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::credentials::CredentialReference;
use agent_core::security::HttpsEndpoint;
use async_trait::async_trait;
use serde_json::{json, Value};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

pub use agent_core::mcp::{
    McpCapability, McpCapabilityKind, McpCatalogEvent, McpConnectionState, McpServerCatalog,
    McpServerId, McpServerIdError,
};

use crate::credentials::CredentialSecretStore;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum McpConfigError {
    #[error("mcp server already exists")]
    DuplicateServer,
    #[error("mcp credential does not match the server destination")]
    CredentialMismatch,
    #[error("mcp server timeout is invalid")]
    InvalidTimeout,
}

/// Selected transport for a configured server. Config is explicit and separate from plugin
/// manifests; credentials are referenced, never embedded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpTransportConfig {
    Http {
        endpoint: HttpsEndpoint,
    },
    Stdio {
        program: PathBuf,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    },
}

impl McpTransportConfig {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Http { .. } => "http",
            Self::Stdio { .. } => "stdio",
        }
    }
}

#[derive(Debug, Clone)]
pub struct McpServerConfig {
    pub id: McpServerId,
    pub enabled: bool,
    pub transport: McpTransportConfig,
    /// Optional credential reference; the secret is resolved by the connector at open time.
    pub credential: Option<CredentialReference>,
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
}

impl McpServerConfig {
    pub fn new(id: McpServerId, transport: McpTransportConfig) -> Self {
        Self {
            id,
            enabled: true,
            transport,
            credential: None,
            connect_timeout: Duration::from_secs(15),
            request_timeout: Duration::from_secs(30),
        }
    }

    fn validate(&self) -> Result<(), McpConfigError> {
        if self.connect_timeout.is_zero() || self.request_timeout.is_zero() {
            return Err(McpConfigError::InvalidTimeout);
        }
        if let (Some(reference), McpTransportConfig::Http { endpoint }) =
            (&self.credential, &self.transport)
        {
            if reference.scope().destination() != endpoint {
                return Err(McpConfigError::CredentialMismatch);
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum McpTransportError {
    #[error("mcp server requires authorization")]
    Unauthorized,
    #[error("mcp transport disconnected")]
    Disconnected,
    #[error("mcp request timed out")]
    Timeout,
    #[error("mcp protocol error")]
    Protocol,
    #[error("mcp transport unavailable")]
    Unavailable,
}

#[async_trait]
pub trait McpTransport: Send + Sync {
    /// Sends one JSON-RPC request and returns the result object.
    async fn request(&self, method: &str, params: Value) -> Result<Value, McpTransportError>;
    /// Sends one JSON-RPC notification (for example `notifications/initialized`).
    async fn notify(&self, method: &str, params: Value) -> Result<(), McpTransportError>;
    /// Closes the connection; later requests must fail.
    async fn close(&self);
}

/// Opens transports from server configuration. Credentials are passed only to this boundary.
#[async_trait]
pub trait McpTransportFactory: Send + Sync {
    async fn open(
        &self,
        config: &McpServerConfig,
        credential: Option<Zeroizing<Vec<u8>>>,
    ) -> Result<Arc<dyn McpTransport>, McpTransportError>;
}

#[derive(Debug, Error)]
pub enum McpError {
    #[error(transparent)]
    Config(#[from] McpConfigError),
    #[error("mcp server was not found")]
    NotFound,
    #[error("mcp server is disabled")]
    Disabled,
    #[error("mcp server needs authorization")]
    NeedsAuth,
    #[error(transparent)]
    Transport(#[from] McpTransportError),
    #[error("mcp server is unavailable")]
    Unavailable,
    #[error("mcp capability is not in the current catalog")]
    UnknownCapability,
    #[error("mcp arguments are invalid")]
    InvalidArguments,
    #[error("mcp skill file is not listed by the current manifest")]
    UnlistedSkillFile,
    #[error("mcp content digest does not match the current manifest")]
    DigestMismatch,
    #[error("mcp source version or digest changed")]
    SourceChanged,
}

/// 规范化后的 MCP 工具结果。只保留有界文本与二进制元数据，不透传原始二进制或诊断。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpToolContent {
    Text(String),
    ResourceText {
        uri: String,
        text: String,
    },
    Binary {
        kind: &'static str,
        mime_type: String,
        bytes: usize,
    },
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpToolOutput {
    pub content: Vec<McpToolContent>,
    pub is_error: bool,
    pub truncated: bool,
}

/// 读取出的 MCP 资源内容：只保留有界文本与二进制元数据，不作为可信指令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpResourceItem {
    Text {
        uri: String,
        mime_type: Option<String>,
        text: String,
    },
    Binary {
        uri: String,
        mime_type: Option<String>,
        bytes: usize,
    },
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpResourceContent {
    pub server_id: McpServerId,
    pub uri: String,
    pub items: Vec<McpResourceItem>,
    pub truncated: bool,
}

/// 取得并规范化的 MCP prompt 消息；文本同样被视为不可信模型输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpPromptMessage {
    pub role: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpPromptResult {
    pub server_id: McpServerId,
    pub name: String,
    pub messages: Vec<McpPromptMessage>,
    pub truncated: bool,
}

type CapabilityTarget = (Arc<dyn McpTransport>, Duration, Option<Zeroizing<Vec<u8>>>);

/// 远端 Skill 清单：只接受协议显式广告的版本、内容摘要与文件列表。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpRemoteSkillFile {
    pub path: String,
    pub digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpRemoteSkill {
    pub server_id: McpServerId,
    pub name: String,
    pub description: String,
    pub version: String,
    pub digest: String,
    pub files: Vec<McpRemoteSkillFile>,
}

/// 按需加载的远端 Skill 指令；内容为不可信模型输入，缓存随连接/版本失效。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpLoadedRemoteSkill {
    pub skill: McpRemoteSkill,
    pub instructions: String,
    pub truncated: bool,
}

/// 远端 Skill 文件内容；路径必须来自清单，摘要与清单不一致时失败关闭。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpRemoteSkillFileContent {
    pub server_id: McpServerId,
    pub skill: String,
    pub path: String,
    pub digest: Option<String>,
    pub text: String,
    pub truncated: bool,
}

struct ServerEntry {
    config: McpServerConfig,
    state: McpConnectionState,
    transport: Option<Arc<dyn McpTransport>>,
    catalog: Option<McpServerCatalog>,
    /// 连接期间保留凭据的 zeroizing 副本，仅用于清洗工具输出；断开/失败即清除。
    secret: Option<Zeroizing<Vec<u8>>>,
    remote_skills: BTreeMap<String, McpRemoteSkill>,
    loaded_skills: BTreeMap<String, McpLoadedRemoteSkill>,
}

#[derive(Default)]
struct Registry {
    servers: BTreeMap<McpServerId, ServerEntry>,
    events: Vec<McpCatalogEvent>,
}

pub struct McpManager {
    registry: Mutex<Registry>,
    factory: Arc<dyn McpTransportFactory>,
    secrets: Option<Arc<dyn CredentialSecretStore>>,
}

impl McpManager {
    pub fn new(
        factory: Arc<dyn McpTransportFactory>,
        secrets: Option<Arc<dyn CredentialSecretStore>>,
    ) -> Self {
        Self {
            registry: Mutex::new(Registry::default()),
            factory,
            secrets,
        }
    }

    fn lock_registry(&self) -> Result<std::sync::MutexGuard<'_, Registry>, McpError> {
        self.registry.lock().map_err(|_| McpError::Unavailable)
    }

    pub fn add_server(&self, config: McpServerConfig) -> Result<(), McpError> {
        config.validate()?;
        let mut registry = self.lock_registry()?;
        if registry.servers.contains_key(&config.id) {
            return Err(McpConfigError::DuplicateServer.into());
        }
        let state = if config.enabled {
            McpConnectionState::Configured
        } else {
            McpConnectionState::Disabled
        };
        let id = config.id.clone();
        registry.servers.insert(
            id.clone(),
            ServerEntry {
                config,
                state,
                transport: None,
                catalog: None,
                secret: None,
                remote_skills: BTreeMap::new(),
                loaded_skills: BTreeMap::new(),
            },
        );
        registry.events.push(McpCatalogEvent::StateChanged {
            server_id: id,
            state,
        });
        Ok(())
    }

    pub fn state(&self, id: &McpServerId) -> Option<McpConnectionState> {
        self.lock_registry()
            .ok()
            .and_then(|registry| registry.servers.get(id).map(|entry| entry.state))
    }

    pub fn catalog(&self) -> Vec<McpServerCatalog> {
        self.lock_registry()
            .map(|registry| {
                registry
                    .servers
                    .values()
                    .filter_map(|entry| entry.catalog.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn server_catalog(&self, id: &McpServerId) -> Option<McpServerCatalog> {
        self.lock_registry().ok().and_then(|registry| {
            registry
                .servers
                .get(id)
                .and_then(|entry| entry.catalog.clone())
        })
    }

    /// Current state and catalog of every configured server, in identity order.
    pub fn statuses(&self) -> Vec<(McpServerId, McpConnectionState, Option<McpServerCatalog>)> {
        self.lock_registry()
            .map(|registry| {
                registry
                    .servers
                    .iter()
                    .map(|(id, entry)| (id.clone(), entry.state, entry.catalog.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Drains lifecycle/catalog events for the host or UI.
    pub fn take_events(&self) -> Vec<McpCatalogEvent> {
        self.lock_registry()
            .map(|mut registry| std::mem::take(&mut registry.events))
            .unwrap_or_default()
    }

    pub async fn connect(&self, id: &McpServerId) -> Result<(), McpError> {
        let (config, transport) = {
            let mut registry = self.lock_registry()?;
            let entry = registry.servers.get_mut(id).ok_or(McpError::NotFound)?;
            if entry.state == McpConnectionState::Disabled {
                return Err(McpError::Disabled);
            }
            if entry.state == McpConnectionState::Ready && entry.transport.is_some() {
                return Ok(());
            }
            let config = entry.config.clone();
            let transport = entry.transport.take();
            entry.state = McpConnectionState::Connecting;
            entry.catalog = None;
            registry.events.push(McpCatalogEvent::StateChanged {
                server_id: id.clone(),
                state: McpConnectionState::Connecting,
            });
            (config, transport)
        };
        drop(transport);

        let credential = match &config.credential {
            Some(reference) => match &self.secrets {
                Some(store) => match store.resolve(reference.id()).await {
                    Ok(bytes) => Some(bytes),
                    Err(_) => {
                        self.fail_connect(id, McpConnectionState::NeedsAuth).await;
                        return Err(McpError::NeedsAuth);
                    }
                },
                None => {
                    self.fail_connect(id, McpConnectionState::NeedsAuth).await;
                    return Err(McpError::NeedsAuth);
                }
            },
            None => None,
        };

        let redaction_secret = credential.clone();
        let opened = tokio::time::timeout(
            config.connect_timeout,
            self.factory.open(&config, credential),
        )
        .await;
        let transport = match opened {
            Ok(Ok(transport)) => transport,
            Ok(Err(error)) => {
                let state = if error == McpTransportError::Unauthorized {
                    McpConnectionState::NeedsAuth
                } else {
                    McpConnectionState::Failed
                };
                self.fail_connect(id, state).await;
                return Err(McpError::Transport(error));
            }
            Err(_) => {
                self.fail_connect(id, McpConnectionState::Failed).await;
                return Err(McpError::Transport(McpTransportError::Timeout));
            }
        };

        let ready = self.handshake(&config, transport.as_ref()).await;
        let (name, version, capabilities, remote_skills) = match ready {
            Ok(ready) => ready,
            Err(error) => {
                transport.close().await;
                let state = if error == McpTransportError::Unauthorized {
                    McpConnectionState::NeedsAuth
                } else {
                    McpConnectionState::Failed
                };
                self.fail_connect(id, state).await;
                return Err(McpError::Transport(error));
            }
        };

        let catalog = McpServerCatalog {
            server_id: id.clone(),
            server_name: name,
            server_version: version,
            transport: config.transport.kind(),
            capabilities,
        };
        let installed = {
            let mut registry = self.lock_registry()?;
            match registry.servers.get_mut(id) {
                Some(entry) if entry.state == McpConnectionState::Connecting => {
                    entry.transport = Some(Arc::clone(&transport));
                    entry.secret = redaction_secret.clone();
                    entry.remote_skills = remote_skills
                        .into_iter()
                        .map(|skill| (skill.name.clone(), skill))
                        .collect();
                    entry.loaded_skills.clear();
                    entry.state = McpConnectionState::Ready;
                    entry.catalog = Some(catalog.clone());
                    registry.events.push(McpCatalogEvent::StateChanged {
                        server_id: id.clone(),
                        state: McpConnectionState::Ready,
                    });
                    registry
                        .events
                        .push(McpCatalogEvent::CatalogUpdated(catalog));
                    Some(true)
                }
                Some(_) => Some(false),
                None => None,
            }
        };
        match installed {
            Some(true) => Ok(()),
            Some(false) => {
                transport.close().await;
                Err(McpError::Unavailable)
            }
            None => {
                transport.close().await;
                Err(McpError::NotFound)
            }
        }
    }

    async fn fail_connect(&self, id: &McpServerId, state: McpConnectionState) {
        let Ok(mut registry) = self.lock_registry() else {
            return;
        };
        if let Some(entry) = registry.servers.get_mut(id) {
            if entry.state != McpConnectionState::Disabled {
                entry.state = state;
                entry.catalog = None;
                entry.transport = None;
                entry.secret = None;
                entry.remote_skills.clear();
                entry.loaded_skills.clear();
                entry.remote_skills.clear();
                entry.loaded_skills.clear();
                registry.events.push(McpCatalogEvent::StateChanged {
                    server_id: id.clone(),
                    state,
                });
                registry.events.push(McpCatalogEvent::CatalogCleared {
                    server_id: id.clone(),
                });
            }
        }
    }

    async fn handshake(
        &self,
        config: &McpServerConfig,
        transport: &dyn McpTransport,
    ) -> Result<(String, String, Vec<McpCapability>, Vec<McpRemoteSkill>), McpTransportError> {
        let initialized = Self::request_with_timeout(
            transport,
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "soma", "version": env!("CARGO_PKG_VERSION")}
            }),
            config.connect_timeout,
        )
        .await?;
        let server_info = initialized.get("serverInfo");
        let name = server_info
            .and_then(|info| info.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        let version = server_info
            .and_then(|info| info.get("version"))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        let capabilities = initialized
            .get("capabilities")
            .and_then(Value::as_object)
            .ok_or(McpTransportError::Protocol)?;
        transport
            .notify("notifications/initialized", json!({}))
            .await?;

        let mut discovered = Vec::new();
        let mut remote_skills = Vec::new();
        if capabilities.contains_key("tools") {
            discovered.extend(
                Self::discover_list(
                    transport,
                    config,
                    McpCapabilityKind::Tool,
                    "tools/list",
                    "tools",
                    true,
                )
                .await?,
            );
        }
        if capabilities.contains_key("resources") {
            discovered.extend(
                Self::discover_list(
                    transport,
                    config,
                    McpCapabilityKind::Resource,
                    "resources/list",
                    "resources",
                    false,
                )
                .await?,
            );
        }
        if capabilities.contains_key("prompts") {
            discovered.extend(
                Self::discover_list(
                    transport,
                    config,
                    McpCapabilityKind::Prompt,
                    "prompts/list",
                    "prompts",
                    false,
                )
                .await?,
            );
        }
        if capabilities.contains_key("skills") {
            remote_skills = Self::discover_skills(transport, config).await?;
            for skill in &remote_skills {
                discovered.push(McpCapability {
                    server_id: config.id.clone(),
                    kind: McpCapabilityKind::Skill,
                    name: skill.name.clone(),
                    description: skill.description.clone(),
                    input_schema: None,
                });
            }
        }
        Ok((name, version, discovered, remote_skills))
    }

    async fn discover_skills(
        transport: &dyn McpTransport,
        config: &McpServerConfig,
    ) -> Result<Vec<McpRemoteSkill>, McpTransportError> {
        const MAX_PAGES: usize = 10;
        let mut skills: Vec<McpRemoteSkill> = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let result = Self::request_with_timeout(
                transport,
                "skills/list",
                params,
                config.request_timeout,
            )
            .await?;
            let items = result
                .get("skills")
                .and_then(Value::as_array)
                .ok_or(McpTransportError::Protocol)?;
            for item in items {
                let name = required_skill_string(item, "name", 256)?;
                let version = required_skill_string(item, "version", 128)?;
                let digest = required_skill_string(item, "digest", 128)?;
                if !valid_skill_digest(&digest) {
                    return Err(McpTransportError::Protocol);
                }
                let description = item
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let files = match item.get("files") {
                    Some(value) => parse_skill_files(value)?,
                    None => Vec::new(),
                };
                if skills.iter().any(|skill| skill.name == name) {
                    return Err(McpTransportError::Protocol);
                }
                skills.push(McpRemoteSkill {
                    server_id: config.id.clone(),
                    name,
                    description,
                    version,
                    digest,
                    files,
                });
            }
            match result.get("nextCursor").and_then(Value::as_str) {
                Some(next) if !next.is_empty() => cursor = Some(next.to_owned()),
                _ => return Ok(skills),
            }
        }
        Err(McpTransportError::Protocol)
    }

    async fn request_with_timeout(
        transport: &dyn McpTransport,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, McpTransportError> {
        tokio::time::timeout(timeout, transport.request(method, params))
            .await
            .map_err(|_| McpTransportError::Timeout)?
    }

    async fn discover_list(
        transport: &dyn McpTransport,
        config: &McpServerConfig,
        kind: McpCapabilityKind,
        method: &str,
        field: &str,
        requires_schema: bool,
    ) -> Result<Vec<McpCapability>, McpTransportError> {
        const MAX_PAGES: usize = 10;
        let mut capabilities = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let result =
                Self::request_with_timeout(transport, method, params, config.request_timeout)
                    .await?;
            let items = result
                .get(field)
                .and_then(Value::as_array)
                .ok_or(McpTransportError::Protocol)?;
            for item in items {
                let name = match kind {
                    McpCapabilityKind::Resource => item
                        .get("uri")
                        .and_then(Value::as_str)
                        .or_else(|| item.get("name").and_then(Value::as_str)),
                    _ => item.get("name").and_then(Value::as_str),
                }
                .ok_or(McpTransportError::Protocol)?;
                if name.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
                    return Err(McpTransportError::Protocol);
                }
                let description = item
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let input_schema = if requires_schema {
                    let schema = item
                        .get("inputSchema")
                        .filter(|schema| schema.is_object())
                        .cloned()
                        .ok_or(McpTransportError::Protocol)?;
                    Some(schema)
                } else {
                    None
                };
                if capabilities.iter().any(|capability: &McpCapability| {
                    capability.kind == kind && capability.name == name
                }) {
                    return Err(McpTransportError::Protocol);
                }
                capabilities.push(McpCapability {
                    server_id: config.id.clone(),
                    kind,
                    name: name.to_owned(),
                    description,
                    input_schema,
                });
            }
            match result.get("nextCursor").and_then(Value::as_str) {
                Some(next) if !next.is_empty() => cursor = Some(next.to_owned()),
                _ => return Ok(capabilities),
            }
        }
        Err(McpTransportError::Protocol)
    }

    /// 调用当前目录中的 MCP 工具：先校验能力与参数（不触碰传输），再限时调用并规范化结果。
    pub async fn call_tool(
        &self,
        server_id: &McpServerId,
        tool: &str,
        arguments: Value,
    ) -> Result<McpToolOutput, McpError> {
        let (transport, schema, timeout, secret) = {
            let registry = self.lock_registry()?;
            let entry = registry.servers.get(server_id).ok_or(McpError::NotFound)?;
            if entry.state != McpConnectionState::Ready {
                return Err(McpError::Unavailable);
            }
            let catalog = entry.catalog.as_ref().ok_or(McpError::Unavailable)?;
            let capability = catalog
                .capabilities
                .iter()
                .find(|capability| {
                    capability.kind == McpCapabilityKind::Tool && capability.name == tool
                })
                .ok_or(McpError::UnknownCapability)?;
            let transport = entry.transport.clone().ok_or(McpError::Unavailable)?;
            (
                transport,
                capability.input_schema.clone(),
                entry.config.request_timeout,
                entry.secret.clone(),
            )
        };
        validate_arguments(&arguments, schema.as_ref())?;
        let result = tokio::time::timeout(
            timeout,
            transport.request("tools/call", json!({"name": tool, "arguments": arguments})),
        )
        .await;
        match result {
            Ok(Ok(value)) => {
                match normalize_tool_result(value, secret.as_ref().map(|s| s.as_slice())) {
                    Ok(output) => Ok(output),
                    Err(error) => {
                        self.fail_call(server_id, McpTransportError::Protocol).await;
                        Err(error)
                    }
                }
            }
            Ok(Err(error)) => {
                self.fail_call(server_id, error).await;
                Err(McpError::Transport(error))
            }
            Err(_) => {
                self.fail_call(server_id, McpTransportError::Timeout).await;
                Err(McpError::Transport(McpTransportError::Timeout))
            }
        }
    }

    fn capability_target(
        &self,
        server_id: &McpServerId,
        kind: McpCapabilityKind,
        name: &str,
    ) -> Result<CapabilityTarget, McpError> {
        let registry = self.lock_registry()?;
        let entry = registry.servers.get(server_id).ok_or(McpError::NotFound)?;
        if entry.state != McpConnectionState::Ready {
            return Err(McpError::Unavailable);
        }
        let catalog = entry.catalog.as_ref().ok_or(McpError::Unavailable)?;
        if !catalog
            .capabilities
            .iter()
            .any(|capability| capability.kind == kind && capability.name == name)
        {
            return Err(McpError::UnknownCapability);
        }
        let transport = entry.transport.clone().ok_or(McpError::Unavailable)?;
        Ok((
            transport,
            entry.config.request_timeout,
            entry.secret.clone(),
        ))
    }

    /// 读取目录中声明的 MCP 资源；仅允许目录中存在的 URI，内容有界并按凭据脱敏。
    pub async fn read_resource(
        &self,
        server_id: &McpServerId,
        uri: &str,
    ) -> Result<McpResourceContent, McpError> {
        let (transport, timeout, secret) =
            self.capability_target(server_id, McpCapabilityKind::Resource, uri)?;
        let result = tokio::time::timeout(
            timeout,
            transport.request("resources/read", json!({ "uri": uri })),
        )
        .await;
        match result {
            Ok(Ok(value)) => match normalize_resource(
                server_id,
                uri,
                value,
                secret.as_ref().map(|s| s.as_slice()),
            ) {
                Ok(content) => Ok(content),
                Err(error) => {
                    self.fail_call(server_id, McpTransportError::Protocol).await;
                    Err(error)
                }
            },
            Ok(Err(error)) => {
                self.fail_call(server_id, error).await;
                Err(McpError::Transport(error))
            }
            Err(_) => {
                self.fail_call(server_id, McpTransportError::Timeout).await;
                Err(McpError::Transport(McpTransportError::Timeout))
            }
        }
    }

    /// 取得目录中声明的 MCP prompt；参数必须为对象，返回文本消息视为不可信模型输入。
    pub async fn get_prompt(
        &self,
        server_id: &McpServerId,
        name: &str,
        arguments: Value,
    ) -> Result<McpPromptResult, McpError> {
        if !arguments.is_object() {
            return Err(McpError::InvalidArguments);
        }
        let (transport, timeout, secret) =
            self.capability_target(server_id, McpCapabilityKind::Prompt, name)?;
        let result = tokio::time::timeout(
            timeout,
            transport.request(
                "prompts/get",
                json!({ "name": name, "arguments": arguments }),
            ),
        )
        .await;
        let value = match result {
            Ok(Ok(value)) => value,
            Ok(Err(error)) => {
                self.fail_call(server_id, error).await;
                return Err(McpError::Transport(error));
            }
            Err(_) => {
                self.fail_call(server_id, McpTransportError::Timeout).await;
                return Err(McpError::Transport(McpTransportError::Timeout));
            }
        };
        match normalize_prompt(
            server_id,
            name,
            value,
            secret.as_ref().map(|s| s.as_slice()),
        ) {
            Ok(prompt) => Ok(prompt),
            Err(error) => {
                self.fail_call(server_id, McpTransportError::Protocol).await;
                Err(error)
            }
        }
    }

    /// 当前清单列出的远端 Skill 文件（只读目录信息，不触发传输）。
    pub fn remote_skill_files(
        &self,
        server_id: &McpServerId,
        name: &str,
    ) -> Option<Vec<McpRemoteSkillFile>> {
        let registry = self.lock_registry().ok()?;
        let entry = registry.servers.get(server_id)?;
        if entry.state != McpConnectionState::Ready {
            return None;
        }
        entry
            .remote_skills
            .get(name)
            .map(|skill| skill.files.clone())
    }

    /// 按需加载远端 Skill 指令：清单必须来自当前目录，版本/摘要/文件不一致即失败关闭。
    pub async fn load_remote_skill(
        &self,
        server_id: &McpServerId,
        name: &str,
    ) -> Result<McpLoadedRemoteSkill, McpError> {
        let (transport, timeout, secret, manifest, cached) = {
            let registry = self.lock_registry()?;
            let entry = registry.servers.get(server_id).ok_or(McpError::NotFound)?;
            if entry.state != McpConnectionState::Ready {
                return Err(McpError::Unavailable);
            }
            let catalog = entry.catalog.as_ref().ok_or(McpError::Unavailable)?;
            if !catalog.capabilities.iter().any(|capability| {
                capability.kind == McpCapabilityKind::Skill && capability.name == name
            }) {
                return Err(McpError::UnknownCapability);
            }
            let manifest = entry
                .remote_skills
                .get(name)
                .cloned()
                .ok_or(McpError::UnknownCapability)?;
            let cached = entry.loaded_skills.get(name).cloned();
            let transport = entry.transport.clone().ok_or(McpError::Unavailable)?;
            (
                transport,
                entry.config.request_timeout,
                entry.secret.clone(),
                manifest,
                cached,
            )
        };
        if let Some(cached) = cached {
            return Ok(cached);
        }
        let result = tokio::time::timeout(
            timeout,
            transport.request("skills/get", json!({ "name": name })),
        )
        .await;
        let value = match result {
            Ok(Ok(value)) => value,
            Ok(Err(error)) => {
                self.fail_call(server_id, error).await;
                return Err(McpError::Transport(error));
            }
            Err(_) => {
                self.fail_call(server_id, McpTransportError::Timeout).await;
                return Err(McpError::Transport(McpTransportError::Timeout));
            }
        };
        let loaded =
            match normalize_loaded_skill(&manifest, value, secret.as_ref().map(|s| s.as_slice())) {
                Ok(loaded) => loaded,
                Err(error) => {
                    self.fail_call(server_id, McpTransportError::Protocol).await;
                    return Err(error);
                }
            };
        if let Ok(mut registry) = self.lock_registry() {
            if let Some(entry) = registry.servers.get_mut(server_id) {
                if entry.state == McpConnectionState::Ready
                    && entry.remote_skills.contains_key(name)
                {
                    entry.loaded_skills.insert(name.to_owned(), loaded.clone());
                }
            }
        }
        Ok(loaded)
    }

    /// 读取远端 Skill 文件：路径必须出现在当前清单中；摘要一致才返回有界、脱敏文本。
    pub async fn read_remote_skill_file(
        &self,
        server_id: &McpServerId,
        name: &str,
        path: &str,
    ) -> Result<McpRemoteSkillFileContent, McpError> {
        // 先按当前清单校验路径，未列路径不得触发任何传输调用。
        {
            let registry = self.lock_registry()?;
            let entry = registry.servers.get(server_id).ok_or(McpError::NotFound)?;
            if entry.state != McpConnectionState::Ready {
                return Err(McpError::Unavailable);
            }
            let manifest = entry
                .remote_skills
                .get(name)
                .ok_or(McpError::UnknownCapability)?;
            if !manifest.files.iter().any(|file| file.path == path) {
                return Err(McpError::UnlistedSkillFile);
            }
        }
        let loaded = self.load_remote_skill(server_id, name).await?;
        let manifest_file = loaded
            .skill
            .files
            .iter()
            .find(|file| file.path == path)
            .cloned()
            .ok_or(McpError::UnlistedSkillFile)?;
        let (transport, timeout, secret) = {
            let registry = self.lock_registry()?;
            let entry = registry.servers.get(server_id).ok_or(McpError::NotFound)?;
            if entry.state != McpConnectionState::Ready {
                return Err(McpError::Unavailable);
            }
            let transport = entry.transport.clone().ok_or(McpError::Unavailable)?;
            (
                transport,
                entry.config.request_timeout,
                entry.secret.clone(),
            )
        };
        let result = tokio::time::timeout(
            timeout,
            transport.request("skills/read", json!({ "name": name, "path": path })),
        )
        .await;
        let value = match result {
            Ok(Ok(value)) => value,
            Ok(Err(error)) => {
                self.fail_call(server_id, error).await;
                return Err(McpError::Transport(error));
            }
            Err(_) => {
                self.fail_call(server_id, McpTransportError::Timeout).await;
                return Err(McpError::Transport(McpTransportError::Timeout));
            }
        };
        match normalize_skill_file(
            server_id,
            name,
            path,
            manifest_file.digest.as_deref(),
            value,
            secret.as_ref().map(|s| s.as_slice()),
        ) {
            Ok(file) => Ok(file),
            Err(error) => {
                self.fail_call(server_id, McpTransportError::Protocol).await;
                Err(error)
            }
        }
    }

    async fn fail_call(&self, id: &McpServerId, error: McpTransportError) {
        let transport = {
            let Ok(mut registry) = self.lock_registry() else {
                return;
            };
            registry
                .servers
                .get_mut(id)
                .and_then(|entry| entry.transport.take())
        };
        if let Some(transport) = transport {
            transport.close().await;
        }
        let state = if error == McpTransportError::Unauthorized {
            McpConnectionState::NeedsAuth
        } else {
            McpConnectionState::Failed
        };
        self.fail_connect(id, state).await;
    }

    pub async fn disconnect(&self, id: &McpServerId) -> Result<(), McpError> {
        let transport = {
            let mut registry = self.lock_registry()?;
            let entry = registry.servers.get_mut(id).ok_or(McpError::NotFound)?;
            if entry.state == McpConnectionState::Disabled {
                return Err(McpError::Disabled);
            }
            entry.state = McpConnectionState::Configured;
            entry.catalog = None;
            entry.secret = None;
            entry.remote_skills.clear();
            entry.loaded_skills.clear();
            let transport = entry.transport.take();
            registry.events.push(McpCatalogEvent::StateChanged {
                server_id: id.clone(),
                state: McpConnectionState::Configured,
            });
            registry.events.push(McpCatalogEvent::CatalogCleared {
                server_id: id.clone(),
            });
            transport
        };
        if let Some(transport) = transport {
            transport.close().await;
        }
        Ok(())
    }

    /// Re-resolves the credential and rediscovers capabilities, dropping stale entries.
    pub async fn reconnect(&self, id: &McpServerId) -> Result<(), McpError> {
        if self.state(id) == Some(McpConnectionState::Ready) {
            self.disconnect(id).await?;
        }
        self.connect(id).await
    }

    /// Reacts to a credential change: closes affected connections and clears their catalogs.
    pub async fn credential_changed(&self, credential_id: Uuid) -> Vec<McpServerId> {
        let mut affected = Vec::new();
        let mut transports = Vec::new();
        {
            let Ok(mut registry) = self.lock_registry() else {
                return affected;
            };
            let mut events = Vec::new();
            for (id, entry) in registry.servers.iter_mut() {
                let uses_credential = entry
                    .config
                    .credential
                    .as_ref()
                    .is_some_and(|reference| reference.id() == credential_id);
                if !uses_credential {
                    continue;
                }
                affected.push(id.clone());
                if entry.state != McpConnectionState::Disabled
                    && entry.state != McpConnectionState::Configured
                {
                    entry.state = McpConnectionState::Configured;
                    events.push(McpCatalogEvent::StateChanged {
                        server_id: id.clone(),
                        state: McpConnectionState::Configured,
                    });
                }
                if entry.catalog.take().is_some() {
                    events.push(McpCatalogEvent::CatalogCleared {
                        server_id: id.clone(),
                    });
                }
                if let Some(transport) = entry.transport.take() {
                    transports.push(transport);
                }
            }
            registry.events.extend(events);
        }
        for transport in transports {
            transport.close().await;
        }
        affected
    }

    pub async fn disable(&self, id: &McpServerId) -> Result<(), McpError> {
        let transport = {
            let mut registry = self.lock_registry()?;
            let entry = registry.servers.get_mut(id).ok_or(McpError::NotFound)?;
            entry.state = McpConnectionState::Disabled;
            entry.secret = None;
            entry.remote_skills.clear();
            entry.loaded_skills.clear();
            let transport = entry.transport.take();
            if entry.catalog.take().is_some() {
                registry.events.push(McpCatalogEvent::CatalogCleared {
                    server_id: id.clone(),
                });
            }
            registry.events.push(McpCatalogEvent::StateChanged {
                server_id: id.clone(),
                state: McpConnectionState::Disabled,
            });
            transport
        };
        if let Some(transport) = transport {
            transport.close().await;
        }
        Ok(())
    }

    pub async fn enable(&self, id: &McpServerId) -> Result<(), McpError> {
        let mut registry = self.lock_registry()?;
        let entry = registry.servers.get_mut(id).ok_or(McpError::NotFound)?;
        if entry.state == McpConnectionState::Disabled {
            entry.state = McpConnectionState::Configured;
            registry.events.push(McpCatalogEvent::StateChanged {
                server_id: id.clone(),
                state: McpConnectionState::Configured,
            });
        }
        Ok(())
    }

    /// Removes a server, closes its transport and clears its catalog.
    pub async fn remove_server(&self, id: &McpServerId) -> Result<(), McpError> {
        let transport = {
            let mut registry = self.lock_registry()?;
            let entry = registry.servers.remove(id).ok_or(McpError::NotFound)?;
            registry.events.push(McpCatalogEvent::ServerRemoved {
                server_id: id.clone(),
            });
            entry.transport
        };
        if let Some(transport) = transport {
            transport.close().await;
        }
        Ok(())
    }

    /// Closes every connection and clears catalogs (application shutdown).
    pub async fn shutdown(&self) {
        let mut transports = Vec::new();
        {
            let Ok(mut registry) = self.lock_registry() else {
                return;
            };
            let mut events = Vec::new();
            for (id, entry) in registry.servers.iter_mut() {
                entry.secret = None;
                entry.remote_skills.clear();
                entry.loaded_skills.clear();
                entry.remote_skills.clear();
                entry.loaded_skills.clear();
                if let Some(transport) = entry.transport.take() {
                    transports.push(transport);
                }
                if entry.catalog.take().is_some() {
                    events.push(McpCatalogEvent::CatalogCleared {
                        server_id: id.clone(),
                    });
                }
                if entry.state != McpConnectionState::Disabled
                    && entry.state != McpConnectionState::Configured
                {
                    entry.state = McpConnectionState::Configured;
                    events.push(McpCatalogEvent::StateChanged {
                        server_id: id.clone(),
                        state: McpConnectionState::Configured,
                    });
                }
            }
            registry.events.extend(events);
        }
        for transport in transports {
            transport.close().await;
        }
    }
}

const MAX_TOOL_CONTENT_BYTES: usize = 32 * 1024;

fn validate_arguments(arguments: &Value, schema: Option<&Value>) -> Result<(), McpError> {
    let Some(object) = arguments.as_object() else {
        return Err(McpError::InvalidArguments);
    };
    let Some(schema) = schema else {
        return Ok(());
    };
    let Some(schema) = schema.as_object() else {
        return Err(McpError::Transport(McpTransportError::Protocol));
    };
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for key in required {
            let Some(key) = key.as_str() else {
                return Err(McpError::Transport(McpTransportError::Protocol));
            };
            if !object.contains_key(key) {
                return Err(McpError::InvalidArguments);
            }
        }
    }
    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
        for (key, value) in object {
            let Some(property_schema) = properties.get(key) else {
                if schema.get("additionalProperties") == Some(&Value::Bool(false)) {
                    return Err(McpError::InvalidArguments);
                }
                continue;
            };
            if !matches_json_type(value, property_schema) {
                return Err(McpError::InvalidArguments);
            }
        }
    }
    Ok(())
}

fn matches_json_type(value: &Value, schema: &Value) -> bool {
    match schema.get("type").and_then(Value::as_str) {
        None => true,
        Some("object") => value.is_object(),
        Some("array") => value.is_array(),
        Some("string") => value.is_string(),
        Some("boolean") => value.is_boolean(),
        Some("number") => value.is_number(),
        Some("integer") => value.as_i64().is_some() || value.as_u64().is_some(),
        Some("null") => value.is_null(),
        Some(_) => false,
    }
}

fn redact_secret(text: &str, secret: Option<&[u8]>) -> String {
    let Some(secret) = secret else {
        return text.to_owned();
    };
    let Ok(secret) = std::str::from_utf8(secret) else {
        return text.to_owned();
    };
    if secret.is_empty() {
        return text.to_owned();
    }
    text.replace(secret, "[redacted]")
}

fn bound_text(text: String, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text, false);
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), true)
}

fn normalize_tool_result(value: Value, secret: Option<&[u8]>) -> Result<McpToolOutput, McpError> {
    let object = value
        .as_object()
        .ok_or(McpError::Transport(McpTransportError::Protocol))?;
    let is_error = object
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let items = object
        .get("content")
        .and_then(Value::as_array)
        .ok_or(McpError::Transport(McpTransportError::Protocol))?;
    let mut remaining = MAX_TOOL_CONTENT_BYTES;
    let mut truncated = false;
    let mut content = Vec::new();
    for item in items {
        let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "text" => {
                let raw = item.get("text").and_then(Value::as_str).unwrap_or_default();
                let (bounded, cut) = bound_text(redact_secret(raw, secret), remaining);
                remaining = remaining.saturating_sub(bounded.len());
                truncated |= cut;
                content.push(McpToolContent::Text(bounded));
            }
            "resource" => {
                let resource = item.get("resource").and_then(Value::as_object);
                let uri = resource
                    .and_then(|value| value.get("uri"))
                    .and_then(Value::as_str);
                let text = resource
                    .and_then(|value| value.get("text"))
                    .and_then(Value::as_str);
                match (uri, text) {
                    (Some(uri), Some(text)) => {
                        let (bounded, cut) = bound_text(redact_secret(text, secret), remaining);
                        remaining = remaining.saturating_sub(bounded.len());
                        truncated |= cut;
                        content.push(McpToolContent::ResourceText {
                            uri: uri.to_owned(),
                            text: bounded,
                        });
                    }
                    _ => content.push(McpToolContent::Unsupported),
                }
            }
            "image" | "audio" => {
                let bytes = item
                    .get("data")
                    .and_then(Value::as_str)
                    .map(str::len)
                    .unwrap_or(0);
                let mime_type = item
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .unwrap_or("application/octet-stream")
                    .to_owned();
                content.push(McpToolContent::Binary {
                    kind: if kind == "image" { "image" } else { "audio" },
                    mime_type,
                    bytes,
                });
            }
            _ => content.push(McpToolContent::Unsupported),
        }
        if remaining == 0 {
            truncated = true;
            break;
        }
    }
    Ok(McpToolOutput {
        content,
        is_error,
        truncated,
    })
}

fn opt_string(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn normalize_resource(
    server_id: &McpServerId,
    requested_uri: &str,
    value: Value,
    secret: Option<&[u8]>,
) -> Result<McpResourceContent, McpError> {
    let items = value
        .get("contents")
        .and_then(Value::as_array)
        .ok_or(McpError::Transport(McpTransportError::Protocol))?;
    let mut remaining = MAX_TOOL_CONTENT_BYTES;
    let mut truncated = false;
    let mut out = Vec::new();
    for item in items {
        let uri = item
            .get("uri")
            .and_then(Value::as_str)
            .unwrap_or(requested_uri);
        let mime_type = opt_string(item, "mimeType");
        if let Some(raw) = item.get("text").and_then(Value::as_str) {
            let (bounded, cut) = bound_text(redact_secret(raw, secret), remaining);
            remaining = remaining.saturating_sub(bounded.len());
            truncated |= cut;
            out.push(McpResourceItem::Text {
                uri: uri.to_owned(),
                mime_type,
                text: bounded,
            });
        } else if let Some(blob) = item.get("blob").and_then(Value::as_str) {
            out.push(McpResourceItem::Binary {
                uri: uri.to_owned(),
                mime_type,
                bytes: blob.len(),
            });
        } else {
            out.push(McpResourceItem::Unsupported);
        }
        if remaining == 0 {
            truncated = true;
            break;
        }
    }
    Ok(McpResourceContent {
        server_id: server_id.clone(),
        uri: requested_uri.to_owned(),
        items: out,
        truncated,
    })
}

fn normalize_prompt(
    server_id: &McpServerId,
    name: &str,
    value: Value,
    secret: Option<&[u8]>,
) -> Result<McpPromptResult, McpError> {
    let messages = value
        .get("messages")
        .and_then(Value::as_array)
        .ok_or(McpError::Transport(McpTransportError::Protocol))?;
    let mut remaining = MAX_TOOL_CONTENT_BYTES;
    let mut truncated = false;
    let mut out = Vec::new();
    for message in messages {
        let role = message
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user")
            .to_owned();
        let content = message.get("content").cloned().unwrap_or(Value::Null);
        let raw = match content {
            Value::Array(items) => items
                .iter()
                .filter_map(|item| item.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n"),
            Value::Object(object) => object
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("[unsupported content]")
                .to_owned(),
            _ => "[unsupported content]".to_owned(),
        };
        let (bounded, cut) = bound_text(redact_secret(&raw, secret), remaining);
        remaining = remaining.saturating_sub(bounded.len());
        truncated |= cut;
        out.push(McpPromptMessage {
            role,
            text: bounded,
        });
        if remaining == 0 {
            truncated = true;
            break;
        }
    }
    Ok(McpPromptResult {
        server_id: server_id.clone(),
        name: name.to_owned(),
        messages: out,
        truncated,
    })
}

fn required_skill_string(item: &Value, key: &str, max: usize) -> Result<String, McpTransportError> {
    let value = item
        .get(key)
        .and_then(Value::as_str)
        .ok_or(McpTransportError::Protocol)?;
    if value.is_empty() || value.len() > max || value.chars().any(char::is_control) {
        return Err(McpTransportError::Protocol);
    }
    Ok(value.to_owned())
}

fn valid_skill_digest(digest: &str) -> bool {
    !digest.is_empty() && digest.len() <= 128 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn valid_skill_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 256
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | ".."))
}

fn parse_skill_files(value: &Value) -> Result<Vec<McpRemoteSkillFile>, McpTransportError> {
    let items = value.as_array().ok_or(McpTransportError::Protocol)?;
    let mut files: Vec<McpRemoteSkillFile> = Vec::new();
    for item in items {
        let path = required_skill_string(item, "path", 256)?;
        if !valid_skill_path(&path) {
            return Err(McpTransportError::Protocol);
        }
        let digest = match item.get("digest") {
            Some(digest) => {
                let digest = digest.as_str().ok_or(McpTransportError::Protocol)?;
                if !valid_skill_digest(digest) {
                    return Err(McpTransportError::Protocol);
                }
                Some(digest.to_owned())
            }
            None => None,
        };
        if files.iter().any(|file| file.path == path) {
            return Err(McpTransportError::Protocol);
        }
        files.push(McpRemoteSkillFile { path, digest });
    }
    Ok(files)
}

fn normalize_loaded_skill(
    manifest: &McpRemoteSkill,
    value: Value,
    secret: Option<&[u8]>,
) -> Result<McpLoadedRemoteSkill, McpError> {
    let object = value
        .as_object()
        .ok_or(McpError::Transport(McpTransportError::Protocol))?;
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .ok_or(McpError::Transport(McpTransportError::Protocol))?;
    let version = object
        .get("version")
        .and_then(Value::as_str)
        .ok_or(McpError::Transport(McpTransportError::Protocol))?;
    let digest = object
        .get("digest")
        .and_then(Value::as_str)
        .ok_or(McpError::Transport(McpTransportError::Protocol))?;
    if name != manifest.name || version != manifest.version || digest != manifest.digest {
        return Err(McpError::SourceChanged);
    }
    let instructions = object
        .get("instructions")
        .and_then(Value::as_str)
        .ok_or(McpError::Transport(McpTransportError::Protocol))?;
    let files = match object.get("files") {
        Some(files) => parse_skill_files(files).map_err(McpError::Transport)?,
        None => Vec::new(),
    };
    if files.len() != manifest.files.len() {
        return Err(McpError::SourceChanged);
    }
    for file in &files {
        let listed = manifest
            .files
            .iter()
            .find(|listed| listed.path == file.path)
            .ok_or(McpError::SourceChanged)?;
        if let Some(expected) = &listed.digest {
            if file.digest.as_deref() != Some(expected.as_str()) {
                return Err(McpError::DigestMismatch);
            }
        }
    }
    let (bounded, truncated) =
        bound_text(redact_secret(instructions, secret), MAX_TOOL_CONTENT_BYTES);
    Ok(McpLoadedRemoteSkill {
        skill: manifest.clone(),
        instructions: bounded,
        truncated,
    })
}

fn normalize_skill_file(
    server_id: &McpServerId,
    skill: &str,
    requested_path: &str,
    expected_digest: Option<&str>,
    value: Value,
    secret: Option<&[u8]>,
) -> Result<McpRemoteSkillFileContent, McpError> {
    let object = value
        .as_object()
        .ok_or(McpError::Transport(McpTransportError::Protocol))?;
    let path = object
        .get("path")
        .and_then(Value::as_str)
        .ok_or(McpError::Transport(McpTransportError::Protocol))?;
    if path != requested_path {
        return Err(McpError::SourceChanged);
    }
    let digest = match object.get("digest") {
        Some(digest) => {
            let digest = digest
                .as_str()
                .ok_or(McpError::Transport(McpTransportError::Protocol))?;
            if !valid_skill_digest(digest) {
                return Err(McpError::Transport(McpTransportError::Protocol));
            }
            Some(digest.to_owned())
        }
        None => None,
    };
    if let Some(expected) = expected_digest {
        if digest.as_deref() != Some(expected) {
            return Err(McpError::DigestMismatch);
        }
    }
    let text = object
        .get("text")
        .and_then(Value::as_str)
        .ok_or(McpError::Transport(McpTransportError::Protocol))?;
    let (bounded, truncated) = bound_text(redact_secret(text, secret), MAX_TOOL_CONTENT_BYTES);
    Ok(McpRemoteSkillFileContent {
        server_id: server_id.clone(),
        skill: skill.to_owned(),
        path: requested_path.to_owned(),
        digest,
        text: bounded,
        truncated,
    })
}
