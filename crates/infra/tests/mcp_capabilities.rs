use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::credentials::{
    CredentialError, CredentialProviderId, CredentialReference, CredentialScope,
};
use agent_core::identity::{AgentDid, UserId};
use agent_core::security::{ActionId, HttpsEndpoint};
use agent_infra::credentials::CredentialSecretStore;
use agent_infra::mcp::{
    McpConnectionState, McpError, McpManager, McpPromptMessage, McpPromptResult, McpResourceItem,
    McpServerConfig, McpServerId, McpTransport, McpTransportConfig, McpTransportError,
    McpTransportFactory,
};
use async_trait::async_trait;
use chrono::{TimeDelta, Utc};
use serde_json::{json, Value};
use uuid::Uuid;
use zeroize::Zeroizing;

struct FakeTransport {
    capabilities: Value,
    resources: Vec<Value>,
    prompts: Vec<Value>,
    responses: Mutex<VecDeque<Result<Value, McpTransportError>>>,
    calls: Mutex<Vec<String>>,
}

#[async_trait]
impl McpTransport for FakeTransport {
    async fn request(&self, method: &str, _params: Value) -> Result<Value, McpTransportError> {
        self.calls.lock().unwrap().push(method.to_owned());
        match method {
            "initialize" => Ok(json!({
                "protocolVersion": "2025-06-18",
                "capabilities": self.capabilities,
                "serverInfo": {"name": "cap-fake", "version": "1.0"}
            })),
            "tools/list" => Ok(json!({"tools": []})),
            "resources/list" => Ok(json!({"resources": self.resources})),
            "prompts/list" => Ok(json!({"prompts": self.prompts})),
            "resources/read" | "prompts/get" => self
                .responses
                .lock()
                .unwrap()
                .pop_front()
                .expect("scripted reply"),
            _ => Err(McpTransportError::Protocol),
        }
    }

    async fn notify(&self, _method: &str, _params: Value) -> Result<(), McpTransportError> {
        Ok(())
    }

    async fn close(&self) {}
}

