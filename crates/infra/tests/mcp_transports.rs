use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::credentials::{
    CredentialError, CredentialProviderId, CredentialReference, CredentialScope,
};
use agent_core::identity::{AgentDid, UserId};
use agent_core::security::{ActionId, HttpsEndpoint};
use agent_infra::credentials::CredentialSecretStore;
use agent_infra::mcp::{
    McpCapabilityKind, McpConnectionState, McpManager, McpServerConfig, McpServerId, McpTransport,
    McpTransportConfig, McpTransportError, McpTransportFactory,
};
use agent_infra::mcp_transport::{
    HttpMcpTransport, InfraMcpTransportFactory, McpHttpClient, McpHttpResponse, StdioMcpTransport,
};
use async_trait::async_trait;
use chrono::{TimeDelta, Utc};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Debug, Clone)]
struct CapturedRequest {
    endpoint: String,
    headers: Vec<(String, String)>,
    body: Value,
}

impl CapturedRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

struct FakeHttp {
    responses: Mutex<VecDeque<Result<McpHttpResponse, McpTransportError>>>,
    requests: Mutex<Vec<CapturedRequest>>,
}

impl FakeHttp {
    fn new(responses: Vec<Result<McpHttpResponse, McpTransportError>>) -> Arc<Self> {
        Arc::new(Self {
            responses: Mutex::new(responses.into()),
            requests: Mutex::new(Vec::new()),
        })
    }

    fn requests(&self) -> Vec<CapturedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait]
impl McpHttpClient for FakeHttp {
    async fn post(
        &self,
        endpoint: &HttpsEndpoint,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        _timeout: Duration,
    ) -> Result<McpHttpResponse, McpTransportError> {
        self.requests.lock().unwrap().push(CapturedRequest {
            endpoint: endpoint.as_str().to_owned(),
            headers,
            body: serde_json::from_slice(&body).unwrap(),
        });
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .expect("scripted http response")
    }
}

struct FakeSecrets {
    secret: Mutex<Vec<u8>>,
    resolves: AtomicUsize,
}

impl FakeSecrets {
    fn new(secret: &[u8]) -> Arc<Self> {
        Arc::new(Self {
            secret: Mutex::new(secret.to_vec()),
            resolves: AtomicUsize::new(0),
        })
    }
}

#[async_trait]
impl CredentialSecretStore for FakeSecrets {
    async fn resolve(&self, _id: Uuid) -> Result<Zeroizing<Vec<u8>>, CredentialError> {
        self.resolves.fetch_add(1, Ordering::SeqCst);
        Ok(Zeroizing::new(self.secret.lock().unwrap().clone()))
    }
}

fn endpoint(value: &str) -> HttpsEndpoint {
    HttpsEndpoint::try_from(value).unwrap()
}

fn credential_reference() -> CredentialReference {
    let now = Utc::now();
    let scope = CredentialScope::new(
        UserId::from(Uuid::from_u128(1)),
        AgentDid::try_from("did:web:local.soma".to_owned()).unwrap(),
        ActionId::try_from("model.invoke".to_owned()).unwrap(),
        CredentialProviderId::try_from("mcp".to_owned()).unwrap(),
        endpoint("https://mcp.example/rpc"),
        now - TimeDelta::minutes(1),
        now + TimeDelta::days(1),
    )
    .unwrap();
    CredentialReference::from_parts(Uuid::now_v7(), scope)
}

fn http_config(with_credential: bool) -> McpServerConfig {
    let mut config = McpServerConfig::new(
        McpServerId::try_from("remote").unwrap(),
        McpTransportConfig::Http {
            endpoint: endpoint("https://mcp.example/rpc"),
        },
    );
    if with_credential {
        config.credential = Some(credential_reference());
    }
    config.connect_timeout = Duration::from_secs(2);
    config.request_timeout = Duration::from_secs(2);
    config
}

fn json_reply(id: u64, result: Value) -> McpHttpResponse {
    McpHttpResponse::new(
        200,
        vec![("Content-Type".to_owned(), "application/json".to_owned())],
        serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": id, "result": result})).unwrap(),
    )
}

