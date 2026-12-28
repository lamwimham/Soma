use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use agent_core::credentials::{
    CredentialCatalog, CredentialError, CredentialProxy, CredentialReference, CredentialResponse,
    CredentialSecret,
};
use agent_core::security::grants::{GrantAccess, GrantError, GrantId, GrantStore};
use agent_core::security::policy::PolicyEvaluation;
use agent_core::security::{ActionDestination, HttpsEndpoint, PreparedAction};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use zeroize::Zeroizing;

#[async_trait]
pub trait CredentialSecretStore: Send + Sync {
    async fn resolve(&self, id: uuid::Uuid) -> Result<Zeroizing<Vec<u8>>, CredentialError>;

    /// 可选：写入新派生的密钥（仅平台组合根调用；默认不可用）。
    fn store_secret(
        &self,
        reference: &CredentialReference,
        secret: &CredentialSecret,
    ) -> Result<(), CredentialError> {
        let _ = (reference, secret);
        Err(CredentialError::CredentialUnavailable)
    }

    /// 可选：检查已持久化密钥是否可用（默认视为不可用）。
    fn load_secret(
        &self,
        reference: &CredentialReference,
    ) -> Result<Zeroizing<Vec<u8>>, CredentialError> {
        let _ = reference;
        Err(CredentialError::CredentialUnavailable)
    }
}

pub struct CredentialTransportResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

impl CredentialTransportResponse {
    pub fn new(status: u16, body: Vec<u8>) -> Self {
        Self { status, body }
    }
}

#[async_trait]
pub trait CredentialTransport: Send + Sync {
    /// 一次请求只连接授权端点，适配器必须关闭自动重定向。
    async fn send_once(
        &self,
        destination: &agent_core::security::HttpsEndpoint,
        body: &[u8],
        authorization: &[u8],
    ) -> Result<CredentialTransportResponse, ()>;

    /// 流式发送；仅成功响应通过回调交付原始字节。
    ///
    /// 返回的响应在成功时 body 为空；失败时可携带未脱敏的错误正文，由凭据边界脱敏后再分类。
    /// 回调返回 `true` 表示继续读取，返回 `false` 表示停止读取并丢弃后续响应字节。
    /// 默认实现退化为一次完整响应；适配器可在成功响应上逐块交付。回调只应收到
    /// 已由凭据边界脱敏后的数据。
    async fn send_stream(
        &self,
        destination: &HttpsEndpoint,
        body: &[u8],
        authorization: &[u8],
        on_chunk: &(dyn for<'a> Fn(&'a [u8]) -> bool + Send + Sync),
    ) -> Result<CredentialTransportResponse, ()> {
        let response = self.send_once(destination, body, authorization).await?;
        if (200..=299).contains(&response.status) {
            let _ = on_chunk(&response.body);
        }
        Ok(response)
    }
}

// M2 会在宿主组合根注入系统密钥库和真实传输，M1 不向工作流公开秘密读取适配器。
#[allow(dead_code)]
pub struct HostCredentialBoundary {
    catalog: Arc<dyn CredentialCatalog>,
    vault: Arc<dyn CredentialSecretStore>,
    transport: Arc<dyn CredentialTransport>,
    clock: Arc<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync>,
}

impl HostCredentialBoundary {
    pub fn new(
        catalog: Arc<dyn CredentialCatalog>,
        vault: Arc<dyn CredentialSecretStore>,
        transport: Arc<dyn CredentialTransport>,
        clock: Arc<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync>,
    ) -> Self {
        Self {
            catalog,
            vault,
            transport,
            clock,
        }
    }
}

struct PreparedOutbound {
    body: Vec<u8>,
    destination: HttpsEndpoint,
    secret: Zeroizing<Vec<u8>>,
    authorization: Zeroizing<Vec<u8>>,
}

impl HostCredentialBoundary {
    async fn prepare_authorized(
        &self,
        grants: &dyn GrantStore,
        grant: GrantId,
        action: &PreparedAction,
        policy: &PolicyEvaluation,
        credential: &CredentialReference,
    ) -> Result<PreparedOutbound, CredentialError> {
        let now = (self.clock)().ok_or(CredentialError::ClockUnavailable)?;
        let scope = credential.scope();
        if !scope.matches_action(action) {
            return Err(CredentialError::ScopeMismatch);
        }
        if now < scope.valid_from() || now >= scope.expires_at() {
            return Err(CredentialError::Expired);
        }
        let body = action_payload(action, credential.id())?;
        let destination = match &action.facts().target.destination {
            ActionDestination::Https(destination) => destination.clone(),
            ActionDestination::Local => return Err(CredentialError::ScopeMismatch),
        };

        let access = GrantAccess::new(action, policy).map_err(|_| CredentialError::AccessDenied)?;
        grants.consume(grant, &access).map_err(map_grant_error)?;

        self.catalog.validate_reference(credential, scope)?;
        let secret = self.vault.resolve(credential.id()).await?;
        // 系统密钥库读取可能等待，发送前再次确认凭证未撤销且仍在有效期内。
        let now = (self.clock)().ok_or(CredentialError::ClockUnavailable)?;
        if now < scope.valid_from() || now >= scope.expires_at() {
            return Err(CredentialError::Expired);
        }
        self.catalog.validate_reference(credential, scope)?;
        let mut authorization = Zeroizing::new(b"Bearer ".to_vec());
        authorization.extend_from_slice(secret.as_slice());
        Ok(PreparedOutbound {
            body,
            destination,
            secret,
            authorization,
        })
    }
}

#[async_trait]
impl CredentialProxy for HostCredentialBoundary {
    async fn execute_authorized(
        &self,
        grants: &dyn GrantStore,
        grant: GrantId,
        action: &PreparedAction,
        policy: &PolicyEvaluation,
        credential: &CredentialReference,
    ) -> Result<CredentialResponse, CredentialError> {
        let outbound = self
            .prepare_authorized(grants, grant, action, policy, credential)
            .await?;
        let response = self
            .transport
            .send_once(
                &outbound.destination,
                &outbound.body,
                outbound.authorization.as_slice(),
            )
            .await
            .map_err(|_| CredentialError::OutboundUnavailable)?;
        if (300..400).contains(&response.status) {
            return Err(CredentialError::RedirectDenied);
        }

        let mut response_body = response.body;
        redact(&mut response_body, outbound.secret.as_slice());
        redact(&mut response_body, outbound.authorization.as_slice());
        Ok(CredentialResponse::from_outbound(
            response.status,
            response_body,
        ))
    }

