use std::fmt;
use std::num::NonZeroU64;
use std::str::FromStr;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;
use url::Url;
use uuid::Uuid;

use crate::identity::{AgentDid, DeviceId, TaskId, UserId};

pub mod approval;
pub mod grants;
pub mod policy;

pub const ACTION_BINDING_VERSION: u8 = 1;

/// 三种桌面权限模式，语义参考 DeepSeek Harness 的权限预设。
///
/// - `ReadOnly`：只读；代理不能修改工作区文件。
/// - `WorkspaceWrite`：默认；允许工作区文件修改，外部动作仍需审批。
/// - `FullAccess`：完全权限；所有受策略约束的 L2 动作无需审批；模型发送在所有模式下自动放行。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    ReadOnly,
    #[default]
    WorkspaceWrite,
    FullAccess,
}

impl PermissionMode {
    pub fn allows_workspace_writes(self) -> bool {
        !matches!(self, Self::ReadOnly)
    }

    pub fn auto_approves_actions(self) -> bool {
        matches!(self, Self::FullAccess)
    }

    fn as_u8(self) -> u8 {
        match self {
            Self::ReadOnly => 0,
            Self::WorkspaceWrite => 1,
            Self::FullAccess => 2,
        }
    }

    fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::ReadOnly),
            1 => Some(Self::WorkspaceWrite),
            2 => Some(Self::FullAccess),
            _ => None,
        }
    }
}

/// 宿主与桌面适配器共享的当前权限模式。
#[derive(Debug, Clone)]
pub struct PermissionModeHandle {
    inner: Arc<AtomicU8>,
}

impl PermissionModeHandle {
    pub fn new(mode: PermissionMode) -> Self {
        Self {
            inner: Arc::new(AtomicU8::new(mode.as_u8())),
        }
    }

    pub fn get(&self) -> PermissionMode {
        PermissionMode::from_u8(self.inner.load(Ordering::SeqCst)).unwrap_or_default()
    }

    pub fn set(&self, mode: PermissionMode) {
        self.inner.store(mode.as_u8(), Ordering::SeqCst);
    }
}

