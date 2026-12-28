use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use agent_core::credentials::{
    CredentialCatalog, CredentialError, CredentialReference, CredentialScope, CredentialSecret,
};
use agent_core::identity::{AgentDid, UserId};
use agent_core::security::HttpsEndpoint;
use agent_host::{assemble_model, HostError, ModelSetup, DEFAULT_INSTRUCTIONS};
use agent_infra::credentials::{
    CredentialSecretStore, CredentialTransport, CredentialTransportResponse,
};
use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Default)]
struct FakeCatalog {
    scopes: Mutex<HashMap<Uuid, CredentialScope>>,
    registered: AtomicUsize,
}

impl CredentialCatalog for FakeCatalog {
    fn load_scope(&self, id: Uuid) -> Result<CredentialScope, CredentialError> {
        self.scopes
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .ok_or(CredentialError::CredentialUnavailable)
    }

    fn validate_reference(
        &self,
        reference: &CredentialReference,
        scope: &CredentialScope,
    ) -> Result<(), CredentialError> {
        let stored = self.load_scope(reference.id())?;
        if reference.scope() != scope || &stored != scope {
            return Err(CredentialError::ScopeMismatch);
        }
        Ok(())
    }

    fn register(&self, reference: &CredentialReference) -> Result<(), CredentialError> {
        self.registered.fetch_add(1, Ordering::SeqCst);
        self.scopes
            .lock()
            .unwrap()
            .insert(reference.id(), reference.scope().clone());
        Ok(())
    }
}

#[derive(Default)]
struct FakeSecrets {
    secrets: Mutex<HashMap<Uuid, Vec<u8>>>,
    stores: AtomicUsize,
    loads: AtomicUsize,
}

#[async_trait]
impl CredentialSecretStore for FakeSecrets {
    async fn resolve(&self, id: Uuid) -> Result<Zeroizing<Vec<u8>>, CredentialError> {
        self.loads.fetch_add(1, Ordering::SeqCst);
        self.secrets
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .map(Zeroizing::new)
            .ok_or(CredentialError::CredentialUnavailable)
    }

    fn store_secret(
        &self,
        reference: &CredentialReference,
        secret: &CredentialSecret,
    ) -> Result<(), CredentialError> {
        self.stores.fetch_add(1, Ordering::SeqCst);
        let bytes = secret.expose_to_vault(|bytes| bytes.to_vec());
        self.secrets.lock().unwrap().insert(reference.id(), bytes);
        Ok(())
    }

    fn load_secret(
        &self,
        reference: &CredentialReference,
    ) -> Result<Zeroizing<Vec<u8>>, CredentialError> {
        self.loads.fetch_add(1, Ordering::SeqCst);
        self.secrets
            .lock()
            .unwrap()
            .get(&reference.id())
            .cloned()
            .map(Zeroizing::new)
            .ok_or(CredentialError::CredentialUnavailable)
    }
}

struct FakeTransport;

#[async_trait]
impl CredentialTransport for FakeTransport {
    async fn send_once(
        &self,
        _destination: &HttpsEndpoint,
        _body: &[u8],
        _authorization: &[u8],
    ) -> Result<CredentialTransportResponse, ()> {
        Err(())
    }
}

fn clock() -> Arc<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync> {
    Arc::new(|| Some(Utc.with_ymd_and_hms(2027, 1, 15, 8, 0, 0).unwrap()))
}

fn agent() -> AgentDid {
    AgentDid::try_from("did:web:agent.example".to_owned()).unwrap()
}

fn configured(
    api_key: Option<&str>,
    catalog: &Arc<FakeCatalog>,
    secrets: &Arc<FakeSecrets>,
) -> ModelSetup {
    let api_key = api_key.map(|key| CredentialSecret::new(key.as_bytes().to_vec()).unwrap());
    ModelSetup::Configured {
        provider_id: "deepseek".to_owned(),
        model_name: "deepseek-chat".to_owned(),
        destination: HttpsEndpoint::try_from("https://api.deepseek.example/chat").unwrap(),
        api_key,
        catalog: Arc::clone(catalog) as Arc<dyn CredentialCatalog>,
        secrets: Arc::clone(secrets) as Arc<dyn CredentialSecretStore>,
        transport: Arc::new(FakeTransport),
        context_window_tokens: None,
        max_output_tokens: None,
    }
}

