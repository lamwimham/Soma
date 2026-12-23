use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::credentials::{
    CredentialError, CredentialProviderId, CredentialReference, CredentialScope,
};
use agent_core::identity::{AgentDid, UserId};
use agent_core::security::{ActionId, HttpsEndpoint};
use agent_infra::credentials::CredentialSecretStore;
use agent_infra::mcp::{
    McpConnectionState, McpError, McpManager, McpServerConfig, McpServerId, McpToolContent,
    McpTransport, McpTransportConfig, McpTransportError, McpTransportFactory,
};
use async_trait::async_trait;
use chrono::{TimeDelta, Utc};
use serde_json::{json, Value};
use uuid::Uuid;
use zeroize::Zeroizing;

struct FakeTransport {
    call_results: Mutex<VecDeque<Result<Value, McpTransportError>>>,
    calls: Mutex<Vec<String>>,
    delay: Option<Duration>,
    closed: AtomicBool,
}

impl FakeTransport {
    fn new(call_results: Vec<Result<Value, McpTransportError>>) -> Arc<Self> {
        Arc::new(Self {
            call_results: Mutex::new(call_results.into()),
            calls: Mutex::new(Vec::new()),
            delay: None,
            closed: AtomicBool::new(false),
        })
    }

    fn delayed(mut self: Arc<Self>, delay: Duration) -> Arc<Self> {
        Arc::get_mut(&mut self).unwrap().delay = Some(delay);
        self
    }

    fn tool_calls(&self) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|method| method.as_str() == "tools/call")
            .count()
    }
}

#[async_trait]
impl McpTransport for FakeTransport {
    async fn request(&self, method: &str, _params: Value) -> Result<Value, McpTransportError> {
        self.calls.lock().unwrap().push(method.to_owned());
        if method == "tools/call" {
            if let Some(delay) = self.delay {
                tokio::time::sleep(delay).await;
            }
            return self
                .call_results
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Err(McpTransportError::Unavailable));
        }
        match method {
            "initialize" => Ok(json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "fake", "version": "1.0"}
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
            _ => Err(McpTransportError::Protocol),
        }
    }

    async fn notify(&self, _method: &str, _params: Value) -> Result<(), McpTransportError> {
        Ok(())
    }

    async fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

struct FakeFactory {
    transports: Mutex<VecDeque<Arc<FakeTransport>>>,
}

impl FakeFactory {
    fn new(transports: Vec<Arc<FakeTransport>>) -> Arc<Self> {
        Arc::new(Self {
            transports: Mutex::new(transports.into()),
        })
    }
}

#[async_trait]
impl McpTransportFactory for FakeFactory {
    async fn open(
        &self,
        _config: &McpServerConfig,
        _credential: Option<Zeroizing<Vec<u8>>>,
    ) -> Result<Arc<dyn McpTransport>, McpTransportError> {
        Ok(self
            .transports
            .lock()
            .unwrap()
            .pop_front()
            .expect("scripted transport"))
    }
}

struct FakeSecrets {
    secret: Vec<u8>,
}

#[async_trait]
impl CredentialSecretStore for FakeSecrets {
    async fn resolve(&self, _id: Uuid) -> Result<Zeroizing<Vec<u8>>, CredentialError> {
        Ok(Zeroizing::new(self.secret.clone()))
    }
}

fn endpoint() -> HttpsEndpoint {
    HttpsEndpoint::try_from("https://mcp.example/rpc").unwrap()
}

fn credential_reference() -> CredentialReference {
    let now = Utc::now();
    let scope = CredentialScope::new(
        UserId::from(Uuid::from_u128(1)),
        AgentDid::try_from("did:web:local.soma".to_owned()).unwrap(),
        ActionId::try_from("model.invoke".to_owned()).unwrap(),
        CredentialProviderId::try_from("mcp".to_owned()).unwrap(),
        endpoint(),
        now - TimeDelta::minutes(1),
        now + TimeDelta::days(1),
    )
    .unwrap();
    CredentialReference::from_parts(Uuid::now_v7(), scope)
}

fn http_server(credential: bool) -> McpServerConfig {
    let mut config = McpServerConfig::new(
        McpServerId::try_from("remote").unwrap(),
        McpTransportConfig::Http {
            endpoint: endpoint(),
        },
    );
    if credential {
        config.credential = Some(credential_reference());
    }
    config.request_timeout = Duration::from_secs(1);
    config
}

fn stdio_server(id: &str) -> McpServerConfig {
    let mut config = McpServerConfig::new(
        McpServerId::try_from(id).unwrap(),
        McpTransportConfig::Stdio {
            program: "/bin/echo".into(),
            args: Vec::new(),
            env: Default::default(),
        },
    );
    config.request_timeout = Duration::from_secs(1);
    config
}

