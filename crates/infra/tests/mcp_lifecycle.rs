use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::credentials::{
    CredentialError, CredentialProviderId, CredentialReference, CredentialScope,
};
use agent_core::identity::{AgentDid, UserId};
use agent_core::security::{ActionId, HttpsEndpoint};
use agent_infra::credentials::CredentialSecretStore;
use agent_infra::mcp::{
    McpCapabilityKind, McpCatalogEvent, McpConfigError, McpConnectionState, McpError, McpManager,
    McpServerConfig, McpServerId, McpTransport, McpTransportConfig, McpTransportError,
    McpTransportFactory,
};
use async_trait::async_trait;
use chrono::{TimeDelta, Utc};
use serde_json::{json, Value};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Clone)]
struct Script {
    tools: Vec<Value>,
    resources: Vec<Value>,
    prompts: Vec<Value>,
    fail_request: Option<McpTransportError>,
    fail_notify: bool,
    open_error: Option<McpTransportError>,
}

impl Script {
    fn tools(tools: &[&str]) -> Self {
        Self {
            tools: tools
                .iter()
                .map(|name| {
                    json!({
                        "name": name,
                        "description": format!("{name} tool"),
                        "inputSchema": {"type": "object"}
                    })
                })
                .collect(),
            resources: Vec::new(),
            prompts: Vec::new(),
            fail_request: None,
            fail_notify: false,
            open_error: None,
        }
    }

    fn with_resources_and_prompts(mut self) -> Self {
        self.resources = vec![json!({
            "uri": "doc://guide",
            "name": "Guide",
            "description": "A guide"
        })];
        self.prompts = vec![json!({
            "name": "summarize",
            "description": "Summarize text"
        })];
        self
    }
}

struct FakeTransport {
    script: Script,
    calls: Mutex<Vec<String>>,
    closed: AtomicBool,
}

impl FakeTransport {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl McpTransport for FakeTransport {
    async fn request(&self, method: &str, _params: Value) -> Result<Value, McpTransportError> {
        self.calls.lock().unwrap().push(method.to_owned());
        if let Some(error) = self.script.fail_request {
            return Err(error);
        }
        match method {
            "initialize" => Ok(json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {"tools": {}, "resources": {}, "prompts": {}},
                "serverInfo": {"name": "fake", "version": "1.2.3"}
            })),
            "tools/list" => Ok(json!({"tools": self.script.tools})),
            "resources/list" => Ok(json!({"resources": self.script.resources})),
            "prompts/list" => Ok(json!({"prompts": self.script.prompts})),
            _ => Err(McpTransportError::Protocol),
        }
    }

    async fn notify(&self, method: &str, _params: Value) -> Result<(), McpTransportError> {
        self.calls.lock().unwrap().push(method.to_owned());
        if self.script.fail_notify {
            Err(McpTransportError::Protocol)
        } else {
            Ok(())
        }
    }

    async fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

struct ScriptedFactory {
    scripts: Mutex<VecDeque<Script>>,
    opened: Mutex<Vec<Arc<FakeTransport>>>,
    credentials: Mutex<Vec<Option<Vec<u8>>>>,
    open_failures: Mutex<VecDeque<McpTransportError>>,
}

impl ScriptedFactory {
    fn new(scripts: Vec<Script>) -> Arc<Self> {
        Arc::new(Self {
            scripts: Mutex::new(scripts.into()),
            opened: Mutex::new(Vec::new()),
            credentials: Mutex::new(Vec::new()),
            open_failures: Mutex::new(VecDeque::new()),
        })
    }

    fn last(&self) -> Arc<FakeTransport> {
        self.opened
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("opened transport")
    }

    fn opened_count(&self) -> usize {
        self.opened.lock().unwrap().len()
    }

    fn credentials(&self) -> Vec<Option<Vec<u8>>> {
        self.credentials.lock().unwrap().clone()
    }
}

#[async_trait]
impl McpTransportFactory for ScriptedFactory {
    async fn open(
        &self,
        _config: &McpServerConfig,
        credential: Option<Zeroizing<Vec<u8>>>,
    ) -> Result<Arc<dyn McpTransport>, McpTransportError> {
        self.credentials
            .lock()
            .unwrap()
            .push(credential.map(|bytes| bytes.to_vec()));
        if let Some(error) = self.open_failures.lock().unwrap().pop_front() {
            return Err(error);
        }
        let Some(script) = self.scripts.lock().unwrap().pop_front() else {
            return Err(McpTransportError::Unavailable);
        };
        if let Some(error) = script.open_error {
            return Err(error);
        }
        let transport = Arc::new(FakeTransport {
            script,
            calls: Mutex::new(Vec::new()),
            closed: AtomicBool::new(false),
        });
        self.opened.lock().unwrap().push(Arc::clone(&transport));
        Ok(transport)
    }
}

