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
    McpConnectionState, McpError, McpManager, McpServerConfig, McpServerId, McpTransport,
    McpTransportConfig, McpTransportError, McpTransportFactory,
};
use async_trait::async_trait;
use chrono::{TimeDelta, Utc};
use serde_json::{json, Value};
use uuid::Uuid;
use zeroize::Zeroizing;

fn digest(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

fn manifest(version: &str, skill_digest: &str, file_digest: &str) -> Value {
    json!({
        "name": "notes",
        "description": "Remote notes skill",
        "version": version,
        "digest": skill_digest,
        "files": [
            {"path": "guide.md", "digest": file_digest},
            {"path": "data/raw.txt"}
        ]
    })
}

fn loaded_skill(version: &str, skill_digest: &str, file_digest: &str, instructions: &str) -> Value {
    json!({
        "name": "notes",
        "version": version,
        "digest": skill_digest,
        "description": "Remote notes skill",
        "instructions": instructions,
        "files": [
            {"path": "guide.md", "digest": file_digest},
            {"path": "data/raw.txt"}
        ]
    })
}

struct FakeTransport {
    skills: Vec<Value>,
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
                "capabilities": {"skills": {}},
                "serverInfo": {"name": "skill-fake", "version": "1.0"}
            })),
            "skills/list" => Ok(json!({"skills": self.skills})),
            "skills/get" | "skills/read" => self
                .responses
                .lock()
                .unwrap()
                .pop_front()
                .expect("scripted skill reply"),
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

fn server_config(id: &str, credential: bool) -> McpServerConfig {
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
        McpServerId::try_from(id).unwrap(),
        McpTransportConfig::Http { endpoint },
    );
    if credential {
        config.credential = Some(CredentialReference::from_parts(Uuid::now_v7(), scope));
    }
    config.request_timeout = Duration::from_secs(1);
    config
}

fn build_manager(
    transports: Vec<Arc<FakeTransport>>,
    secrets: Option<Arc<FakeSecrets>>,
) -> McpManager {
    McpManager::new(
        Arc::new(FakeFactory {
            transports: Mutex::new(transports.into()),
        }) as Arc<dyn McpTransportFactory>,
        secrets.map(|secrets| secrets as Arc<dyn CredentialSecretStore>),
    )
}

fn transport(
    skills: Vec<Value>,
    responses: Vec<Result<Value, McpTransportError>>,
) -> Arc<FakeTransport> {
    Arc::new(FakeTransport {
        skills,
        responses: Mutex::new(responses.into()),
        calls: Mutex::new(Vec::new()),
    })
}

#[tokio::test]
async fn remote_skill_loads_on_demand_and_rejects_unlisted_paths_without_a_call() {
    let sentinel = "skill-sentinel";
    let skill_digest = digest('a');
    let file_digest = digest('b');
    let transport = transport(
        vec![manifest("1", &skill_digest, &file_digest)],
        vec![
            Ok(loaded_skill(
                "1",
                &skill_digest,
                &file_digest,
                &format!("Follow {sentinel} carefully"),
            )),
            Ok(json!({
                "path": "guide.md",
                "digest": file_digest,
                "text": format!("file {sentinel}")
            })),
        ],
    );
    let manager = build_manager(
        vec![Arc::clone(&transport)],
        Some(Arc::new(FakeSecrets {
            secret: sentinel.as_bytes().to_vec(),
        })),
    );
    manager.add_server(server_config("alpha", true)).unwrap();
    let id = McpServerId::try_from("alpha").unwrap();
    manager.connect(&id).await.unwrap();
    let catalog = manager.server_catalog(&id).unwrap();
    assert!(catalog.capabilities.iter().any(|capability| capability.kind
        == agent_core::mcp::McpCapabilityKind::Skill
        && capability.name == "notes"));

    let loaded = manager.load_remote_skill(&id, "notes").await.unwrap();
    assert_eq!(loaded.skill.version, "1");
    assert_eq!(loaded.skill.files.len(), 2);
    assert_eq!(loaded.instructions, "Follow [redacted] carefully");
    let calls_after_load = transport.calls.lock().unwrap().len();
    manager.load_remote_skill(&id, "notes").await.unwrap();
    assert_eq!(transport.calls.lock().unwrap().len(), calls_after_load);

    let file = manager
        .read_remote_skill_file(&id, "notes", "guide.md")
        .await
        .unwrap();
    assert_eq!(file.text, "file [redacted]");
    assert_eq!(file.digest.as_deref(), Some(file_digest.as_str()));
    let calls = transport.calls.lock().unwrap().clone();
    assert_eq!(
        calls
            .iter()
            .filter(|method| *method == "skills/read")
            .count(),
        1
    );

    assert!(matches!(
        manager
            .read_remote_skill_file(&id, "notes", "secret.txt")
            .await,
        Err(McpError::UnlistedSkillFile)
    ));
    assert_eq!(
        transport
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|method| *method == "skills/read")
            .count(),
        1
    );
    assert!(!format!("{loaded:?}").contains(sentinel));
    assert!(!format!("{file:?}").contains(sentinel));
}