#[tokio::test]
async fn call_tool_returns_bounded_redacted_content_and_executes_once() {
    let sentinel = "tool-sentinel-token";
    let transport = FakeTransport::new(vec![Ok(json!({
        "isError": false,
        "content": [
            {"type": "text", "text": format!("hello {sentinel} world")},
            {"type": "image", "data": "QUJDRA==", "mimeType": "image/png"},
            {"type": "video", "data": "AAAA"},
            {"type": "resource", "resource": {"uri": "doc://a", "text": format!("res {sentinel}")}},
            {"type": "text", "text": "x".repeat(40_000)}
        ]
    }))]);
    let manager = McpManager::new(
        FakeFactory::new(vec![transport.clone()]) as Arc<dyn McpTransportFactory>,
        Some(Arc::new(FakeSecrets {
            secret: sentinel.as_bytes().to_vec(),
        }) as Arc<dyn CredentialSecretStore>),
    );
    manager.add_server(http_server(true)).unwrap();
    let id = McpServerId::try_from("remote").unwrap();
    manager.connect(&id).await.unwrap();

    let output = manager
        .call_tool(&id, "echo", json!({"message": "hi"}))
        .await
        .unwrap();
    assert_eq!(transport.tool_calls(), 1);
    assert!(!output.is_error);
    assert!(output.truncated);
    assert_eq!(
        output.content[0],
        McpToolContent::Text("hello [redacted] world".to_owned())
    );
    assert_eq!(
        output.content[1],
        McpToolContent::Binary {
            kind: "image",
            mime_type: "image/png".to_owned(),
            bytes: 8
        }
    );
    assert_eq!(output.content[2], McpToolContent::Unsupported);
    assert_eq!(
        output.content[3],
        McpToolContent::ResourceText {
            uri: "doc://a".to_owned(),
            text: "res [redacted]".to_owned()
        }
    );
    let text_bytes: usize = output
        .content
        .iter()
        .map(|content| match content {
            McpToolContent::Text(text) | McpToolContent::ResourceText { text, .. } => text.len(),
            _ => 0,
        })
        .sum();
    assert!(text_bytes <= 32 * 1024);
    assert!(!format!("{output:?}").contains(sentinel));
}

#[tokio::test]
async fn invalid_arguments_and_unknown_capabilities_never_call_the_server() {
    let transport = FakeTransport::new(vec![]);
    let manager = McpManager::new(
        FakeFactory::new(vec![transport.clone()]) as Arc<dyn McpTransportFactory>,
        None,
    );
    manager.add_server(stdio_server("alpha")).unwrap();
    let id = McpServerId::try_from("alpha").unwrap();
    assert!(matches!(
        manager
            .call_tool(&id, "echo", json!({"message": "hi"}))
            .await,
        Err(McpError::Unavailable)
    ));
    manager.connect(&id).await.unwrap();
    assert_eq!(transport.tool_calls(), 0);

    for arguments in [
        json!({}),
        json!({"message": 1}),
        json!({"message": "hi", "extra": true}),
        json!(["message"]),
    ] {
        assert!(matches!(
            manager.call_tool(&id, "echo", arguments).await,
            Err(McpError::InvalidArguments)
        ));
    }
    assert!(matches!(
        manager
            .call_tool(&id, "other", json!({"message": "hi"}))
            .await,
        Err(McpError::UnknownCapability)
    ));
    let missing = McpServerId::try_from("missing").unwrap();
    assert!(matches!(
        manager
            .call_tool(&missing, "echo", json!({"message": "hi"}))
            .await,
        Err(McpError::NotFound)
    ));
    assert_eq!(transport.tool_calls(), 0);

    manager.disconnect(&id).await.unwrap();
    assert!(matches!(
        manager
            .call_tool(&id, "echo", json!({"message": "hi"}))
            .await,
        Err(McpError::Unavailable)
    ));
    assert_eq!(transport.tool_calls(), 0);
}

#[tokio::test]
async fn timeout_fails_closed_and_clears_the_catalog() {
    let mut server = stdio_server("alpha");
    server.request_timeout = Duration::from_millis(10);
    let transport =
        FakeTransport::new(vec![Ok(json!({"content": []}))]).delayed(Duration::from_millis(100));
    let manager = McpManager::new(
        FakeFactory::new(vec![transport.clone()]) as Arc<dyn McpTransportFactory>,
        None,
    );
    manager.add_server(server).unwrap();
    let id = McpServerId::try_from("alpha").unwrap();
    manager.connect(&id).await.unwrap();
    assert!(matches!(
        manager
            .call_tool(&id, "echo", json!({"message": "hi"}))
            .await,
        Err(McpError::Transport(McpTransportError::Timeout))
    ));
    assert_eq!(manager.state(&id), Some(McpConnectionState::Failed));
    assert!(manager.server_catalog(&id).is_none());
    assert!(transport.closed.load(Ordering::SeqCst));
    let events = manager.take_events();
    assert!(events.iter().any(|event| matches!(
        event,
        agent_infra::mcp::McpCatalogEvent::CatalogCleared { .. }
    )));
}

#[tokio::test]
async fn disconnect_during_call_fails_closed_and_malformed_output_is_rejected() {
    for result in [
        Err(McpTransportError::Disconnected),
        Ok(json!({"content": "not-an-array"})),
        Ok(json!({"isError": true, "content": [{"type": "text", "text": "tool failed"}]})),
    ] {
        let expect_error = result.is_err()
            || matches!(&result, Ok(value) if value.get("content").and_then(Value::as_array).is_none());
        let transport = FakeTransport::new(vec![result]);
        let manager = McpManager::new(
            FakeFactory::new(vec![transport.clone()]) as Arc<dyn McpTransportFactory>,
            None,
        );
        manager.add_server(stdio_server("alpha")).unwrap();
        let id = McpServerId::try_from("alpha").unwrap();
        manager.connect(&id).await.unwrap();
        let outcome = manager
            .call_tool(&id, "echo", json!({"message": "hi"}))
            .await;
        if expect_error {
            assert!(outcome.is_err());
            assert_eq!(manager.state(&id), Some(McpConnectionState::Failed));
            assert!(manager.server_catalog(&id).is_none());
        } else {
            let output = outcome.unwrap();
            assert!(output.is_error);
            assert_eq!(
                output.content,
                vec![McpToolContent::Text("tool failed".to_owned())]
            );
            assert_eq!(manager.state(&id), Some(McpConnectionState::Ready));
        }
    }
}