struct FakeSecrets {
    secret: Mutex<Result<Vec<u8>, ()>>,
    resolved: AtomicUsize,
}

impl FakeSecrets {
    fn new(secret: Result<&[u8], ()>) -> Arc<Self> {
        Arc::new(Self {
            secret: Mutex::new(secret.map(|bytes| bytes.to_vec())),
            resolved: AtomicUsize::new(0),
        })
    }

    fn set(&self, secret: Result<&[u8], ()>) {
        *self.secret.lock().unwrap() = secret.map(|bytes| bytes.to_vec());
    }
}

#[async_trait]
impl CredentialSecretStore for FakeSecrets {
    async fn resolve(&self, _id: Uuid) -> Result<Zeroizing<Vec<u8>>, CredentialError> {
        self.resolved.fetch_add(1, Ordering::SeqCst);
        let secret = self.secret.lock().unwrap().clone();
        secret
            .map(Zeroizing::new)
            .map_err(|_| CredentialError::CredentialUnavailable)
    }
}

fn server_id(value: &str) -> McpServerId {
    McpServerId::try_from(value).unwrap()
}

fn stdio_config(id: &str) -> McpServerConfig {
    let mut config = McpServerConfig::new(
        server_id(id),
        McpTransportConfig::Stdio {
            program: "/bin/echo".into(),
            args: vec!["mcp".to_owned()],
            env: BTreeMap::new(),
        },
    );
    config.connect_timeout = Duration::from_secs(1);
    config.request_timeout = Duration::from_secs(1);
    config
}

fn endpoint(value: &str) -> HttpsEndpoint {
    HttpsEndpoint::try_from(value).unwrap()
}

fn credential_reference(destination: &str) -> CredentialReference {
    let now = Utc::now();
    let scope = CredentialScope::new(
        UserId::from(Uuid::from_u128(1)),
        AgentDid::try_from("did:web:local.soma".to_owned()).unwrap(),
        ActionId::try_from("model.invoke".to_owned()).unwrap(),
        CredentialProviderId::try_from("fake".to_owned()).unwrap(),
        endpoint(destination),
        now - TimeDelta::minutes(1),
        now + TimeDelta::days(1),
    )
    .unwrap();
    CredentialReference::from_parts(Uuid::now_v7(), scope)
}

fn http_config(
    id: &str,
    destination: &str,
    credential: Option<CredentialReference>,
) -> McpServerConfig {
    let mut config = McpServerConfig::new(
        server_id(id),
        McpTransportConfig::Http {
            endpoint: endpoint(destination),
        },
    );
    config.credential = credential;
    config.connect_timeout = Duration::from_secs(1);
    config.request_timeout = Duration::from_secs(1);
    config
}