struct FakeFactory {
    transports: Mutex<VecDeque<Arc<FakeTransport>>>,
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

fn server_config(credential: bool) -> McpServerConfig {
    let endpoint = HttpsEndpoint::try_from("https://mcp.example/rpc").unwrap();
    let now = Utc::now();
    let scope = CredentialScope::new(
        UserId::from(Uuid::from_u128(1)),
        AgentDid::try_from("did:web:local.soma".to_owned()).unwrap(),
        ActionId::try_from("mcp.invoke".to_owned()).unwrap(),
        CredentialProviderId::try_from("mcp".to_owned()).unwrap(),
        endpoint.clone(),
        now - TimeDelta::minutes(1),
        now + TimeDelta::days(1),
    )
    .unwrap();
    let mut config = McpServerConfig::new(
        McpServerId::try_from("alpha").unwrap(),
        McpTransportConfig::Http { endpoint },
    );
    if credential {
        config.credential = Some(CredentialReference::from_parts(Uuid::now_v7(), scope));
    }
    config.request_timeout = Duration::from_secs(1);
    config
}

fn transport(responses: Vec<Result<Value, McpTransportError>>) -> Arc<FakeTransport> {
    Arc::new(FakeTransport {
        capabilities: json!({"resources": {}, "prompts": {}}),
        resources: vec![json!({"uri": "doc://guide", "name": "Guide", "description": "A guide"})],
        prompts: vec![json!({"name": "summarize", "description": "Summarize text"})],
        responses: Mutex::new(responses.into()),
        calls: Mutex::new(Vec::new()),
    })
}

fn manager(transport: Arc<FakeTransport>, secrets: Option<Arc<FakeSecrets>>) -> McpManager {
    McpManager::new(
        Arc::new(FakeFactory {
            transports: Mutex::new(vec![transport].into()),
        }) as Arc<dyn McpTransportFactory>,
        secrets.map(|secrets| secrets as Arc<dyn CredentialSecretStore>),
    )
}

#[tokio::test]
async fn resource_and_prompt_reads_are_bounded_redacted_and_catalog_scoped() {
    let sentinel = "capability-sentinel";
    let transport = transport(vec![
        Ok(json!({
            "contents": [
                {"uri": "doc://guide", "mimeType": "text/plain", "text": format!("guide {sentinel}")},
                {"uri": "doc://guide", "mimeType": "application/octet-stream", "blob": "QUJD"}
            ]
        })),
        Ok(json!({
            "messages": [
                {"role": "user", "content": {"type": "text", "text": format!("sum {sentinel}")}}
            ]
        })),
    ]);
    let manager = manager(
        Arc::clone(&transport),
        Some(Arc::new(FakeSecrets {
            secret: sentinel.as_bytes().to_vec(),
        })),
    );
    manager.add_server(server_config(true)).unwrap();
    let id = McpServerId::try_from("alpha").unwrap();
    manager.connect(&id).await.unwrap();

    let resource = manager.read_resource(&id, "doc://guide").await.unwrap();
    assert_eq!(resource.server_id, id);
    assert_eq!(resource.uri, "doc://guide");
    assert!(!resource.truncated);
    assert_eq!(
        resource.items[0],
        McpResourceItem::Text {
            uri: "doc://guide".to_owned(),
            mime_type: Some("text/plain".to_owned()),
            text: "guide [redacted]".to_owned()
        }
    );
    assert_eq!(
        resource.items[1],
        McpResourceItem::Binary {
            uri: "doc://guide".to_owned(),
            mime_type: Some("application/octet-stream".to_owned()),
            bytes: 4
        }
    );
    assert!(!format!("{resource:?}").contains(sentinel));

    let prompt = manager
        .get_prompt(&id, "summarize", json!({"topic": "x"}))
        .await
        .unwrap();
    assert_eq!(prompt.server_id, id);
    assert_eq!(
        prompt.messages,
        vec![McpPromptMessage {
            role: "user".to_owned(),
            text: "sum [redacted]".to_owned()
        }]
    );

    let calls_before = transport.calls.lock().unwrap().len();
    assert!(matches!(
        manager.read_resource(&id, "doc://other").await,
        Err(McpError::UnknownCapability)
    ));
    assert!(matches!(
        manager.get_prompt(&id, "other", json!({})).await,
        Err(McpError::UnknownCapability)
    ));
    assert!(matches!(
        manager
            .get_prompt(&id, "summarize", json!(["not-object"]))
            .await,
        Err(McpError::InvalidArguments)
    ));
    assert_eq!(transport.calls.lock().unwrap().len(), calls_before);
    assert!(manager.server_catalog(&id).is_some());
}

#[tokio::test]
async fn servers_without_advertised_resources_or_prompts_expose_none() {
    let transport = Arc::new(FakeTransport {
        capabilities: json!({"tools": {}}),
        resources: Vec::new(),
        prompts: Vec::new(),
        responses: Mutex::new(VecDeque::new()),
        calls: Mutex::new(Vec::new()),
    });
    let manager = manager(Arc::clone(&transport), None);
    manager.add_server(server_config(false)).unwrap();
    let id = McpServerId::try_from("alpha").unwrap();
    manager.connect(&id).await.unwrap();
    assert!(matches!(
        manager.read_resource(&id, "doc://guide").await,
        Err(McpError::UnknownCapability)
    ));
    assert!(matches!(
        manager.get_prompt(&id, "summarize", json!({})).await,
        Err(McpError::UnknownCapability)
    ));
    assert!(!transport
        .calls
        .lock()
        .unwrap()
        .iter()
        .any(|method| method == "resources/read" || method == "prompts/get"));
}

#[tokio::test]
async fn oversized_and_malformed_capability_content_fails_closed() {
    let transport = transport(vec![
        Ok(json!({"contents": [{"uri": "doc://guide", "text": "x".repeat(40_000)}]})),
        Ok(json!({"bad": "no messages"})),
    ]);
    let manager = manager(Arc::clone(&transport), None);
    manager.add_server(server_config(false)).unwrap();
    let id = McpServerId::try_from("alpha").unwrap();
    manager.connect(&id).await.unwrap();

    let resource = manager.read_resource(&id, "doc://guide").await.unwrap();
    assert!(resource.truncated);
    match &resource.items[0] {
        McpResourceItem::Text { text, .. } => assert_eq!(text.len(), 32 * 1024),
        other => panic!("expected text resource, got {other:?}"),
    }

    let error = manager
        .get_prompt(&id, "summarize", json!({}))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        McpError::Transport(McpTransportError::Protocol)
    ));
    assert_eq!(manager.state(&id), Some(McpConnectionState::Failed));
    assert!(manager.server_catalog(&id).is_none());
}

#[test]
fn prompt_result_type_is_public() {
    let result = McpPromptResult {
        server_id: McpServerId::try_from("alpha").unwrap(),
        name: "summarize".to_owned(),
        messages: Vec::new(),
        truncated: false,
    };
    assert_eq!(result.server_id.as_str(), "alpha");
}