    async fn execute_authorized_stream(
        &self,
        grants: &dyn GrantStore,
        grant: GrantId,
        action: &PreparedAction,
        policy: &PolicyEvaluation,
        credential: &CredentialReference,
        on_chunk: &(dyn for<'a> Fn(&'a [u8]) -> bool + Send + Sync),
    ) -> Result<CredentialResponse, CredentialError> {
        let outbound = self
            .prepare_authorized(grants, grant, action, policy, credential)
            .await?;
        let redactor = Mutex::new(StreamRedactor::new(&outbound.secret));
        let stopped = AtomicBool::new(false);
        let response = self
            .transport
            .send_stream(
                &outbound.destination,
                &outbound.body,
                outbound.authorization.as_slice(),
                &|chunk| {
                    if stopped.load(Ordering::Relaxed) {
                        return false;
                    }
                    let mut redactor = redactor
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let keep_going = redactor.push(chunk, on_chunk);
                    if !keep_going {
                        stopped.store(true, Ordering::Relaxed);
                    }
                    keep_going
                },
            )
            .await
            .map_err(|_| CredentialError::OutboundUnavailable)?;
        if (300..400).contains(&response.status) {
            return Err(CredentialError::RedirectDenied);
        }
        if (200..=299).contains(&response.status) {
            if !stopped.load(Ordering::Relaxed) {
                redactor
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .finish(on_chunk);
            }
            return Ok(CredentialResponse::from_outbound(
                response.status,
                Vec::new(),
            ));
        }
        let mut error_body = response.body;
        redact(&mut error_body, outbound.secret.as_slice());
        redact(&mut error_body, outbound.authorization.as_slice());
        Ok(CredentialResponse::from_outbound(
            response.status,
            error_body,
        ))
    }
}

/// 按字节流脱敏密钥，并保留一个短尾以识别跨网络分片出现的密钥。
struct StreamRedactor {
    pending: Vec<u8>,
    pattern: Zeroizing<Vec<u8>>,
}

impl StreamRedactor {
    fn new(pattern: &[u8]) -> Self {
        Self {
            pending: Vec::new(),
            pattern: Zeroizing::new(pattern.to_vec()),
        }
    }

    fn push(
        &mut self,
        chunk: &[u8],
        on_chunk: &(dyn for<'a> Fn(&'a [u8]) -> bool + Send + Sync),
    ) -> bool {
        if self.pattern.is_empty() {
            return on_chunk(chunk);
        }
        self.pending.extend_from_slice(chunk);
        while let Some(offset) = self
            .pending
            .windows(self.pattern.len())
            .position(|candidate| candidate == self.pattern.as_slice())
        {
            if offset > 0 && !on_chunk(&self.pending[..offset]) {
                return false;
            }
            if !on_chunk(b"[REDACTED]") {
                return false;
            }
            self.pending.drain(..offset + self.pattern.len());
        }
        let keep = self.pattern.len().saturating_sub(1);
        if self.pending.len() > keep {
            let emit_len = self.pending.len() - keep;
            if !on_chunk(&self.pending[..emit_len]) {
                return false;
            }
            self.pending.drain(..emit_len);
        }
        true
    }

    fn finish(&mut self, on_chunk: &(dyn for<'a> Fn(&'a [u8]) -> bool + Send + Sync)) -> bool {
        if !self.pending.is_empty() {
            let keep_going = on_chunk(&self.pending);
            self.pending.clear();
            return keep_going;
        }
        true
    }
}

fn redact(value: &mut Vec<u8>, secret: &[u8]) {
    if secret.is_empty() {
        return;
    }

    let mut redacted = Vec::with_capacity(value.len());
    let mut remaining = value.as_slice();
    while let Some(offset) = remaining
        .windows(secret.len())
        .position(|candidate| candidate == secret)
    {
        redacted.extend_from_slice(&remaining[..offset]);
        redacted.extend_from_slice(b"[REDACTED]");
        remaining = &remaining[offset + secret.len()..];
    }
    redacted.extend_from_slice(remaining);
    value.fill(0);
    *value = redacted;
}

fn map_grant_error(error: GrantError) -> CredentialError {
    match error {
        GrantError::StalePolicy
        | GrantError::ScopeMismatch
        | GrantError::GrantNotFound
        | GrantError::Expired
        | GrantError::Revoked
        | GrantError::Exhausted
        | GrantError::AlreadyIssued => CredentialError::AccessDenied,
        GrantError::ClockUnavailable => CredentialError::ClockUnavailable,
        GrantError::StorageUnavailable => CredentialError::AuthorizationUnavailable,
    }
}