#[tokio::test]
async fn http_transport_connects_with_auth_session_and_discovers_tools() {
    let sentinel = "mcp-sentinel-token";
    let initialize = McpHttpResponse::new(
        200,
        vec![
            ("Content-Type".to_owned(), "application/json".to_owned()),
            ("Mcp-Session-Id".to_owned(), "session-1".to_owned()),
        ],
        serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "protocolVersion": "2025-06-18",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "http-fake", "version": "9.9"}
            }
        }))
        .unwrap(),
    );
    let notification = McpHttpResponse::new(202, vec![], vec![]);
    let tools = json_reply(
        2,
        json!({"tools": [{
            "name": "search",
            "description": "Search docs",
            "inputSchema": {"type": "object"}
        }]}),
    );
    let fake = FakeHttp::new(vec![Ok(initialize), Ok(notification), Ok(tools)]);
    let secrets = FakeSecrets::new(sentinel.as_bytes());
    let factory = Arc::new(InfraMcpTransportFactory::with_client(
        Arc::clone(&fake) as Arc<dyn McpHttpClient>
    ));
    let manager = McpManager::new(
        factory as Arc<dyn McpTransportFactory>,
        Some(secrets as Arc<dyn CredentialSecretStore>),
    );
    manager.add_server(http_config(true)).await.unwrap();
    let id = McpServerId::try_from("remote").unwrap();
    manager.connect(&id).await.unwrap();
    assert_eq!(manager.state(&id).await, Some(McpConnectionState::Ready));
    let catalog = manager.server_catalog(&id).await.unwrap();
    assert_eq!(catalog.server_name, "http-fake");
    assert_eq!(catalog.server_version, "9.9");
    assert_eq!(catalog.transport, "http");
    assert_eq!(
        catalog
            .capabilities
            .iter()
            .map(|capability| (capability.kind, capability.name.as_str()))
            .collect::<Vec<_>>(),
        vec![(McpCapabilityKind::Tool, "search")]
    );

    let requests = fake.requests();
    assert_eq!(requests.len(), 3);
    for request in &requests {
        assert_eq!(request.endpoint, "https://mcp.example/rpc");
        assert_eq!(
            request.header("Authorization"),
            Some(format!("Bearer {sentinel}").as_str())
        );
        assert!(request
            .header("Accept")
            .unwrap_or_default()
            .contains("text/event-stream"));
    }
    assert_eq!(requests[0].body["method"], "initialize");
    assert_eq!(requests[0].body["id"], 1);
    assert_eq!(requests[1].body["method"], "notifications/initialized");
    assert!(requests[1].body.get("id").is_none());
    assert_eq!(requests[1].header("Mcp-Session-Id"), Some("session-1"));
    assert_eq!(requests[2].body["method"], "tools/list");
    assert_eq!(requests[2].header("Mcp-Session-Id"), Some("session-1"));

    let events = manager.take_events().await;
    assert!(!format!("{catalog:?}").contains(sentinel));
    assert!(!format!("{events:?}").contains(sentinel));
}

#[tokio::test]
async fn http_401_enters_needs_auth_without_leaking_the_credential() {
    let sentinel = "top-secret-token";
    let fake = FakeHttp::new(vec![Ok(McpHttpResponse::new(401, vec![], vec![]))]);
    let secrets = FakeSecrets::new(sentinel.as_bytes());
    let manager = McpManager::new(
        Arc::new(InfraMcpTransportFactory::with_client(
            Arc::clone(&fake) as Arc<dyn McpHttpClient>
        )) as Arc<dyn McpTransportFactory>,
        Some(secrets as Arc<dyn CredentialSecretStore>),
    );
    manager.add_server(http_config(true)).await.unwrap();
    let id = McpServerId::try_from("remote").unwrap();
    let error = manager.connect(&id).await.unwrap_err();
    assert!(matches!(
        error,
        agent_infra::mcp::McpError::Transport(McpTransportError::Unauthorized)
    ));
    assert_eq!(
        manager.state(&id).await,
        Some(McpConnectionState::NeedsAuth)
    );
    assert!(!format!("{error:?}").contains(sentinel));
    assert!(!error.to_string().contains(sentinel));
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0]
        .header("Authorization")
        .unwrap_or_default()
        .contains(sentinel));
}

#[tokio::test]
async fn http_sse_reply_is_decoded() {
    let body =
        b"event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"tools\":[]}}\n\n";
    let fake = FakeHttp::new(vec![Ok(McpHttpResponse::new(
        200,
        vec![("Content-Type".to_owned(), "text/event-stream".to_owned())],
        body.to_vec(),
    ))]);
    let transport = HttpMcpTransport::new(
        endpoint("https://mcp.example/rpc"),
        fake as Arc<dyn McpHttpClient>,
    );
    let result = transport.request("tools/list", json!({})).await.unwrap();
    assert_eq!(result, json!({"tools": []}));
    transport.close().await;
    assert_eq!(
        transport.request("tools/list", json!({})).await,
        Err(McpTransportError::Disconnected)
    );
}

