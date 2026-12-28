use std::fmt;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Serialize, Serializer};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroize;

use crate::identity::{AgentDid, UserId};
use crate::security::grants::{GrantId, GrantStore};
use crate::security::policy::PolicyEvaluation;
use crate::security::{ActionId, HttpsEndpoint, PreparedAction};

const MAX_CREDENTIAL_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialError {
    #[error("credential input is invalid")]
    InvalidCredential,
    #[error("credential scope is invalid")]
    InvalidScope,
    #[error("credential is unavailable")]
    CredentialUnavailable,
    #[error("credential is revoked")]
    Revoked,
    #[error("credential has expired")]
    Expired,
    #[error("credential does not match the authorized action")]
    ScopeMismatch,
    #[error("the action is not authorized")]
    AccessDenied,
    #[error("the authorization store is unavailable")]
    AuthorizationUnavailable,
    #[error("trusted time is unavailable")]
    ClockUnavailable,
    #[error("the outbound destination redirected the credentialed request")]
    RedirectDenied,
    #[error("the outbound provider is unavailable")]
    OutboundUnavailable,
    #[error("the outbound request could not be encoded")]
    EncodingFailed,
}

#[derive(Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CredentialProviderId(String);

impl CredentialProviderId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn resource_reference(&self) -> String {
        format!("provider/{}", self.0)
    }
}

impl fmt::Debug for CredentialProviderId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("CredentialProviderId")
            .field(&self.0)
            .finish()
    }
}

impl TryFrom<String> for CredentialProviderId {
    type Error = CredentialError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.is_empty()
            || value.len() > 64
            || !value.bytes().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'.' | b'_' | b'-')
            })
        {
            return Err(CredentialError::InvalidScope);
        }
        Ok(Self(value))
    }
}

impl From<CredentialProviderId> for String {
    fn from(value: CredentialProviderId) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CredentialScope {
    owner: UserId,
    agent_did: AgentDid,
    action_id: ActionId,
    provider: CredentialProviderId,
    destination: HttpsEndpoint,
    valid_from: DateTime<Utc>,
    expires_at: DateTime<Utc>,
}

impl CredentialScope {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        owner: UserId,
        agent_did: AgentDid,
        action_id: ActionId,
        provider: CredentialProviderId,
        destination: HttpsEndpoint,
        valid_from: DateTime<Utc>,
        expires_at: DateTime<Utc>,
    ) -> Result<Self, CredentialError> {
        if valid_from >= expires_at {
            return Err(CredentialError::InvalidScope);
        }
        Ok(Self {
            owner,
            agent_did,
            action_id,
            provider,
            destination,
            valid_from,
            expires_at,
        })
    }

    pub fn owner(&self) -> UserId {
        self.owner
    }

    pub fn agent_did(&self) -> &AgentDid {
        &self.agent_did
    }

    pub fn action_id(&self) -> &ActionId {
        &self.action_id
    }

    pub fn provider(&self) -> &CredentialProviderId {
        &self.provider
    }

    pub fn destination(&self) -> &HttpsEndpoint {
        &self.destination
    }

    pub fn valid_from(&self) -> DateTime<Utc> {
        self.valid_from
    }

    pub fn expires_at(&self) -> DateTime<Utc> {
        self.expires_at
    }

    pub fn matches_action(&self, action: &PreparedAction) -> bool {
        let facts = action.facts();
        facts.context.owner == self.owner
            && facts.context.agent_did == self.agent_did
            && facts.target.resource.agent_did == self.agent_did
            && facts.action_id == self.action_id
            && facts.target.resource.reference() == self.provider.resource_reference()
            && matches!(
                &facts.target.destination,
                crate::security::ActionDestination::Https(destination)
                    if destination == &self.destination
            )
    }
}

/// Secret 只进入写入端口或受信任基础设施的授权连接器，不提供通用序列化接口。
pub struct CredentialSecret(Vec<u8>);

impl CredentialSecret {
    pub fn new(value: impl Into<Vec<u8>>) -> Result<Self, CredentialError> {
        let mut value = value.into();
        if value.is_empty()
            || value.len() > MAX_CREDENTIAL_BYTES
            || value.iter().any(|byte| !(0x21..=0x7e).contains(byte))
        {
            value.zeroize();
            return Err(CredentialError::InvalidCredential);
        }
        Ok(Self(value))
    }

    pub fn expose_to_vault<T>(&self, operation: impl FnOnce(&[u8]) -> T) -> T {
        operation(&self.0)
    }
}

impl fmt::Debug for CredentialSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CredentialSecret([REDACTED])")
    }
}

impl Drop for CredentialSecret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Clone)]
pub struct CredentialReference {
    id: Uuid,
    scope: CredentialScope,
}