fn action_payload(
    action: &PreparedAction,
    credential_id: uuid::Uuid,
) -> Result<Vec<u8>, CredentialError> {
    let parameters = action.parameters();
    let reference = parameters
        .get("credential_reference")
        .and_then(serde_json::Value::as_str)
        .ok_or(CredentialError::ScopeMismatch)?;
    if reference != credential_id.to_string() {
        return Err(CredentialError::ScopeMismatch);
    }
    let payload = parameters
        .get("payload")
        .ok_or(CredentialError::EncodingFailed)?;
    serde_json::to_vec(payload).map_err(|_| CredentialError::EncodingFailed)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::num::NonZeroU64;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
    use std::sync::Mutex;

    use super::*;
    use crate::grants::SqliteGrantStore;
    use agent_core::credentials::{
        CredentialProviderId, CredentialScope, CredentialSecret, CredentialVault,
    };
    use agent_core::identity::AgentDid;
    use agent_core::security::approval::{
        ApprovalChallenge, ApprovalVerifier, VerificationFailure,
    };
    use agent_core::security::grants::{GrantIssuance, GrantStore};
    use agent_core::security::policy::{LocalPolicy, SubjectTrust};
    use agent_core::security::{
        ActionContext, ActionFacts, ActionId, ActionResource, ActionTarget, DataScope,
        HttpsEndpoint, PreparedAction,
    };
    use async_trait::async_trait;
    use chrono::TimeDelta;
    use serde_json::{json, Value};
    use uuid::Uuid;
    use zeroize::Zeroizing;

    const NOW: i64 = 1_800_000_000;
    const REVISION: u64 = 7;
    const OWNER: Uuid = Uuid::from_u128(1);
    const DEVICE: Uuid = Uuid::from_u128(2);
    const TASK: Uuid = Uuid::from_u128(3);
    const REQUEST: Uuid = Uuid::from_u128(4);
    const ATTEMPT: Uuid = Uuid::from_u128(5);
    const SENTINEL: &[u8] = b"sk-test-only-never-log";

    struct Database(PathBuf);

    impl Database {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("soma-credentials-{}", Uuid::new_v4()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn database_path(&self) -> PathBuf {
            self.0.join("grants.sqlite")
        }
    }

    impl Drop for Database {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Clone)]
    struct FakeVault(Arc<FakeVaultState>);

    struct FakeVaultState {
        records: Mutex<HashMap<Uuid, VaultRecord>>,
        validations: AtomicUsize,
        resolutions: AtomicUsize,
        catalog_unavailable: Mutex<bool>,
        secret_store_unavailable: Mutex<bool>,
    }

    struct VaultRecord {
        scope: CredentialScope,
        secret: Zeroizing<Vec<u8>>,
        revoked: bool,
    }

    impl FakeVault {
        fn new() -> Self {
            Self(Arc::new(FakeVaultState {
                records: Mutex::new(HashMap::new()),
                validations: AtomicUsize::new(0),
                resolutions: AtomicUsize::new(0),
                catalog_unavailable: Mutex::new(false),
                secret_store_unavailable: Mutex::new(false),
            }))
        }

        fn resolution_count(&self) -> usize {
            self.0.resolutions.load(Ordering::Relaxed)
        }

        fn validation_count(&self) -> usize {
            self.0.validations.load(Ordering::Relaxed)
        }

        fn set_secret_store_unavailable(&self) {
            *self.0.secret_store_unavailable.lock().unwrap() = true;
        }

        fn insert_record(&self, id: Uuid, scope: CredentialScope, secret: CredentialSecret) {
            let secret = secret.expose_to_vault(|bytes| Zeroizing::new(bytes.to_vec()));
            self.0.records.lock().unwrap().insert(
                id,
                VaultRecord {
                    scope: scope.clone(),
                    secret,
                    revoked: false,
                },
            );
        }

        fn remove(&self, reference: &CredentialReference) {
            self.0.records.lock().unwrap().remove(&reference.id());
        }
    }

    impl CredentialVault for FakeVault {
        fn store_record(
            &self,
            id: Uuid,
            scope: CredentialScope,
            secret: CredentialSecret,
        ) -> Result<(), CredentialError> {
            self.insert_record(id, scope, secret);
            Ok(())
        }

        fn replace_record(
            &self,
            old_id: Uuid,
            new_id: Uuid,
            scope: CredentialScope,
            secret: CredentialSecret,
        ) -> Result<(), CredentialError> {
            let mut records = self.0.records.lock().unwrap();
            let old_record = records
                .get_mut(&old_id)
                .ok_or(CredentialError::CredentialUnavailable)?;
            if old_record.revoked {
                return Err(CredentialError::Revoked);
            }
            old_record.revoked = true;
            let secret = secret.expose_to_vault(|bytes| Zeroizing::new(bytes.to_vec()));
            records.insert(
                new_id,
                VaultRecord {
                    scope: scope.clone(),
                    secret,
                    revoked: false,
                },
            );
            Ok(())
        }

        fn revoke_record(&self, id: Uuid) -> Result<(), CredentialError> {
            let mut records = self.0.records.lock().unwrap();
            let record = records
                .get_mut(&id)
                .ok_or(CredentialError::CredentialUnavailable)?;
            record.revoked = true;
            Ok(())
        }
    }

    impl CredentialCatalog for FakeVault {
        fn load_scope(&self, id: Uuid) -> Result<CredentialScope, CredentialError> {
            if *self.0.catalog_unavailable.lock().unwrap() {
                return Err(CredentialError::CredentialUnavailable);
            }
            let records = self.0.records.lock().unwrap();
            let record = records
                .get(&id)
                .ok_or(CredentialError::CredentialUnavailable)?;
            if record.revoked {
                return Err(CredentialError::Revoked);
            }
            Ok(record.scope.clone())
        }

        fn validate_reference(
            &self,
            reference: &CredentialReference,
            scope: &CredentialScope,
        ) -> Result<(), CredentialError> {
            self.0.validations.fetch_add(1, Ordering::Relaxed);
            if *self.0.catalog_unavailable.lock().unwrap() {
                return Err(CredentialError::CredentialUnavailable);
            }
            let records = self.0.records.lock().unwrap();
            let record = records
                .get(&reference.id())
                .ok_or(CredentialError::CredentialUnavailable)?;
            if record.revoked {
                return Err(CredentialError::Revoked);
            }
            if record.scope != *scope || record.scope != *reference.scope() {
                return Err(CredentialError::ScopeMismatch);
            }
            Ok(())
        }
    }

    #[async_trait]
    impl CredentialSecretStore for FakeVault {
        async fn resolve(&self, id: Uuid) -> Result<Zeroizing<Vec<u8>>, CredentialError> {
            self.0.resolutions.fetch_add(1, Ordering::Relaxed);
            if *self.0.secret_store_unavailable.lock().unwrap() {
                return Err(CredentialError::CredentialUnavailable);
            }
            let records = self.0.records.lock().unwrap();
            let record = records
                .get(&id)
                .ok_or(CredentialError::CredentialUnavailable)?;
            if record.revoked {
                return Err(CredentialError::Revoked);
            }
            Ok(Zeroizing::new(record.secret.to_vec()))
        }
    }

    #[derive(Clone)]
    struct RecordingTransport(Arc<TransportState>);

    struct TransportState {
        calls: AtomicUsize,
        requests: Mutex<Vec<RecordedRequest>>,
        response_status: Mutex<u16>,
        response_body: Mutex<Vec<u8>>,
        stream_chunks: Mutex<Option<Vec<Vec<u8>>>>,
    }

    struct RecordedRequest {
        destination: String,
        body: Vec<u8>,
        authorization: Vec<u8>,
    }

    impl RecordingTransport {
        fn new() -> Self {
            Self(Arc::new(TransportState {
                calls: AtomicUsize::new(0),
                requests: Mutex::new(Vec::new()),
                response_status: Mutex::new(200),
                response_body: Mutex::new(b"ok".to_vec()),
                stream_chunks: Mutex::new(None),
            }))
        }

        fn set_response(&self, status: u16, body: Vec<u8>) {
            *self.0.response_status.lock().unwrap() = status;
            *self.0.response_body.lock().unwrap() = body;
            *self.0.stream_chunks.lock().unwrap() = None;
        }

        fn set_stream_chunks(&self, chunks: Vec<Vec<u8>>) {
            *self.0.stream_chunks.lock().unwrap() = Some(chunks);
        }

        fn calls(&self) -> usize {
            self.0.calls.load(Ordering::Relaxed)
        }
    }

    #[async_trait]
    impl CredentialTransport for RecordingTransport {
        async fn send_once(
            &self,
            destination: &HttpsEndpoint,
            body: &[u8],
            authorization: &[u8],
        ) -> Result<CredentialTransportResponse, ()> {
            self.0.calls.fetch_add(1, Ordering::Relaxed);
            self.0.requests.lock().unwrap().push(RecordedRequest {
                destination: destination.as_str().to_owned(),
                body: body.to_vec(),
                authorization: authorization.to_vec(),
            });
            Ok(CredentialTransportResponse {
                status: *self.0.response_status.lock().unwrap(),
                body: self.0.response_body.lock().unwrap().clone(),
            })
        }

        async fn send_stream(
            &self,
            destination: &HttpsEndpoint,
            body: &[u8],
            authorization: &[u8],
            on_chunk: &(dyn for<'a> Fn(&'a [u8]) -> bool + Send + Sync),
        ) -> Result<CredentialTransportResponse, ()> {
            self.0.calls.fetch_add(1, Ordering::Relaxed);
            self.0.requests.lock().unwrap().push(RecordedRequest {
                destination: destination.as_str().to_owned(),
                body: body.to_vec(),
                authorization: authorization.to_vec(),
            });
            let status = *self.0.response_status.lock().unwrap();
            if (200..=299).contains(&status) {
                let chunks = self.0.stream_chunks.lock().unwrap().clone();
                match chunks {
                    Some(chunks) => {
                        for chunk in chunks {
                            if !on_chunk(&chunk) {
                                break;
                            }
                        }
                    }
                    None => {
                        let body = self.0.response_body.lock().unwrap().clone();
                        let _ = on_chunk(&body);
                    }
                }
                return Ok(CredentialTransportResponse::new(status, Vec::new()));
            }
            Ok(CredentialTransportResponse::new(
                status,
                self.0.response_body.lock().unwrap().clone(),
            ))
        }
    }

    type TestGrantStore = SqliteGrantStore<Box<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync>>;

    struct TestSystem {
        _database: Database,
        clock: Arc<AtomicI64>,
        grants: TestGrantStore,
        vault: FakeVault,
        transport: RecordingTransport,
        boundary: HostCredentialBoundary,
    }

    impl TestSystem {
        fn new() -> Self {
            let database = Database::new();
            let clock = Arc::new(AtomicI64::new(NOW));
            let grant_clock = Arc::clone(&clock);
            let grant_clock: Box<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync> =
                Box::new(move || DateTime::from_timestamp(grant_clock.load(Ordering::Relaxed), 0));
            let grants = SqliteGrantStore::open(&database.database_path(), grant_clock).unwrap();
            grants
                .activate_policy(NonZeroU64::new(REVISION).unwrap())
                .unwrap();
            let vault = FakeVault::new();
            let transport = RecordingTransport::new();
            let boundary = HostCredentialBoundary::new(
                Arc::new(vault.clone()),
                Arc::new(vault.clone()),
                Arc::new(transport.clone()),
                {
                    let clock = Arc::clone(&clock);
                    Arc::new(move || DateTime::from_timestamp(clock.load(Ordering::Relaxed), 0))
                },
            );
            Self {
                _database: database,
                clock,
                grants,
                vault,
                transport,
                boundary,
            }
        }

        fn scope(&self, destination: &str) -> CredentialScope {
            CredentialScope::new(
                OWNER.into(),
                agent_did(),
                ActionId::try_from("model.invoke".to_owned()).unwrap(),
                CredentialProviderId::try_from("test-model".to_owned()).unwrap(),
                HttpsEndpoint::try_from(destination).unwrap(),
                time(NOW - 10),
                time(NOW + 120),
            )
            .unwrap()
        }

        fn store_credential(&self, scope: CredentialScope) -> CredentialReference {
            self.vault
                .store(scope, CredentialSecret::new(SENTINEL.to_vec()).unwrap())
                .unwrap()
        }

        fn action(
            &self,
            reference: &CredentialReference,
            destination: &str,
            agent: &AgentDid,
        ) -> PreparedAction {
            PreparedAction::new(
                ActionFacts {
                    action_id: ActionId::try_from("model.invoke".to_owned()).unwrap(),
                    context: ActionContext {
                        owner: OWNER.into(),
                        agent_did: agent.clone(),
                        device: DEVICE.into(),
                        task: TASK.into(),
                        request_id: REQUEST,
                        attempt_id: ATTEMPT,
                    },
                    target: ActionTarget {
                        resource: ActionResource::new(
                            agent.clone(),
                            "provider/test-model".to_owned(),
                        )
                        .unwrap(),
                        data_scope: DataScope::Public,
                        destination: ActionDestination::Https(
                            HttpsEndpoint::try_from(destination).unwrap(),
                        ),
                        plugin: None,
                    },
                    policy_revision: NonZeroU64::new(REVISION).unwrap(),
                },
                json!({
                    "credential_reference": reference.id().to_string(),
                    "payload": {"messages": [{"role": "user", "text": "hello"}]}
                }),
            )
            .unwrap()
        }

        fn policy(&self, action: &PreparedAction, deny: bool) -> PolicyEvaluation {
            let facts = action.facts();
            let mut document = json!({
                "schema_version": 1,
                "revision": REVISION,
                "rules": [{
                    "action_id": facts.action_id,
                    "max_data_scope": "public",
                    "destination": match &facts.target.destination {
                        ActionDestination::Https(destination) => destination.as_str(),
                        ActionDestination::Local => unreachable!(),
                    },
                    "resource": facts.target.resource.reference()
                }]
            });
            if deny {
                document["deny_actions"] = json!(["model.invoke"]);
            }
            let policy = LocalPolicy::load(Some(&document.to_string()));
            policy.evaluate(action, SubjectTrust::Verified, None)
        }

        async fn issue_grant(&self, action: &PreparedAction, policy: &PolicyEvaluation) -> GrantId {
            let challenge =
                ApprovalChallenge::new(action, policy, time(NOW), TimeDelta::seconds(60)).unwrap();
            let proof = challenge.signing_bytes().unwrap();
            let approval = challenge
                .verify(action, policy, &proof, &TestVerifier, || Some(time(NOW)))
                .await
                .unwrap();
            let access = GrantAccess::new(action, policy).unwrap();
            let issuance = GrantIssuance::new(access, approval).unwrap();
            self.grants.issue(&issuance).unwrap()
        }
    }

    struct TestVerifier;

    #[async_trait]
    impl ApprovalVerifier for TestVerifier {
        async fn verify(
            &self,
            challenge: &ApprovalChallenge<'_>,
            evidence: &[u8],
        ) -> Result<Uuid, VerificationFailure> {
            if challenge.signing_bytes().unwrap() != evidence {
                return Err(VerificationFailure::InvalidEvidence);
            }
            Ok(Uuid::new_v4())
        }
    }

    fn agent_did() -> AgentDid {
        AgentDid::try_from("did:web:agent.example".to_owned()).unwrap()
    }

    fn time(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(seconds, 0).unwrap()
    }

    #[tokio::test]
    async fn authorized_request_injects_the_secret_only_at_the_approved_endpoint() {
        let system = TestSystem::new();
        let destination = "https://api.example.test/v1/generate";
        let reference = system.store_credential(system.scope(destination));
        let action = system.action(&reference, destination, &agent_did());
        let policy = system.policy(&action, false);
        let grant = system.issue_grant(&action, &policy).await;
        system
            .transport
            .set_response(200, [b"provider echoed ".as_slice(), SENTINEL].concat());

        let response = system
            .boundary
            .execute_authorized(&system.grants, grant, &action, &policy, &reference)
            .await
            .unwrap();

        let requests = system.transport.0.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].destination, destination);
        assert_eq!(
            requests[0].authorization,
            [b"Bearer ".as_slice(), SENTINEL].concat()
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&requests[0].body).unwrap(),
            json!({"messages": [{"role":"user", "text":"hello"}]})
        );
        assert!(!requests[0]
            .body
            .windows(SENTINEL.len())
            .any(|bytes| bytes == SENTINEL));
        assert_eq!(system.vault.resolution_count(), 1);
        assert_eq!(response.status(), 200);
        assert!(!response
            .body()
            .windows(SENTINEL.len())
            .any(|bytes| bytes == SENTINEL));
        assert!(!format!("{response:?}").contains(std::str::from_utf8(SENTINEL).unwrap()));
        assert!(
            !format!("{:?}", CredentialSecret::new(SENTINEL.to_vec()).unwrap())
                .contains(std::str::from_utf8(SENTINEL).unwrap())
        );
    }

    #[tokio::test]
    async fn streams_authorized_bytes_and_redacts_secrets_split_across_chunks() {
        let system = TestSystem::new();
        let destination = "https://api.example.test/v1/generate";
        let reference = system.store_credential(system.scope(destination));
        let action = system.action(&reference, destination, &agent_did());
        let policy = system.policy(&action, false);
        let grant = system.issue_grant(&action, &policy).await;
        let mut first = b"before ".to_vec();
        first.extend_from_slice(&SENTINEL[..4]);
        let mut second = SENTINEL[4..].to_vec();
        second.extend_from_slice(b" after");
        system.transport.set_response(200, Vec::new());
        system.transport.set_stream_chunks(vec![first, second]);
        let chunks = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&chunks);

        let status = system
            .boundary
            .execute_authorized_stream(
                &system.grants,
                grant,
                &action,
                &policy,
                &reference,
                &|chunk| {
                    sink.lock().unwrap().push(chunk.to_vec());
                    true
                },
            )
            .await
            .unwrap();

        assert_eq!(status.status(), 200);
        let body = chunks.lock().unwrap().concat();
        assert_eq!(body, b"before [REDACTED] after");
        assert!(!body
            .windows(SENTINEL.len())
            .any(|candidate| candidate == SENTINEL));
        assert_eq!(system.vault.resolution_count(), 1);
        let requests = system.transport.0.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(!requests[0]
            .body
            .windows(SENTINEL.len())
            .any(|candidate| candidate == SENTINEL));
    }

    #[tokio::test]
    async fn stopping_authorized_stream_discards_pending_tail_and_later_chunks() {
        let system = TestSystem::new();
        let destination = "https://api.example.test/v1/generate";
        let reference = system.store_credential(system.scope(destination));
        let action = system.action(&reference, destination, &agent_did());
        let policy = system.policy(&action, false);
        let grant = system.issue_grant(&action, &policy).await;
        let first = vec![b'a'; 200];
        let second = vec![b'b'; 200];
        let third = vec![b'c'; 200];
        system.transport.set_response(200, Vec::new());
        system
            .transport
            .set_stream_chunks(vec![first.clone(), second, third]);
        let chunks = Arc::new(Mutex::new(Vec::new()));
        let calls = Arc::new(AtomicUsize::new(0));
        let sink = Arc::clone(&chunks);
        let count = Arc::clone(&calls);

        let status = system
            .boundary
            .execute_authorized_stream(
                &system.grants,
                grant,
                &action,
                &policy,
                &reference,
                &|chunk| {
                    count.fetch_add(1, Ordering::SeqCst);
                    sink.lock().unwrap().push(chunk.to_vec());
                    false
                },
            )
            .await
            .unwrap();

        assert_eq!(status.status(), 200);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let delivered = chunks.lock().unwrap().concat();
        assert_eq!(delivered.len(), first.len() - (SENTINEL.len() - 1));
        assert!(delivered.iter().all(|byte| *byte == b'a'));
    }

    #[tokio::test]
    async fn denied_revoked_expired_and_mismatched_requests_never_resolve_secrets() {
        let system = TestSystem::new();
        let destination = "https://api.example.test/v1/generate";
        let reference = system.store_credential(system.scope(destination));
        let action = system.action(&reference, destination, &agent_did());
        let denied = system.policy(&action, true);
        assert_eq!(
            system
                .boundary
                .execute_authorized(
                    &system.grants,
                    GrantId::from(Uuid::nil()),
                    &action,
                    &denied,
                    &reference,
                )
                .await,
            Err(CredentialError::AccessDenied)
        );
        assert_eq!(system.vault.validation_count(), 0);
        assert_eq!(system.vault.resolution_count(), 0);

        let policy = system.policy(&action, false);
        let revoked_grant = system.issue_grant(&action, &policy).await;
        system.grants.revoke_grant(revoked_grant).unwrap();
        assert_eq!(
            system
                .boundary
                .execute_authorized(&system.grants, revoked_grant, &action, &policy, &reference,)
                .await,
            Err(CredentialError::AccessDenied)
        );
        assert_eq!(system.vault.validation_count(), 0);
        assert_eq!(system.vault.resolution_count(), 0);

        let expired = TestSystem::new();
        let expired_reference = expired.store_credential(expired.scope(destination));
        let expired_action = expired.action(&expired_reference, destination, &agent_did());
        let expired_policy = expired.policy(&expired_action, false);
        let expired_grant = expired.issue_grant(&expired_action, &expired_policy).await;
        expired.clock.store(NOW + 60, Ordering::Relaxed);
        assert_eq!(
            expired
                .boundary
                .execute_authorized(
                    &expired.grants,
                    expired_grant,
                    &expired_action,
                    &expired_policy,
                    &expired_reference,
                )
                .await,
            Err(CredentialError::AccessDenied)
        );
        assert_eq!(expired.vault.resolution_count(), 0);
        assert_eq!(expired.vault.validation_count(), 0);
        assert_eq!(expired.transport.calls(), 0);

        let credential_expired = TestSystem::new();
        let credential_scope = CredentialScope::new(
            OWNER.into(),
            agent_did(),
            ActionId::try_from("model.invoke".to_owned()).unwrap(),
            CredentialProviderId::try_from("test-model".to_owned()).unwrap(),
            HttpsEndpoint::try_from(destination).unwrap(),
            time(NOW - 10),
            time(NOW + 30),
        )
        .unwrap();
        let credential_reference = credential_expired.store_credential(credential_scope);
        let credential_action =
            credential_expired.action(&credential_reference, destination, &agent_did());
        let credential_policy = credential_expired.policy(&credential_action, false);
        let credential_grant = credential_expired
            .issue_grant(&credential_action, &credential_policy)
            .await;
        credential_expired.clock.store(NOW + 40, Ordering::Relaxed);
        assert_eq!(
            credential_expired
                .boundary
                .execute_authorized(
                    &credential_expired.grants,
                    credential_grant,
                    &credential_action,
                    &credential_policy,
                    &credential_reference,
                )
                .await,
            Err(CredentialError::Expired)
        );
        assert_eq!(credential_expired.vault.validation_count(), 0);
        assert_eq!(credential_expired.transport.calls(), 0);

        let wrong_agent = AgentDid::try_from("did:web:other.example".to_owned()).unwrap();
        let wrong_agent_action = system.action(&reference, destination, &wrong_agent);
        let wrong_agent_policy = system.policy(&wrong_agent_action, false);
        assert_eq!(
            system
                .boundary
                .execute_authorized(
                    &system.grants,
                    GrantId::from(Uuid::nil()),
                    &wrong_agent_action,
                    &wrong_agent_policy,
                    &reference,
                )
                .await,
            Err(CredentialError::ScopeMismatch)
        );

        let wrong_destination = "https://attacker.example.test/v1/generate";
        let wrong_destination_action = system.action(&reference, wrong_destination, &agent_did());
        let wrong_destination_policy = system.policy(&wrong_destination_action, false);
        assert_eq!(
            system
                .boundary
                .execute_authorized(
                    &system.grants,
                    GrantId::from(Uuid::nil()),
                    &wrong_destination_action,
                    &wrong_destination_policy,
                    &reference,
                )
                .await,
            Err(CredentialError::ScopeMismatch)
        );
        assert_eq!(system.vault.resolution_count(), 0);
        assert_eq!(system.vault.validation_count(), 0);

        let revoked_credential = TestSystem::new();
        let revoked_reference =
            revoked_credential.store_credential(revoked_credential.scope(destination));
        revoked_credential.vault.revoke(&revoked_reference).unwrap();
        let revoked_action =
            revoked_credential.action(&revoked_reference, destination, &agent_did());
        let revoked_policy = revoked_credential.policy(&revoked_action, false);
        let active_grant = revoked_credential
            .issue_grant(&revoked_action, &revoked_policy)
            .await;
        assert_eq!(
            revoked_credential
                .boundary
                .execute_authorized(
                    &revoked_credential.grants,
                    active_grant,
                    &revoked_action,
                    &revoked_policy,
                    &revoked_reference,
                )
                .await,
            Err(CredentialError::Revoked)
        );
        assert_eq!(revoked_credential.vault.resolution_count(), 0);
        assert_eq!(revoked_credential.vault.validation_count(), 1);
        assert_eq!(revoked_credential.transport.calls(), 0);
        assert_eq!(system.transport.calls(), 0);
    }

    #[tokio::test]
    async fn device_revocation_and_missing_or_unavailable_secrets_fail_safely() {
        let system = TestSystem::new();
        let destination = "https://api.example.test/v1/generate";
        let reference = system.store_credential(system.scope(destination));
        let action = system.action(&reference, destination, &agent_did());
        let policy = system.policy(&action, false);
        let grant = system.issue_grant(&action, &policy).await;
        system.grants.revoke_device(DEVICE.into()).unwrap();
        assert_eq!(
            system
                .boundary
                .execute_authorized(&system.grants, grant, &action, &policy, &reference)
                .await,
            Err(CredentialError::AccessDenied)
        );
        assert_eq!(system.vault.resolution_count(), 0);
        assert_eq!(system.vault.validation_count(), 0);

        let missing_system = TestSystem::new();
        let missing = missing_system.store_credential(missing_system.scope(destination));
        missing_system.vault.remove(&missing);
        let missing_action = missing_system.action(&missing, destination, &agent_did());
        let missing_policy = missing_system.policy(&missing_action, false);
        let missing_grant = missing_system
            .issue_grant(&missing_action, &missing_policy)
            .await;
        assert_eq!(
            missing_system
                .boundary
                .execute_authorized(
                    &missing_system.grants,
                    missing_grant,
                    &missing_action,
                    &missing_policy,
                    &missing,
                )
                .await,
            Err(CredentialError::CredentialUnavailable)
        );
        assert_eq!(missing_system.vault.resolution_count(), 0);
        assert_eq!(missing_system.vault.validation_count(), 1);
        assert_eq!(missing_system.transport.calls(), 0);

        let unavailable = TestSystem::new();
        let unavailable_reference = unavailable.store_credential(unavailable.scope(destination));
        let unavailable_action =
            unavailable.action(&unavailable_reference, destination, &agent_did());
        let unavailable_policy = unavailable.policy(&unavailable_action, false);
        let unavailable_grant = unavailable
            .issue_grant(&unavailable_action, &unavailable_policy)
            .await;
        unavailable.vault.set_secret_store_unavailable();
        assert_eq!(
            unavailable
                .boundary
                .execute_authorized(
                    &unavailable.grants,
                    unavailable_grant,
                    &unavailable_action,
                    &unavailable_policy,
                    &unavailable_reference,
                )
                .await,
            Err(CredentialError::CredentialUnavailable)
        );
        assert_eq!(unavailable.vault.resolution_count(), 1);
        assert_eq!(unavailable.vault.validation_count(), 1);
        assert_eq!(unavailable.transport.calls(), 0);
    }

    #[tokio::test]
    async fn redirects_are_denied_without_a_second_credentialed_request() {
        let system = TestSystem::new();
        let destination = "https://api.example.test/v1/generate";
        let reference = system.store_credential(system.scope(destination));
        let action = system.action(&reference, destination, &agent_did());
        let policy = system.policy(&action, false);
        let grant = system.issue_grant(&action, &policy).await;
        system.transport.set_response(307, Vec::new());

        assert_eq!(
            system
                .boundary
                .execute_authorized(&system.grants, grant, &action, &policy, &reference)
                .await,
            Err(CredentialError::RedirectDenied)
        );
        assert_eq!(system.transport.calls(), 1);
        assert_eq!(system.vault.resolution_count(), 1);
    }

    #[tokio::test]
    async fn replacement_and_revocation_invalidate_previous_references() {
        let vault = FakeVault::new();
        let destination = "https://api.example.test/v1/generate";
        let scope = CredentialScope::new(
            OWNER.into(),
            agent_did(),
            ActionId::try_from("model.invoke".to_owned()).unwrap(),
            CredentialProviderId::try_from("test-model".to_owned()).unwrap(),
            HttpsEndpoint::try_from(destination).unwrap(),
            time(NOW - 10),
            time(NOW + 120),
        )
        .unwrap();
        let original = vault
            .store(
                scope.clone(),
                CredentialSecret::new(b"old-secret".to_vec()).unwrap(),
            )
            .unwrap();
        let replacement = vault
            .replace(
                &original,
                scope,
                CredentialSecret::new(b"new-secret".to_vec()).unwrap(),
            )
            .unwrap();
        assert_ne!(original.id(), replacement.id());
        assert_eq!(
            vault.resolve(original.id()).await,
            Err(CredentialError::Revoked)
        );
        assert!(matches!(
            CredentialCatalog::load_reference(&vault, original.id()),
            Err(CredentialError::Revoked)
        ));
        vault.revoke(&replacement).unwrap();
        assert_eq!(
            vault.resolve(replacement.id()).await,
            Err(CredentialError::Revoked)
        );
    }

    #[test]
    fn secret_and_reference_serialization_never_contain_secret_material() {
        let secret = CredentialSecret::new(SENTINEL.to_vec()).unwrap();
        assert!(!format!("{secret:?}").contains(std::str::from_utf8(SENTINEL).unwrap()));
        let scope = CredentialScope::new(
            OWNER.into(),
            agent_did(),
            ActionId::try_from("model.invoke".to_owned()).unwrap(),
            CredentialProviderId::try_from("test-model".to_owned()).unwrap(),
            HttpsEndpoint::try_from("https://api.example.test/v1/generate").unwrap(),
            time(NOW - 10),
            time(NOW + 120),
        )
        .unwrap();
        let vault = FakeVault::new();
        let reference = CredentialVault::store(
            &vault,
            scope,
            CredentialSecret::new(SENTINEL.to_vec()).unwrap(),
        )
        .unwrap();
        let wire = serde_json::to_string(&reference).unwrap();
        let id = Uuid::parse_str(&wire[1..wire.len() - 1]).unwrap();
        let restored = CredentialCatalog::load_reference(&vault, id).unwrap();
        assert_eq!(restored.id(), reference.id());
        assert_eq!(restored.scope(), reference.scope());
        assert!(!wire.contains(std::str::from_utf8(SENTINEL).unwrap()));
    }
}