#[tokio::test]
async fn servers_do_not_share_remote_skill_content() {
    let first = transport(
        vec![manifest("1", &digest('a'), &digest('b'))],
        vec![Ok(loaded_skill(
            "1",
            &digest('a'),
            &digest('b'),
            "alpha instructions",
        ))],
    );
    let second = transport(
        vec![manifest("1", &digest('c'), &digest('d'))],
        vec![Ok(loaded_skill(
            "1",
            &digest('c'),
            &digest('d'),
            "beta instructions",
        ))],
    );
    let manager = build_manager(vec![Arc::clone(&first), Arc::clone(&second)], None);
    manager.add_server(server_config("alpha", false)).unwrap();
    manager.add_server(server_config("beta", false)).unwrap();
    let alpha = McpServerId::try_from("alpha").unwrap();
    let beta = McpServerId::try_from("beta").unwrap();
    manager.connect(&alpha).await.unwrap();
    manager.connect(&beta).await.unwrap();
    assert_eq!(
        manager
            .load_remote_skill(&alpha, "notes")
            .await
            .unwrap()
            .instructions,
        "alpha instructions"
    );
    assert_eq!(
        manager
            .load_remote_skill(&beta, "notes")
            .await
            .unwrap()
            .instructions,
        "beta instructions"
    );
    assert_eq!(
        first
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|method| *method == "skills/get")
            .count(),
        1
    );
    assert_eq!(
        second
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|method| *method == "skills/get")
            .count(),
        1
    );
}

#[tokio::test]
async fn changed_version_invalidates_cache_and_mismatched_source_fails_closed() {
    let first = transport(
        vec![manifest("1", &digest('a'), &digest('b'))],
        vec![Ok(loaded_skill(
            "1",
            &digest('a'),
            &digest('b'),
            "v1 instructions",
        ))],
    );
    let second = transport(
        vec![manifest("2", &digest('c'), &digest('d'))],
        vec![Ok(loaded_skill(
            "2",
            &digest('c'),
            &digest('d'),
            "v2 instructions",
        ))],
    );
    let manager = build_manager(vec![Arc::clone(&first), Arc::clone(&second)], None);
    manager.add_server(server_config("alpha", false)).unwrap();
    let id = McpServerId::try_from("alpha").unwrap();
    manager.connect(&id).await.unwrap();
    assert_eq!(
        manager
            .load_remote_skill(&id, "notes")
            .await
            .unwrap()
            .instructions,
        "v1 instructions"
    );
    manager.reconnect(&id).await.unwrap();
    let loaded = manager.load_remote_skill(&id, "notes").await.unwrap();
    assert_eq!(loaded.instructions, "v2 instructions");
    assert_eq!(loaded.skill.version, "2");

    // A server whose loaded content no longer matches its advertised manifest fails closed.
    let lying = transport(
        vec![manifest("2", &digest('c'), &digest('d'))],
        vec![Ok(loaded_skill(
            "1",
            &digest('a'),
            &digest('b'),
            "stale instructions",
        ))],
    );
    let manager = build_manager(vec![Arc::clone(&lying)], None);
    manager.add_server(server_config("alpha", false)).unwrap();
    manager.connect(&id).await.unwrap();
    assert!(matches!(
        manager.load_remote_skill(&id, "notes").await,
        Err(McpError::SourceChanged)
    ));
    assert_eq!(manager.state(&id), Some(McpConnectionState::Failed));
    assert!(manager.server_catalog(&id).is_none());
}

#[tokio::test]
async fn file_digest_mismatch_fails_closed() {
    let skill_digest = digest('a');
    let file_digest = digest('b');
    let transport = transport(
        vec![manifest("1", &skill_digest, &file_digest)],
        vec![
            Ok(loaded_skill(
                "1",
                &skill_digest,
                &file_digest,
                "instructions",
            )),
            Ok(json!({
                "path": "guide.md",
                "digest": digest('c'),
                "text": "tampered"
            })),
        ],
    );
    let manager = build_manager(vec![Arc::clone(&transport)], None);
    manager.add_server(server_config("alpha", false)).unwrap();
    let id = McpServerId::try_from("alpha").unwrap();
    manager.connect(&id).await.unwrap();
    assert!(matches!(
        manager
            .read_remote_skill_file(&id, "notes", "guide.md")
            .await,
        Err(McpError::DigestMismatch)
    ));
    assert_eq!(manager.state(&id), Some(McpConnectionState::Failed));
    assert!(manager.server_catalog(&id).is_none());
}