#[tokio::test]
async fn http_json_error_and_bad_status_are_protocol_or_unavailable_failures() {
    let fake = FakeHttp::new(vec![
        Ok(McpHttpResponse::new(
            200,
            vec![("Content-Type".to_owned(), "application/json".to_owned())],
            serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32600}}))
                .unwrap(),
        )),
        Ok(McpHttpResponse::new(503, vec![], vec![])),
    ]);
    let transport = HttpMcpTransport::new(
        endpoint("https://mcp.example/rpc"),
        fake as Arc<dyn McpHttpClient>,
    );
    assert_eq!(
        transport.request("tools/list", json!({})).await,
        Err(McpTransportError::Protocol)
    );
    assert_eq!(
        transport.request("tools/list", json!({})).await,
        Err(McpTransportError::Unavailable)
    );
}

#[tokio::test]
async fn stdio_transport_frames_requests_and_skips_server_notifications() {
    let (client, server) = tokio::io::duplex(4096);
    let (read_half, write_half) = tokio::io::split(client);
    let transport = Arc::new(StdioMcpTransport::new(read_half, write_half));
    let server_task = tokio::spawn(async move {
        let (server_read, mut server_write) = tokio::io::split(server);
        let mut reader = BufReader::new(server_read);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let initialize: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(initialize["method"], "initialize");
        let id = initialize["id"].clone();
        server_write
            .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/tools/list_changed\",\"params\":{}}\n")
            .await
            .unwrap();
        server_write
            .write_all(
                format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"ok\":true}}}}\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        let notification: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(notification["method"], "notifications/initialized");
        assert!(notification.get("id").is_none());
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        let tools: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(tools["method"], "tools/list");
        let id = tools["id"].clone();
        server_write
            .write_all(
                format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"tools\":[]}}}}\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
    });

    assert_eq!(
        transport.request("initialize", json!({})).await.unwrap(),
        json!({"ok": true})
    );
    transport
        .notify("notifications/initialized", json!({}))
        .await
        .unwrap();
    assert_eq!(
        transport.request("tools/list", json!({})).await.unwrap(),
        json!({"tools": []})
    );
    server_task.await.unwrap();
    transport.close().await;
    assert_eq!(
        transport.request("tools/list", json!({})).await,
        Err(McpTransportError::Disconnected)
    );
}

#[tokio::test]
async fn stdio_transport_rejects_malformed_and_server_initiated_messages() {
    for response in [
        "not json\n".to_owned(),
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"sampling/createMessage\",\"params\":{}}\n"
            .to_owned(),
    ] {
        let (client, server) = tokio::io::duplex(4096);
        let (read_half, write_half) = tokio::io::split(client);
        let transport = StdioMcpTransport::new(read_half, write_half);
        let server_task = tokio::spawn(async move {
            let (server_read, mut server_write) = tokio::io::split(server);
            let mut reader = BufReader::new(server_read);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            server_write.write_all(response.as_bytes()).await.unwrap();
        });
        assert_eq!(
            transport.request("tools/list", json!({})).await,
            Err(McpTransportError::Protocol)
        );
        server_task.await.unwrap();
    }

    let (client, server) = tokio::io::duplex(4096);
    let (read_half, write_half) = tokio::io::split(client);
    let transport = StdioMcpTransport::new(read_half, write_half);
    drop(server);
    assert_eq!(
        transport.request("tools/list", json!({})).await,
        Err(McpTransportError::Disconnected)
    );
}

#[tokio::test]
async fn stdio_spawn_failure_and_bad_credentials_are_unavailable() {
    let error = StdioMcpTransport::spawn(
        Path::new("/nonexistent/soma-mcp-test-binary"),
        &[],
        &BTreeMap::new(),
        Some("spawn-secret"),
    )
    .err()
    .expect("spawn must fail");
    assert_eq!(error, McpTransportError::Unavailable);
    assert!(!format!("{error:?}").contains("spawn-secret"));

    let config = McpServerConfig::new(
        McpServerId::try_from("local").unwrap(),
        McpTransportConfig::Stdio {
            program: "/nonexistent/soma-mcp-test-binary".into(),
            args: vec![],
            env: BTreeMap::new(),
        },
    );
    let factory = InfraMcpTransportFactory::new().unwrap();
    let error = factory
        .open(&config, Some(Zeroizing::new(vec![0xff, 0xfe])))
        .await
        .err()
        .expect("invalid UTF-8 credential must fail");
    assert_eq!(error, McpTransportError::Unavailable);
}

#[test]
fn http_endpoints_must_use_https() {
    assert!(HttpsEndpoint::try_from("https://mcp.example/rpc").is_ok());
    assert!(HttpsEndpoint::try_from("http://mcp.example/rpc").is_err());
    assert!(HttpsEndpoint::try_from("https://user@mcp.example/rpc").is_err());
}