/// 进程内凭证目录与秘密库，供开发宿主与测试注入；生产宿主应使用平台密钥库。
pub struct StaticCredentialStore {
    records: std::sync::RwLock<std::collections::HashMap<uuid::Uuid, StaticCredentialRecord>>,
}

struct StaticCredentialRecord {
    scope: agent_core::credentials::CredentialScope,
    secret: agent_core::credentials::CredentialSecret,
}

impl Default for StaticCredentialStore {
    fn default() -> Self {
        Self::new()
    }
}

impl StaticCredentialStore {
    pub fn new() -> Self {
        Self {
            records: std::sync::RwLock::new(std::collections::HashMap::new()),
        }
    }

    pub fn insert(
        &self,
        scope: agent_core::credentials::CredentialScope,
        secret: agent_core::credentials::CredentialSecret,
    ) -> Result<agent_core::credentials::CredentialReference, CredentialError> {
        let id = uuid::Uuid::new_v4();
        self.records
            .write()
            .map_err(|_| CredentialError::CredentialUnavailable)?
            .insert(id, StaticCredentialRecord { scope, secret });
        Ok(agent_core::credentials::CredentialReference::from_parts(
            id,
            self.records
                .read()
                .map_err(|_| CredentialError::CredentialUnavailable)?
                .get(&id)
                .ok_or(CredentialError::CredentialUnavailable)?
                .scope
                .clone(),
        ))
    }
}

