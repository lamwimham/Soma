//! Configured MCP connections: explicit lifecycle, capability discovery and catalog state.
//!
//! The protocol client is transport-agnostic; HTTP and stdio adapters implement
//! `McpTransport`. Credentials are resolved by the manager from the platform secret store and
//! handed only to the transport factory, never to catalogs, states or errors.

use std::collections::BTreeMap;
use std::fmt;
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

use crate::credentials::CredentialSecretStore;

/// Stable MCP server identity. Used as the catalog namespace and never derived from a tool name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct McpServerId(String);

impl McpServerId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for McpServerId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum McpConfigError {
    #[error("mcp server id is invalid")]
    InvalidServerId,
    #[error("mcp server already exists")]
    DuplicateServer,
    #[error("mcp credential does not match the server destination")]
    CredentialMismatch,
    #[error("mcp server timeout is invalid")]
    InvalidTimeout,
}

impl TryFrom<&str> for McpServerId {
    type Error = McpConfigError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        let valid = !value.is_empty()
            && value.len() <= 48
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
            && value != "."
            && value != "..";
        if valid {
            Ok(Self(value.to_owned()))
        } else {
            Err(McpConfigError::InvalidServerId)
        }
    }
}

impl TryFrom<String> for McpServerId {
    type Error = McpConfigError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::try_from(value.as_str())
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpConnectionState {
    Configured,
    Connecting,
    Ready,
    NeedsAuth,
    Failed,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum McpCapabilityKind {
    Tool,
    Resource,
    Prompt,
    Skill,
}

impl McpCapabilityKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Tool => "tool",
            Self::Resource => "resource",
            Self::Prompt => "prompt",
            Self::Skill => "skill",
        }
    }
}

/// One discovered capability, attributed to its server. Resources use their URI as name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpCapability {
    pub server_id: McpServerId,
    pub kind: McpCapabilityKind,
    pub name: String,
    pub description: String,
    pub input_schema: Option<Value>,
}

/// The current catalog of one ready server, including origin and protocol version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerCatalog {
    pub server_id: McpServerId,
    pub server_name: String,
    pub server_version: String,
    pub transport: &'static str,
    pub capabilities: Vec<McpCapability>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpCatalogEvent {
    StateChanged {
        server_id: McpServerId,
        state: McpConnectionState,
    },
    CatalogUpdated(McpServerCatalog),
    CatalogCleared {
        server_id: McpServerId,
    },
    ServerRemoved {
        server_id: McpServerId,
    },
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
}

struct ServerEntry {
    config: McpServerConfig,
    state: McpConnectionState,
    transport: Option<Arc<dyn McpTransport>>,
    catalog: Option<McpServerCatalog>,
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
        let (name, version, capabilities) = match ready {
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
    ) -> Result<(String, String, Vec<McpCapability>), McpTransportError> {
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
            discovered.extend(
                Self::discover_list(
                    transport,
                    config,
                    McpCapabilityKind::Skill,
                    "skills/list",
                    "skills",
                    false,
                )
                .await?,
            );
        }
        Ok((name, version, discovered))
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

    pub async fn disconnect(&self, id: &McpServerId) -> Result<(), McpError> {
        let transport = {
            let mut registry = self.lock_registry()?;
            let entry = registry.servers.get_mut(id).ok_or(McpError::NotFound)?;
            if entry.state == McpConnectionState::Disabled {
                return Err(McpError::Disabled);
            }
            entry.state = McpConnectionState::Configured;
            entry.catalog = None;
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