impl CredentialReference {
    /// 宿主用已持久化的范围重建引用；凭证目录在读取秘密前仍会校验该范围。
    pub fn from_parts(id: Uuid, scope: CredentialScope) -> Self {
        Self { id, scope }
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn scope(&self) -> &CredentialScope {
        &self.scope
    }
}

impl Serialize for CredentialReference {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.id.to_string())
    }
}

impl fmt::Debug for CredentialReference {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CredentialReference([OPAQUE])")
    }
}

pub trait CredentialVault: Send + Sync {
    /// 实现仅保存到系统保护存储，不得返回或记录秘密材料。
    fn store_record(
        &self,
        id: Uuid,
        scope: CredentialScope,
        secret: CredentialSecret,
    ) -> Result<(), CredentialError>;

    /// 必须原子撤销旧记录并创建新记录，失败时不得改变任一记录的有效状态。
    fn replace_record(
        &self,
        old_id: Uuid,
        new_id: Uuid,
        scope: CredentialScope,
        secret: CredentialSecret,
    ) -> Result<(), CredentialError>;

    fn revoke_record(&self, id: Uuid) -> Result<(), CredentialError>;

    /// 引用由 Core 生成，调用者不能从 IPC 字符串伪造带有可信范围的引用。
    fn store(
        &self,
        scope: CredentialScope,
        secret: CredentialSecret,
    ) -> Result<CredentialReference, CredentialError> {
        let id = Uuid::new_v4();
        self.store_record(id, scope.clone(), secret)?;
        Ok(CredentialReference { id, scope })
    }

    fn replace(
        &self,
        old: &CredentialReference,
        scope: CredentialScope,
        secret: CredentialSecret,
    ) -> Result<CredentialReference, CredentialError> {
        let id = Uuid::new_v4();
        self.replace_record(old.id, id, scope.clone(), secret)?;
        Ok(CredentialReference { id, scope })
    }

    fn revoke(&self, reference: &CredentialReference) -> Result<(), CredentialError> {
        self.revoke_record(reference.id)
    }
}

/// 凭证目录仅维护范围和撤销状态，秘密字节只由凭证库按不透明 ID 读取。
pub trait CredentialCatalog: Send + Sync {
    /// 仅宿主可将已持久化的不透明 ID 解析为可信范围，IPC 字符串本身不提供范围元数据。
    fn load_scope(&self, id: Uuid) -> Result<CredentialScope, CredentialError>;

    fn load_reference(&self, id: Uuid) -> Result<CredentialReference, CredentialError> {
        let scope = self.load_scope(id)?;
        Ok(CredentialReference { id, scope })
    }

    fn validate_reference(
        &self,
        reference: &CredentialReference,
        scope: &CredentialScope,
    ) -> Result<(), CredentialError>;

    /// 宿主组合根登记新派生的不透明引用；默认实现视为不可用，平台适配器可覆盖。
    fn register(&self, reference: &CredentialReference) -> Result<(), CredentialError> {
        let _ = reference;
        Err(CredentialError::CredentialUnavailable)
    }
}

#[derive(PartialEq, Eq)]
pub struct CredentialResponse {
    status: u16,
    body: Vec<u8>,
}

impl CredentialResponse {
    pub fn from_outbound(status: u16, body: Vec<u8>) -> Self {
        Self { status, body }
    }

    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }
}

impl fmt::Debug for CredentialResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CredentialResponse")
            .field("status", &self.status)
            .field("body", &"[REDACTED]")
            .finish()
    }
}

#[async_trait]
pub trait CredentialProxy: Send + Sync {
    /// 校验并消费 L2 grant 后才可读取凭证。返回值和错误不包含凭证材料。
    async fn execute_authorized(
        &self,
        grants: &dyn GrantStore,
        grant: GrantId,
        action: &PreparedAction,
        policy: &PolicyEvaluation,
        credential: &CredentialReference,
    ) -> Result<CredentialResponse, CredentialError>;

    /// 流式版本：成功响应通过回调交付经过脱敏的响应字节，返回最终响应。
    ///
    /// 成功响应的 body 为空；失败响应可携带已脱敏的错误正文，供适配器分类稳定错误码。
    /// 回调返回 `true` 表示继续读取，返回 `false` 表示停止读取并丢弃后续响应字节。
    /// 默认实现退化为完整响应后一次性交付；实现必须复用与
    /// `execute_authorized` 相同的授权、授权消费与脱敏规则。
    async fn execute_authorized_stream(
        &self,
        grants: &dyn GrantStore,
        grant: GrantId,
        action: &PreparedAction,
        policy: &PolicyEvaluation,
        credential: &CredentialReference,
        on_chunk: &(dyn for<'a> Fn(&'a [u8]) -> bool + Send + Sync),
    ) -> Result<CredentialResponse, CredentialError> {
        let response = self
            .execute_authorized(grants, grant, action, policy, credential)
            .await?;
        if (200..=299).contains(&response.status()) {
            let _ = on_chunk(response.body());
        }
        let status = response.status();
        Ok(CredentialResponse::from_outbound(status, Vec::new()))
    }
}