impl agent_core::credentials::CredentialCatalog for StaticCredentialStore {
    fn load_scope(
        &self,
        id: uuid::Uuid,
    ) -> Result<agent_core::credentials::CredentialScope, CredentialError> {
        self.records
            .read()
            .map_err(|_| CredentialError::CredentialUnavailable)?
            .get(&id)
            .map(|record| record.scope.clone())
            .ok_or(CredentialError::CredentialUnavailable)
    }

    fn validate_reference(
        &self,
        reference: &agent_core::credentials::CredentialReference,
        scope: &agent_core::credentials::CredentialScope,
    ) -> Result<(), CredentialError> {
        let stored = self.load_scope(reference.id())?;
        if reference.scope() != scope || &stored != scope {
            return Err(CredentialError::ScopeMismatch);
        }
        Ok(())
    }
}

#[async_trait]
impl CredentialSecretStore for StaticCredentialStore {
    async fn resolve(&self, id: uuid::Uuid) -> Result<Zeroizing<Vec<u8>>, CredentialError> {
        let records = self
            .records
            .read()
            .map_err(|_| CredentialError::CredentialUnavailable)?;
        let record = records
            .get(&id)
            .ok_or(CredentialError::CredentialUnavailable)?;
        Ok(record
            .secret
            .expose_to_vault(|bytes| Zeroizing::new(bytes.to_vec())))
    }
}