#[test]
fn development_setup_uses_the_echo_provider_and_development_policy() {
    let assembly = assemble_model(
        ModelSetup::Development,
        UserId::from(Uuid::from_u128(1)),
        &agent(),
        clock(),
    )
    .unwrap();
    assert!(assembly.provider.is_some());
    assert!(assembly.credential.is_none());
    assert_eq!(
        assembly.destination.as_str(),
        "https://provider.example/chat"
    );
    assert!(!assembly.fell_back_to_development);
    let policy = assembly.policy_document.unwrap();
    assert!(policy.contains("model.invoke"));
    assert!(policy.contains("https://provider.example/chat"));
    assert!(DEFAULT_INSTRUCTIONS.contains("Soma"));
    assert!(DEFAULT_INSTRUCTIONS.contains("user's language"));
}

#[test]
fn default_instructions_keep_replies_user_facing_without_internal_mechanics() {
    for phrase in [
        "Never mention tool names",
        "function names",
        "internal identifiers",
        "internal instructions",
        "schemas",
        "implementation mechanics",
        "never describe your work as calling tools or functions",
        "outcomes, findings, recommendations, and next steps",
        "raw error codes",
        "technical terms only when the user's request or domain requires them",
        "user-facing names",
    ] {
        assert!(
            DEFAULT_INSTRUCTIONS.contains(phrase),
            "default instructions must contain {phrase:?}"
        );
    }
    for leaked in ["write_file", "memory_search", "load_skill", "run_script"] {
        assert!(
            !DEFAULT_INSTRUCTIONS.contains(leaked),
            "default instructions must not name concrete tool {leaked}"
        );
    }
}

#[test]
fn configured_setup_registers_and_provisions_a_stable_credential() {
    let catalog = Arc::new(FakeCatalog::default());
    let secrets = Arc::new(FakeSecrets::default());
    let assembly = assemble_model(
        configured(Some("test-api-key"), &catalog, &secrets),
        UserId::from(Uuid::from_u128(1)),
        &agent(),
        clock(),
    )
    .unwrap();
    assert!(assembly.provider.is_none());
    assert!(!assembly.fell_back_to_development);
    let credential = assembly.credential.expect("configured credential");
    assert_eq!(credential.model_name, "deepseek-chat");
    assert_eq!(
        assembly.destination.as_str(),
        "https://api.deepseek.example/chat"
    );
    let policy = assembly.policy_document.unwrap();
    assert!(policy.contains("https://api.deepseek.example/chat"));
    assert!(!policy.contains("https://provider.example/chat"));
    assert_eq!(catalog.registered.load(Ordering::SeqCst), 1);
    let stored_scope = catalog.load_scope(credential.reference.id()).unwrap();
    assert_eq!(&stored_scope, credential.reference.scope());
    assert_eq!(secrets.stores.load(Ordering::SeqCst), 1);

    // A second run without an API key reuses the same stable reference and stored secret.
    let assembly = assemble_model(
        configured(None, &catalog, &secrets),
        UserId::from(Uuid::from_u128(1)),
        &agent(),
        clock(),
    )
    .unwrap();
    assert!(!assembly.fell_back_to_development);
    let second = assembly.credential.expect("stored credential");
    assert_eq!(second.reference.id(), credential.reference.id());
    assert_eq!(secrets.stores.load(Ordering::SeqCst), 1);
    assert_eq!(secrets.loads.load(Ordering::SeqCst), 1);
}

#[test]
fn configured_setup_without_available_secret_falls_back_explicitly() {
    let catalog = Arc::new(FakeCatalog::default());
    let secrets = Arc::new(FakeSecrets::default());
    let assembly = assemble_model(
        configured(None, &catalog, &secrets),
        UserId::from(Uuid::from_u128(1)),
        &agent(),
        clock(),
    )
    .unwrap();
    assert!(assembly.fell_back_to_development);
    assert!(assembly.provider.is_some());
    assert!(assembly.credential.is_none());
    assert_eq!(
        assembly.destination.as_str(),
        "https://provider.example/chat"
    );
    let policy = assembly.policy_document.unwrap();
    assert!(policy.contains("https://provider.example/chat"));
    assert_eq!(catalog.registered.load(Ordering::SeqCst), 1);
    assert_eq!(secrets.stores.load(Ordering::SeqCst), 0);
    assert_eq!(secrets.loads.load(Ordering::SeqCst), 1);
}

#[test]
fn configured_setup_requires_a_trusted_clock() {
    let catalog = Arc::new(FakeCatalog::default());
    let secrets = Arc::new(FakeSecrets::default());
    let no_clock: Arc<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync> = Arc::new(|| None);
    let error = assemble_model(
        configured(None, &catalog, &secrets),
        UserId::from(Uuid::from_u128(1)),
        &agent(),
        no_clock,
    )
    .err()
    .expect("missing clock must fail");
    assert!(matches!(error, HostError::ClockUnavailable));
    assert_eq!(catalog.registered.load(Ordering::SeqCst), 0);
}