#[tokio::test]
async fn connect_discovers_capabilities_with_origin_and_version() {
    let factory = ScriptedFactory::new(vec![
        Script::tools(&["echo", "calc"]).with_resources_and_prompts()
    ]);
    let manager = McpManager::new(Arc::clone(&factory) as Arc<dyn McpTransportFactory>, None);
    let config = stdio_config("alpha");
    manager.add_server(config).await.unwrap();
    assert_eq!(
        manager.state(&server_id("alpha")).await,
        Some(McpConnectionState::Configured)
    );

    manager.connect(&server_id("alpha")).await.unwrap();
    assert_eq!(
        manager.state(&server_id("alpha")).await,
        Some(McpConnectionState::Ready)
    );
    let catalog = manager.server_catalog(&server_id("alpha")).await.unwrap();
    assert_eq!(catalog.server_name, "fake");
    assert_eq!(catalog.server_version, "1.2.3");
    assert_eq!(catalog.transport, "stdio");
    let kinds = catalog
        .capabilities
        .iter()
        .map(|capability| (capability.kind, capability.name.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        kinds,
        vec![
            (McpCapabilityKind::Tool, "echo"),
            (McpCapabilityKind::Tool, "calc"),
            (McpCapabilityKind::Resource, "doc://guide"),
            (McpCapabilityKind::Prompt, "summarize"),
        ]
    );
    let echo = &catalog.capabilities[0];
    assert_eq!(echo.server_id, server_id("alpha"));
    assert_eq!(echo.description, "echo tool");
    assert_eq!(echo.input_schema, Some(json!({"type": "object"})));
    assert_eq!(
        factory.last().calls(),
        vec![
            "initialize",
            "notifications/initialized",
            "tools/list",
            "resources/list",
            "prompts/list",
        ]
    );
    let events = manager.take_events().await;
    assert!(events.iter().any(|event| matches!(
        event,
        McpCatalogEvent::CatalogUpdated(catalog) if catalog.server_id == server_id("alpha")
    )));
}

#[tokio::test]
async fn auth_failure_enters_needs_auth_without_leaking_the_secret() {
    let sentinel = "sentinel-token-123";
    let secrets = FakeSecrets::new(Ok(sentinel.as_bytes()));
    let factory = ScriptedFactory::new(vec![Script {
        fail_request: Some(McpTransportError::Unauthorized),
        ..Script::tools(&[])
    }]);
    let manager = McpManager::new(
        Arc::clone(&factory) as Arc<dyn McpTransportFactory>,
        Some(Arc::clone(&secrets) as Arc<dyn CredentialSecretStore>),
    );
    let config = http_config(
        "secure",
        "https://mcp.example/rpc",
        Some(credential_reference("https://mcp.example/rpc")),
    );
    manager.add_server(config).await.unwrap();
    let error = manager.connect(&server_id("secure")).await.unwrap_err();
    assert!(matches!(
        error,
        McpError::Transport(McpTransportError::Unauthorized)
    ));
    assert_eq!(
        manager.state(&server_id("secure")).await,
        Some(McpConnectionState::NeedsAuth)
    );
    assert!(manager.server_catalog(&server_id("secure")).await.is_none());
    assert_eq!(
        factory.credentials(),
        vec![Some(sentinel.as_bytes().to_vec())]
    );
    assert!(!format!("{error:?}").contains(sentinel));
    assert!(!error.to_string().contains(sentinel));
    let events = manager.take_events().await;
    assert!(!format!("{events:?}").contains(sentinel));

    // A missing credential also enters needs_auth and never reaches the factory.
    let missing = FakeSecrets::new(Err(()));
    let factory2 = ScriptedFactory::new(vec![Script::tools(&[])]);
    let manager2 = McpManager::new(
        Arc::clone(&factory2) as Arc<dyn McpTransportFactory>,
        Some(Arc::clone(&missing) as Arc<dyn CredentialSecretStore>),
    );
    manager2
        .add_server(http_config(
            "secure",
            "https://mcp.example/rpc",
            Some(credential_reference("https://mcp.example/rpc")),
        ))
        .await
        .unwrap();
    assert!(matches!(
        manager2.connect(&server_id("secure")).await,
        Err(McpError::NeedsAuth)
    ));
    assert_eq!(
        manager2.state(&server_id("secure")).await,
        Some(McpConnectionState::NeedsAuth)
    );
    assert_eq!(factory2.opened_count(), 0);
}

#[tokio::test]
async fn reconnect_replaces_stale_capabilities_when_a_tool_is_removed() {
    let factory = ScriptedFactory::new(vec![
        Script::tools(&["echo", "calc"]),
        Script::tools(&["echo"]),
    ]);
    let manager = McpManager::new(Arc::clone(&factory) as Arc<dyn McpTransportFactory>, None);
    manager.add_server(stdio_config("alpha")).await.unwrap();
    manager.connect(&server_id("alpha")).await.unwrap();
    let first = manager.server_catalog(&server_id("alpha")).await.unwrap();
    assert_eq!(first.capabilities.len(), 2);

    manager.reconnect(&server_id("alpha")).await.unwrap();
    let second = manager.server_catalog(&server_id("alpha")).await.unwrap();
    assert_eq!(second.capabilities.len(), 1);
    assert_eq!(second.capabilities[0].name, "echo");
    assert_eq!(
        manager.state(&server_id("alpha")).await,
        Some(McpConnectionState::Ready)
    );
    let events = manager.take_events().await;
    assert!(events
        .iter()
        .any(|event| matches!(event, McpCatalogEvent::CatalogCleared { .. })));
}

#[tokio::test]
async fn disconnect_and_removal_drop_catalog_and_close_transport() {
    let factory = ScriptedFactory::new(vec![Script::tools(&["echo"])]);
    let manager = McpManager::new(Arc::clone(&factory) as Arc<dyn McpTransportFactory>, None);
    manager.add_server(stdio_config("alpha")).await.unwrap();
    manager.connect(&server_id("alpha")).await.unwrap();
    let transport = factory.last();
    manager.disconnect(&server_id("alpha")).await.unwrap();
    assert_eq!(
        manager.state(&server_id("alpha")).await,
        Some(McpConnectionState::Configured)
    );
    assert!(manager.server_catalog(&server_id("alpha")).await.is_none());
    assert!(transport.closed());

    // No second script is available: the second connect fails, leaving no stale catalog.
    assert!(matches!(
        manager.connect(&server_id("alpha")).await,
        Err(McpError::Transport(McpTransportError::Unavailable))
    ));
    assert!(manager.server_catalog(&server_id("alpha")).await.is_none());
    assert_eq!(
        manager.state(&server_id("alpha")).await,
        Some(McpConnectionState::Failed)
    );

    manager.remove_server(&server_id("alpha")).await.unwrap();
    assert_eq!(manager.state(&server_id("alpha")).await, None);
    assert!(manager.catalog().await.is_empty());
    let events = manager.take_events().await;
    assert!(events
        .iter()
        .any(|event| matches!(event, McpCatalogEvent::ServerRemoved { .. })));
}

#[tokio::test]
async fn duplicate_and_invalid_server_identities_are_rejected() {
    let factory = ScriptedFactory::new(vec![]);
    let manager = McpManager::new(factory as Arc<dyn McpTransportFactory>, None);
    for invalid in ["", "bad id", "..", "a/b", &"x".repeat(49)] {
        assert_eq!(
            McpServerId::try_from(invalid).unwrap_err(),
            McpConfigError::InvalidServerId
        );
    }
    manager.add_server(stdio_config("alpha")).await.unwrap();
    assert!(matches!(
        manager.add_server(stdio_config("alpha")).await,
        Err(McpError::Config(McpConfigError::DuplicateServer))
    ));
    assert!(matches!(
        manager.connect(&server_id("alpha")).await,
        Err(McpError::Transport(_))
    ));
}

#[tokio::test]
async fn disabled_servers_stay_disabled_until_enabled() {
    let factory = ScriptedFactory::new(vec![Script::tools(&["echo"])]);
    let manager = McpManager::new(Arc::clone(&factory) as Arc<dyn McpTransportFactory>, None);
    let mut config = stdio_config("alpha");
    config.enabled = false;
    manager.add_server(config).await.unwrap();
    assert_eq!(
        manager.state(&server_id("alpha")).await,
        Some(McpConnectionState::Disabled)
    );
    assert!(matches!(
        manager.connect(&server_id("alpha")).await,
        Err(McpError::Disabled)
    ));
    manager.enable(&server_id("alpha")).await.unwrap();
    assert_eq!(
        manager.state(&server_id("alpha")).await,
        Some(McpConnectionState::Configured)
    );
    manager.connect(&server_id("alpha")).await.unwrap();
    let transport = factory.last();
    manager.disable(&server_id("alpha")).await.unwrap();
    assert_eq!(
        manager.state(&server_id("alpha")).await,
        Some(McpConnectionState::Disabled)
    );
    assert!(manager.server_catalog(&server_id("alpha")).await.is_none());
    assert!(transport.closed());
    assert!(matches!(
        manager.connect(&server_id("alpha")).await,
        Err(McpError::Disabled)
    ));
}

#[tokio::test]
async fn credential_change_closes_the_connection_and_allows_a_fresh_connect() {
    let secrets = FakeSecrets::new(Ok(b"first-token"));
    let factory = ScriptedFactory::new(vec![Script::tools(&["echo"]), Script::tools(&["echo"])]);
    let manager = McpManager::new(
        Arc::clone(&factory) as Arc<dyn McpTransportFactory>,
        Some(Arc::clone(&secrets) as Arc<dyn CredentialSecretStore>),
    );
    let reference = credential_reference("https://mcp.example/rpc");
    let credential_id = reference.id();
    manager
        .add_server(http_config(
            "secure",
            "https://mcp.example/rpc",
            Some(reference),
        ))
        .await
        .unwrap();
    manager.connect(&server_id("secure")).await.unwrap();
    let first_transport = factory.last();
    assert!(manager
        .credential_changed(Uuid::from_u128(999))
        .await
        .is_empty());
    assert_eq!(
        manager.credential_changed(credential_id).await,
        vec![server_id("secure")]
    );
    assert_eq!(
        manager.state(&server_id("secure")).await,
        Some(McpConnectionState::Configured)
    );
    assert!(manager.server_catalog(&server_id("secure")).await.is_none());
    assert!(first_transport.closed());

    secrets.set(Ok(b"second-token"));
    manager.connect(&server_id("secure")).await.unwrap();
    assert_eq!(
        manager.state(&server_id("secure")).await,
        Some(McpConnectionState::Ready)
    );
    let credentials = factory.credentials();
    assert_eq!(credentials[0], Some(b"first-token".to_vec()));
    assert_eq!(credentials[1], Some(b"second-token".to_vec()));
}

#[tokio::test]
async fn transport_failures_set_failed_and_a_later_connect_recovers() {
    let factory = ScriptedFactory::new(vec![Script::tools(&["echo"])]);
    factory
        .open_failures
        .lock()
        .unwrap()
        .push_back(McpTransportError::Unavailable);
    let manager = McpManager::new(Arc::clone(&factory) as Arc<dyn McpTransportFactory>, None);
    manager.add_server(stdio_config("alpha")).await.unwrap();
    assert!(matches!(
        manager.connect(&server_id("alpha")).await,
        Err(McpError::Transport(McpTransportError::Unavailable))
    ));
    assert_eq!(
        manager.state(&server_id("alpha")).await,
        Some(McpConnectionState::Failed)
    );
    assert!(manager.server_catalog(&server_id("alpha")).await.is_none());
    manager.connect(&server_id("alpha")).await.unwrap();
    assert_eq!(
        manager.state(&server_id("alpha")).await,
        Some(McpConnectionState::Ready)
    );
}

#[tokio::test]
async fn malformed_tool_catalog_is_a_protocol_failure() {
    let factory = ScriptedFactory::new(vec![Script {
        tools: vec![json!({"name": "broken"})],
        resources: vec![],
        prompts: vec![],
        fail_request: None,
        fail_notify: false,
        open_error: None,
    }]);
    let manager = McpManager::new(factory as Arc<dyn McpTransportFactory>, None);
    manager.add_server(stdio_config("alpha")).await.unwrap();
    assert!(matches!(
        manager.connect(&server_id("alpha")).await,
        Err(McpError::Transport(McpTransportError::Protocol))
    ));
    assert_eq!(
        manager.state(&server_id("alpha")).await,
        Some(McpConnectionState::Failed)
    );
    assert!(manager.server_catalog(&server_id("alpha")).await.is_none());
}

#[tokio::test]
async fn shutdown_closes_every_connection_and_clears_catalogs() {
    let factory = ScriptedFactory::new(vec![Script::tools(&["echo"]), Script::tools(&["calc"])]);
    let manager = McpManager::new(Arc::clone(&factory) as Arc<dyn McpTransportFactory>, None);
    manager.add_server(stdio_config("alpha")).await.unwrap();
    manager.add_server(stdio_config("beta")).await.unwrap();
    manager.connect(&server_id("alpha")).await.unwrap();
    manager.connect(&server_id("beta")).await.unwrap();
    let opened = factory.opened.lock().unwrap().clone();
    assert_eq!(opened.len(), 2);
    manager.shutdown().await;
    assert_eq!(
        manager.state(&server_id("alpha")).await,
        Some(McpConnectionState::Configured)
    );
    assert_eq!(
        manager.state(&server_id("beta")).await,
        Some(McpConnectionState::Configured)
    );
    assert!(manager.catalog().await.is_empty());
    assert!(opened.iter().all(|transport| transport.closed()));
}

#[tokio::test]
async fn configuration_validation_rejects_bad_timeouts_and_credential_targets() {
    let factory = ScriptedFactory::new(vec![]);
    let manager = McpManager::new(factory as Arc<dyn McpTransportFactory>, None);
    let mut zero = stdio_config("alpha");
    zero.request_timeout = Duration::ZERO;
    assert!(matches!(
        manager.add_server(zero).await,
        Err(McpError::Config(McpConfigError::InvalidTimeout))
    ));
    let mismatched = http_config(
        "secure",
        "https://mcp.example/rpc",
        Some(credential_reference("https://other.example/rpc")),
    );
    assert!(matches!(
        manager.add_server(mismatched).await,
        Err(McpError::Config(McpConfigError::CredentialMismatch))
    ));
}