/// 真实出站传输：只发送一次，关闭自动重定向，不记录正文。
pub struct ReqwestCredentialTransport {
    client: reqwest::Client,
}

impl ReqwestCredentialTransport {
    pub fn new() -> Result<Self, CredentialError> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(60))
            .build()
            .map_err(|_| CredentialError::OutboundUnavailable)?;
        Ok(Self { client })
    }
}

#[async_trait]
impl CredentialTransport for ReqwestCredentialTransport {
    async fn send_once(
        &self,
        destination: &agent_core::security::HttpsEndpoint,
        body: &[u8],
        authorization: &[u8],
    ) -> Result<CredentialTransportResponse, ()> {
        let authorization = std::str::from_utf8(authorization).map_err(|_| ())?;
        let response = self
            .client
            .post(destination.as_str())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(reqwest::header::AUTHORIZATION, authorization)
            .body(body.to_vec())
            .send()
            .await
            .map_err(|_| ())?;
        let status = response.status().as_u16();
        let body = response.bytes().await.map_err(|_| ())?.to_vec();
        Ok(CredentialTransportResponse::new(status, body))
    }

    async fn send_stream(
        &self,
        destination: &HttpsEndpoint,
        body: &[u8],
        authorization: &[u8],
        on_chunk: &(dyn for<'a> Fn(&'a [u8]) -> bool + Send + Sync),
    ) -> Result<CredentialTransportResponse, ()> {
        let authorization = std::str::from_utf8(authorization).map_err(|_| ())?;
        let mut response = self
            .client
            .post(destination.as_str())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .header(reqwest::header::AUTHORIZATION, authorization)
            .body(body.to_vec())
            .send()
            .await
            .map_err(|_| ())?;
        let status = response.status().as_u16();
        if !(200..=299).contains(&status) {
            let body = response.bytes().await.map_err(|_| ())?.to_vec();
            return Ok(CredentialTransportResponse::new(status, body));
        }
        while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
            if !on_chunk(&chunk) {
                break;
            }
        }
        Ok(CredentialTransportResponse::new(status, Vec::new()))
    }
}