impl Default for PermissionModeHandle {
    fn default() -> Self {
        Self::new(PermissionMode::default())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionPreparationError {
    #[error("invalid action identifier")]
    InvalidActionId,
    #[error("requested action does not match the host route")]
    RouteMismatch,
    #[error("invalid action resource reference")]
    InvalidResource,
    #[error("invalid action destination")]
    InvalidDestination,
    #[error("invalid plugin identity or artifact digest")]
    InvalidPlugin,
    #[error("action parameters must be a JSON object")]
    InvalidParameters,
    #[error("action binding could not be encoded")]
    EncodingFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ActionId(String);

impl TryFrom<String> for ActionId {
    type Error = ActionPreparationError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() > 128
            || !value.split('.').all(|part| {
                part.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                    && part.bytes().all(|byte| {
                        byte.is_ascii_lowercase()
                            || byte.is_ascii_digit()
                            || matches!(byte, b'_' | b'-')
                    })
            })
        {
            return Err(ActionPreparationError::InvalidActionId);
        }
        Ok(Self(value))
    }
}

impl From<ActionId> for String {
    fn from(value: ActionId) -> Self {
        value.0
    }
}

impl ActionId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 客户端只提出动作。主体、目标和策略版本由宿主另外提供。
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionProposal {
    pub action_id: ActionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActionContext {
    pub owner: UserId,
    pub agent_did: AgentDid,
    pub device: DeviceId,
    pub task: TaskId,
    pub request_id: Uuid,
    pub attempt_id: Uuid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataScope {
    Public,
    AgentPrivate,
    Sensitive,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActionResource {
    pub agent_did: AgentDid,
    reference: String,
}

impl ActionResource {
    pub fn new(agent_did: AgentDid, reference: String) -> Result<Self, ActionPreparationError> {
        if !valid_reference(&reference) {
            return Err(ActionPreparationError::InvalidResource);
        }
        Ok(Self {
            agent_did,
            reference,
        })
    }

    pub fn reference(&self) -> &str {
        &self.reference
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct HttpsEndpoint(String);

impl FromStr for HttpsEndpoint {
    type Err = ActionPreparationError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        // 目的地仅记录基础端点。查询参数等实际请求参数须另行纳入动作绑定。
        let invalid = ActionPreparationError::InvalidDestination;
        let authority = value
            .split_once("://")
            .map(|(_, rest)| rest.split('/').next().unwrap_or_default())
            .ok_or(invalid)?;
        if authority.is_empty()
            || authority.contains('@')
            || value.contains(['?', '#', '\\'])
            || value
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control())
            || value.split('%').skip(1).any(|suffix| {
                !suffix
                    .as_bytes()
                    .get(..2)
                    .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
            })
        {
            return Err(invalid);
        }

        let url = Url::parse(value).map_err(|_| invalid)?;
        if url.scheme() != "https" || url.host().is_none() {
            return Err(invalid);
        }
        Ok(Self(url.into()))
    }
}

// 保留 TryFrom 以兼容现有调用方。
impl TryFrom<&str> for HttpsEndpoint {
    type Error = ActionPreparationError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl HttpsEndpoint {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "endpoint", rename_all = "snake_case")]
pub enum ActionDestination {
    Local,
    Https(HttpsEndpoint),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActionPlugin {
    identity: String,
    artifact_sha256: String,
}

impl ActionPlugin {
    pub fn new(identity: String, artifact_sha256: &str) -> Result<Self, ActionPreparationError> {
        if !valid_reference(&identity)
            || artifact_sha256.len() != 64
            || !artifact_sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(ActionPreparationError::InvalidPlugin);
        }
        Ok(Self {
            identity,
            artifact_sha256: artifact_sha256.to_ascii_lowercase(),
        })
    }

    pub fn identity(&self) -> &str {
        &self.identity
    }

    pub fn artifact_sha256(&self) -> &str {
        &self.artifact_sha256
    }
}

fn valid_reference(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value.split('/').all(|segment| {
            !matches!(segment, "" | "." | "..")
                && segment.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'.' | b'_' | b'-')
                })
        })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActionTarget {
    pub resource: ActionResource,
    pub data_scope: DataScope,
    pub destination: ActionDestination,
    pub plugin: Option<ActionPlugin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActionBinding {
    version: u8,
    sha256: String,
}

impl ActionBinding {
    pub fn version(&self) -> u8 {
        self.version
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

#[derive(Serialize)]
pub struct ActionFacts {
    pub action_id: ActionId,
    pub context: ActionContext,
    pub target: ActionTarget,
    pub policy_revision: NonZeroU64,
}

pub struct PreparedAction {
    facts: ActionFacts,
    parameters: Value,
    binding: ActionBinding,
}

impl PreparedAction {
    /// 参数应来自宿主按操作验证后的类型。此入口保持规范化参数和摘要一致。
    pub fn new(facts: ActionFacts, mut parameters: Value) -> Result<Self, ActionPreparationError> {
        if !parameters.is_object() {
            return Err(ActionPreparationError::InvalidParameters);
        }
        // 对象键顺序无语义，数组顺序有语义。审批和执行共享规范化后的值。
        parameters.sort_all_objects();
        let bytes = serde_json::to_vec(&(
            "soma.prepared_action",
            ACTION_BINDING_VERSION,
            &facts,
            &parameters,
        ))
        .map_err(|_| ActionPreparationError::EncodingFailed)?;

        Ok(Self {
            facts,
            parameters,
            binding: ActionBinding {
                version: ACTION_BINDING_VERSION,
                sha256: format!("{:x}", Sha256::digest(bytes)),
            },
        })
    }

    pub fn facts(&self) -> &ActionFacts {
        &self.facts
    }

    pub fn parameters(&self) -> &Value {
        &self.parameters
    }

    pub fn binding(&self) -> &ActionBinding {
        &self.binding
    }
}

impl fmt::Debug for PreparedAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // 参数和资源标识可能含私密数据，常规诊断只记录动作标识及绑定。
        f.debug_struct("PreparedAction")
            .field("action_id", &self.facts.action_id)
            .field("binding", &self.binding)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyDecision {
    Allow,
    RequireApproval,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyReason {
    AllowedByPolicy,
    ApprovalRequiredByPolicy,
    UnknownAction,
    PolicyUnavailable,
    InvalidPolicy,
    UntrustedSubject,
    CrossAgentResource,
    DestinationNotAllowed,
    DataScopeNotAllowed,
    PluginNotAllowed,
    ExplicitDeny,
    UserOperationRequired,
    ActionNotAllowed,
    PolicyRevisionMismatch,
}