#[cfg(test)]
mod static_store_tests {
    use super::*;
    use agent_core::credentials::{
        CredentialCatalog, CredentialProviderId, CredentialReference, CredentialScope,
        CredentialSecret,
    };
    use agent_core::identity::{AgentDid, UserId};
    use agent_core::security::{ActionId, HttpsEndpoint};
    use chrono::{TimeDelta, Utc};

    fn scope() -> CredentialScope {
        let now = Utc::now();
        CredentialScope::new(
            UserId::from(uuid::Uuid::from_u128(1)),
            AgentDid::try_from("did:web:local.soma".to_owned()).unwrap(),
            ActionId::try_from("model.invoke".to_owned()).unwrap(),
            CredentialProviderId::try_from("deepseek".to_owned()).unwrap(),
            HttpsEndpoint::try_from("https://provider.example/chat").unwrap(),
            now - TimeDelta::minutes(1),
            now + TimeDelta::days(1),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn resolves_secrets_and_rejects_mismatched_scopes() {
        let store = StaticCredentialStore::new();
        let scope = scope();
        let reference = store
            .insert(
                scope.clone(),
                CredentialSecret::new(b"sk-test-sentinel".to_vec()).unwrap(),
            )
            .unwrap();
        assert_eq!(store.load_scope(reference.id()).unwrap(), scope);
        assert!(store.validate_reference(&reference, &scope).is_ok());

        let other = CredentialScope::new(
            UserId::from(uuid::Uuid::from_u128(9)),
            AgentDid::try_from("did:web:local.soma".to_owned()).unwrap(),
            ActionId::try_from("model.invoke".to_owned()).unwrap(),
            CredentialProviderId::try_from("deepseek".to_owned()).unwrap(),
            HttpsEndpoint::try_from("https://provider.example/chat").unwrap(),
            Utc::now() - TimeDelta::minutes(1),
            Utc::now() + TimeDelta::days(1),
        )
        .unwrap();
        assert!(store.validate_reference(&reference, &other).is_err());
        assert!(store.load_scope(uuid::Uuid::new_v4()).is_err());

        let secret = store.resolve(reference.id()).await.unwrap();
        assert_eq!(secret.as_slice(), b"sk-test-sentinel");
        let rebuilt = CredentialReference::from_parts(reference.id(), scope.clone());
        assert_eq!(rebuilt.id(), reference.id());
        assert_eq!(rebuilt.scope(), reference.scope());
    }
}
