use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::identity::AgentDid;

pub const MAX_MEMORY_QUERY_LIMIT: usize = 100;
pub const DEFAULT_MEMORY_CONFIDENCE: f64 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MemoryId(Uuid);

impl MemoryId {
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }
}

impl Default for MemoryId {
    fn default() -> Self {
        Self::new()
    }
}

impl From<Uuid> for MemoryId {
    fn from(value: Uuid) -> Self {
        Self(value)
    }
}

impl From<MemoryId> for Uuid {
    fn from(value: MemoryId) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    Fact,
    Preference,
    Knowledge,
    Profile,
    Constraint,
    Relationship,
    PastTripInsight,
    Note,
}

impl MemoryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fact => "fact",
            Self::Preference => "preference",
            Self::Knowledge => "knowledge",
            Self::Profile => "profile",
            Self::Constraint => "constraint",
            Self::Relationship => "relationship",
            Self::PastTripInsight => "past_trip_insight",
            Self::Note => "note",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "fact" => Self::Fact,
            "preference" => Self::Preference,
            "knowledge" => Self::Knowledge,
            "profile" => Self::Profile,
            "constraint" => Self::Constraint,
            "relationship" => Self::Relationship,
            "past_trip_insight" => Self::PastTripInsight,
            "note" => Self::Note,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum MemoryProvenance {
    UserAuthored,
    AgentConfirmed,
    Imported,
    AgentInferred,
    ToolObserved,
}

/// 记忆作用域：全局记忆跨会话生效；其余作用域必须携带非空 scope_id 以隔离边界。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScopeKind {
    #[default]
    Global,
    Project,
    Trip,
    Session,
}

/// 工具、IPC 与 UI 暴露的作用域；Session 保留为内部/local-only 域，不通过公共入口寻址。
pub const ADDRESSABLE_MEMORY_SCOPES: [MemoryScopeKind; 3] = [
    MemoryScopeKind::Global,
    MemoryScopeKind::Project,
    MemoryScopeKind::Trip,
];

impl MemoryScopeKind {
    pub fn is_addressable(self) -> bool {
        matches!(
            self,
            MemoryScopeKind::Global | MemoryScopeKind::Project | MemoryScopeKind::Trip
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Project => "project",
            Self::Trip => "trip",
            Self::Session => "session",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "global" => Self::Global,
            "project" => Self::Project,
            "trip" => Self::Trip,
            "session" => Self::Session,
            _ => return None,
        })
    }
}

/// 默认只检索 active；candidate 在用户确认前不会进入模型上下文或普通检索。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryStatus {
    Candidate,
    #[default]
    Active,
    Superseded,
    Archived,
}

impl MemoryStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Candidate => "candidate",
            Self::Active => "active",
            Self::Superseded => "superseded",
            Self::Archived => "archived",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemorySensitivity {
    #[default]
    Normal,
    Sensitive,
    SecretRef,
}

impl MemorySensitivity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Sensitive => "sensitive",
            Self::SecretRef => "secret_ref",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "normal" => Self::Normal,
            "sensitive" => Self::Sensitive,
            "secret_ref" => Self::SecretRef,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryItem {
    pub memory_id: MemoryId,
    pub agent_did: AgentDid,
    pub kind: MemoryKind,
    pub content: String,
    pub provenance: MemoryProvenance,
    pub source_ref: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    // 旧记录没有以下字段，serde 默认值保证 v6/v7/v8 数据读取后保持 active/global/高置信度。
    #[serde(default)]
    pub scope_kind: MemoryScopeKind,
    #[serde(default)]
    pub scope_id: Option<String>,
    #[serde(default)]
    pub status: MemoryStatus,
    #[serde(default = "default_confidence")]
    pub confidence: f64,
    #[serde(default)]
    pub valid_from: Option<DateTime<Utc>>,
    #[serde(default)]
    pub valid_to: Option<DateTime<Utc>>,
    #[serde(default)]
    pub supersedes_id: Option<MemoryId>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub origin_device_id: Option<String>,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub sensitivity: MemorySensitivity,
    #[serde(default)]
    pub redacted: bool,
    #[serde(default)]
    pub last_used_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub use_count: u64,
}

fn default_confidence() -> f64 {
    DEFAULT_MEMORY_CONFIDENCE
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MemoryItemError {
    #[error("memory content cannot be empty")]
    EmptyContent,
    #[error("memory source reference cannot be empty")]
    EmptySourceRef,
    #[error("memory scope requires a matching scope id")]
    InvalidScope,
    #[error("memory confidence must be between 0 and 1")]
    InvalidConfidence,
    #[error("memory validity window is invalid")]
    InvalidValidity,
    #[error("memory item cannot supersede itself")]
    SelfSupersession,
    #[error("memory origin device cannot be empty")]
    EmptyOriginDevice,
    #[error("secret reference memory requires a source reference")]
    SecretRefRequiresSource,
}

impl MemoryItem {
    pub fn new(
        agent_did: AgentDid,
        kind: MemoryKind,
        content: String,
        provenance: MemoryProvenance,
        source_ref: Option<String>,
        now: DateTime<Utc>,
    ) -> Result<Self, MemoryItemError> {
        let item = Self {
            memory_id: MemoryId::new(),
            agent_did,
            kind,
            content,
            provenance,
            source_ref,
            created_at: now,
            updated_at: now,
            scope_kind: MemoryScopeKind::Global,
            scope_id: None,
            status: MemoryStatus::Active,
            confidence: DEFAULT_MEMORY_CONFIDENCE,
            valid_from: None,
            valid_to: None,
            supersedes_id: None,
            pinned: false,
            origin_device_id: None,
            revision: 0,
            sensitivity: MemorySensitivity::Normal,
            redacted: false,
            last_used_at: None,
            use_count: 0,
        };
        item.validate()?;
        Ok(item)
    }

    pub fn validate(&self) -> Result<(), MemoryItemError> {
        if self.content.trim().is_empty() {
            return Err(MemoryItemError::EmptyContent);
        }
        if self
            .source_ref
            .as_ref()
            .is_some_and(|value| value.trim().is_empty())
        {
            return Err(MemoryItemError::EmptySourceRef);
        }
        match (&self.scope_kind, &self.scope_id) {
            (MemoryScopeKind::Global, Some(_)) => return Err(MemoryItemError::InvalidScope),
            (MemoryScopeKind::Global, None) => {}
            (_, Some(id)) if !id.trim().is_empty() => {}
            (_, _) => return Err(MemoryItemError::InvalidScope),
        }
        if !self.confidence.is_finite() || !(0.0..=1.0).contains(&self.confidence) {
            return Err(MemoryItemError::InvalidConfidence);
        }
        if let (Some(from), Some(to)) = (self.valid_from, self.valid_to) {
            if from >= to {
                return Err(MemoryItemError::InvalidValidity);
            }
        }
        if self.supersedes_id == Some(self.memory_id) {
            return Err(MemoryItemError::SelfSupersession);
        }
        if self
            .origin_device_id
            .as_ref()
            .is_some_and(|value| value.trim().is_empty())
        {
            return Err(MemoryItemError::EmptyOriginDevice);
        }
        if self.sensitivity == MemorySensitivity::SecretRef && self.source_ref.is_none() {
            return Err(MemoryItemError::SecretRefRequiresSource);
        }
        Ok(())
    }

    /// 就地脱敏正文；仅在检测到疑似密钥时改动内容并标记 redacted。
    pub fn sanitize_secrets(&mut self) {
        let (content, redacted) = redact_memory_content(&self.content);
        if redacted {
            self.content = content;
            self.redacted = true;
        }
    }

    /// 在检索时判断有效窗口；没有 valid_to 视为长期有效。
    pub fn is_valid_at(&self, now: DateTime<Utc>) -> bool {
        self.valid_from.is_none_or(|from| from <= now) && self.valid_to.is_none_or(|to| now < to)
    }
}

/// 对明显的凭据/密钥做确定性最小化脱敏；返回是否发生修改。
pub fn redact_memory_content(content: &str) -> (String, bool) {
    let tokens = content.split_whitespace().collect::<Vec<_>>();
    let mut output = Vec::with_capacity(tokens.len());
    let mut redacted = false;
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index];
        let lower = token.to_ascii_lowercase();
        if looks_like_secret_token(token) {
            output.push("[REDACTED]".to_owned());
            redacted = true;
            index += 1;
            continue;
        }
        if lower == "bearer" && index + 1 < tokens.len() {
            output.push(token.to_owned());
            output.push("[REDACTED]".to_owned());
            redacted = true;
            index += 2;
            continue;
        }
        if let Some((key, value)) = split_secret_assignment(token) {
            if !value.is_empty() && is_sensitive_key(key) {
                output.push(format!("{key}=[REDACTED]"));
                redacted = true;
                index += 1;
                continue;
            }
        }
        output.push(token.to_owned());
        index += 1;
    }
    if redacted {
        (output.join(" "), true)
    } else {
        (content.to_owned(), false)
    }
}

fn looks_like_secret_token(token: &str) -> bool {
    let trimmed = token.trim_matches(|character: char| {
        matches!(
            character,
            ',' | ';' | ')' | ']' | '"' | '\'' | '.' | ':' | '(' | '['
        )
    });
    ["sk-", "sk_live_", "sk_test_", "ghp_", "github_pat_", "AKIA"]
        .iter()
        .any(|prefix| trimmed.starts_with(prefix))
}

fn split_secret_assignment(token: &str) -> Option<(&str, &str)> {
    if let Some((key, value)) = token.split_once('=') {
        return Some((key, value));
    }
    token.split_once(':').filter(|(key, _)| !key.contains("//"))
}

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    [
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "apikey",
        "authorization",
        "credential",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryQuery {
    pub text: String,
    pub limit: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_kind: Option<MemoryScopeKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<MemoryKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<MemoryStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MemoryQueryError {
    #[error("memory query cannot be empty")]
    EmptyText,
    #[error("memory query limit must be between 1 and {MAX_MEMORY_QUERY_LIMIT}")]
    InvalidLimit,
    #[error("memory query scope is invalid")]
    InvalidScope,
}

impl MemoryQuery {
    pub fn new(text: String, limit: usize) -> Result<Self, MemoryQueryError> {
        let query = Self {
            text,
            limit,
            as_of: None,
            scope_kind: None,
            scope_id: None,
            kind: None,
            status: None,
        };
        query.validate()?;
        Ok(query)
    }

    pub fn at(mut self, now: DateTime<Utc>) -> Self {
        self.as_of = Some(now);
        self
    }

    pub fn with_scope(mut self, scope_kind: MemoryScopeKind, scope_id: Option<String>) -> Self {
        self.scope_kind = Some(scope_kind);
        self.scope_id = scope_id;
        self
    }

    pub fn with_kind(mut self, kind: MemoryKind) -> Self {
        self.kind = Some(kind);
        self
    }

    pub fn with_status(mut self, status: MemoryStatus) -> Self {
        self.status = Some(status);
        self
    }

    pub fn validate(&self) -> Result<(), MemoryQueryError> {
        if self.text.trim().is_empty() {
            return Err(MemoryQueryError::EmptyText);
        }
        if !(1..=MAX_MEMORY_QUERY_LIMIT).contains(&self.limit) {
            return Err(MemoryQueryError::InvalidLimit);
        }
        match (&self.scope_kind, &self.scope_id) {
            (None, None) | (Some(MemoryScopeKind::Global), None) => {}
            (Some(MemoryScopeKind::Global), Some(_)) | (None, Some(_)) => {
                return Err(MemoryQueryError::InvalidScope);
            }
            (Some(_), Some(id)) if !id.trim().is_empty() => {}
            (Some(_), _) => return Err(MemoryQueryError::InvalidScope),
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryMatch {
    pub item: MemoryItem,
    pub relevance: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MemoryEmbeddingError {
    #[error("memory embedding is unavailable")]
    Unavailable,
    #[error("memory embedding input is invalid")]
    InvalidInput,
}

/// 可替换的本地 embedding 端口；默认不配置，调用方必须显式注入并处理失败回退。
#[async_trait]
pub trait MemoryEmbedder: Send + Sync + std::fmt::Debug {
    fn model_id(&self) -> &str;
    async fn embed(&self, text: &str) -> Result<Vec<f32>, MemoryEmbeddingError>;
}

#[derive(Debug, Error)]
pub enum MemoryStoreError {
    #[error(transparent)]
    InvalidItem(#[from] MemoryItemError),
    #[error(transparent)]
    InvalidQuery(#[from] MemoryQueryError),
    #[error("memory item was not found")]
    NotFound,
    #[error("memory storage is unavailable: {0}")]
    Storage(String),
}

/// 适配器必须接收调用方的 Agent DID，避免把租户隔离留给上层调用约定。
#[async_trait]
pub trait MemoryStore: Send + Sync {
    async fn upsert(&self, item: MemoryItem) -> Result<(), MemoryStoreError>;
    async fn get(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
    ) -> Result<MemoryItem, MemoryStoreError>;
    async fn search(
        &self,
        agent_did: &AgentDid,
        query: &MemoryQuery,
    ) -> Result<Vec<MemoryMatch>, MemoryStoreError>;
    /// 按状态列出当前 Agent 的记忆，用于候选确认与画像注入；limit 上限同查询上限。
    async fn list(
        &self,
        agent_did: &AgentDid,
        status: MemoryStatus,
        limit: usize,
    ) -> Result<Vec<MemoryItem>, MemoryStoreError>;
    /// 按作用域与状态列出当前 Agent 的记忆；global 作用域要求 scope_id 为 None。
    async fn list_in_scope(
        &self,
        agent_did: &AgentDid,
        scope_kind: MemoryScopeKind,
        scope_id: Option<&str>,
        status: MemoryStatus,
        limit: usize,
    ) -> Result<Vec<MemoryItem>, MemoryStoreError>;
    async fn load_memory_embedding(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
        model: &str,
    ) -> Result<Option<Vec<f32>>, MemoryStoreError>;
    async fn save_memory_embedding(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
        model: &str,
        vector: &[f32],
        now: DateTime<Utc>,
    ) -> Result<(), MemoryStoreError>;
    async fn delete(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
    ) -> Result<(), MemoryStoreError>;
    /// 删除当前 Agent 的记忆；None/None 删除全部，Some(scope) 仅删除匹配作用域。
    async fn delete_scope(
        &self,
        agent_did: &AgentDid,
        scope_kind: Option<MemoryScopeKind>,
        scope_id: Option<&str>,
    ) -> Result<usize, MemoryStoreError>;
}

/// Durable input for asynchronous long-term memory maintenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryMaintenanceRequest {
    pub agent_did: AgentDid,
    pub checkpoint_id: Uuid,
    pub summary: String,
    pub created_at: DateTime<Utc>,
}

/// A queued or completed long-term memory maintenance job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryMaintenanceJob {
    pub job_id: Uuid,
    pub request: MemoryMaintenanceRequest,
    pub state: String,
    pub attempts: u32,
}

/// Storage port used by the application to enqueue long-term memory work after a checkpoint.
#[async_trait]
pub trait MemoryMaintenanceStore: Send + Sync {
    async fn enqueue_memory_maintenance(
        &self,
        request: MemoryMaintenanceRequest,
    ) -> Result<(), MemoryStoreError>;
}

#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemorySyncError {
    #[error("sync device is revoked")]
    DeviceRevoked,
    #[error("sync transport is unavailable")]
    TransportUnavailable,
    #[error("sync payload is invalid")]
    InvalidPayload,
    #[error("sync storage is unavailable")]
    StorageUnavailable,
}

/// 选择性同步规则：项目/行程容器尚未同步前只同步全局范围，避免产生孤立作用域数据。
pub fn memory_sync_eligible(item: &MemoryItem) -> bool {
    matches!(
        item.provenance,
        MemoryProvenance::UserAuthored | MemoryProvenance::AgentConfirmed
    ) && matches!(item.scope_kind, MemoryScopeKind::Global)
        && item.sensitivity != MemorySensitivity::SecretRef
        && matches!(
            item.status,
            MemoryStatus::Active | MemoryStatus::Archived | MemoryStatus::Superseded
        )
}

/// 同步文档：正常条目携带完整 item；删除以不含正文的 tombstone 收敛。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemorySyncDocument {
    pub memory_id: MemoryId,
    pub agent_did: AgentDid,
    pub revision: u64,
    pub origin_device_id: String,
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub deleted_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub item: Option<MemoryItem>,
}

impl MemorySyncDocument {
    pub fn from_item(mut item: MemoryItem, device_id: &str) -> Self {
        item.origin_device_id = Some(device_id.to_owned());
        Self {
            memory_id: item.memory_id,
            agent_did: item.agent_did.clone(),
            revision: item.revision,
            origin_device_id: device_id.to_owned(),
            updated_at: item.updated_at,
            deleted_at: None,
            item: Some(item),
        }
    }

    pub fn tombstone(
        agent_did: AgentDid,
        memory_id: MemoryId,
        revision: u64,
        device_id: &str,
        deleted_at: DateTime<Utc>,
    ) -> Self {
        Self {
            memory_id,
            agent_did,
            revision,
            origin_device_id: device_id.to_owned(),
            updated_at: deleted_at,
            deleted_at: Some(deleted_at),
            item: None,
        }
    }

    pub fn validate(&self) -> Result<(), MemoryItemError> {
        if self.origin_device_id.trim().is_empty() {
            return Err(MemoryItemError::EmptyOriginDevice);
        }
        match (&self.deleted_at, &self.item) {
            (Some(_), None) => Ok(()),
            (None, Some(item)) => {
                if item.memory_id != self.memory_id
                    || item.agent_did != self.agent_did
                    || item.revision != self.revision
                    || item.updated_at != self.updated_at
                {
                    return Err(MemoryItemError::InvalidScope);
                }
                item.validate()
            }
            _ => Err(MemoryItemError::InvalidScope),
        }
    }

    /// 全序 LWW：时间戳优先，删除在同时间戳优先，再以 revision/设备/ID 打破平局。
    pub fn wins_over(&self, other: &Self) -> bool {
        self.order_key() > other.order_key()
    }

    fn order_key(&self) -> (DateTime<Utc>, bool, u64, &str, Uuid) {
        (
            self.updated_at,
            self.deleted_at.is_some(),
            self.revision,
            self.origin_device_id.as_str(),
            self.memory_id.into(),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemorySyncEnvelope {
    pub envelope_id: Uuid,
    pub agent_did: AgentDid,
    pub origin_device_id: String,
    pub ciphertext: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemorySyncBatch {
    pub cursor: u64,
    pub envelopes: Vec<MemorySyncEnvelope>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MemorySyncState {
    pub last_change_seq: i64,
    pub last_pull_cursor: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MemorySyncChange {
    pub seq: i64,
    pub memory_id: MemoryId,
    pub revision: u64,
    pub origin_device_id: Option<String>,
    pub changed_at: DateTime<Utc>,
    pub deleted: bool,
    pub item: Option<MemoryItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemorySyncOutboxEntry {
    pub envelope_id: Uuid,
    pub document_id: String,
    pub ciphertext: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MemorySyncReport {
    pub enqueued: usize,
    pub pushed: usize,
    pub pulled: usize,
    pub applied: usize,
    pub skipped: usize,
}

/// E2EE 与设备密钥由 M4 (#50) 提供；此处仅依赖信封级加解密端口。
pub trait MemorySyncCipher: Send + Sync {
    fn encrypt(
        &self,
        agent_did: &AgentDid,
        device_id: &str,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, MemorySyncError>;
    fn decrypt(
        &self,
        agent_did: &AgentDid,
        device_id: &str,
        ciphertext: &[u8],
    ) -> Result<Vec<u8>, MemorySyncError>;
}

/// 中继只接收和返回密文信封；设备撤销由中继/授权层拒绝。
#[async_trait]
pub trait MemorySyncTransport: Send + Sync {
    async fn push(
        &self,
        agent_did: &AgentDid,
        device_id: &str,
        envelopes: &[MemorySyncEnvelope],
    ) -> Result<(), MemorySyncError>;
    async fn pull(
        &self,
        agent_did: &AgentDid,
        device_id: &str,
        after_cursor: u64,
    ) -> Result<MemorySyncBatch, MemorySyncError>;
}

#[async_trait]
pub trait MemorySyncStore: Send + Sync {
    /// 显式开启同步触发器并回填当前可同步条目；未接入同步运行时的设备不应累积变更日志。
    async fn enable_sync(
        &self,
        agent_did: &AgentDid,
        now: DateTime<Utc>,
    ) -> Result<(), MemoryStoreError>;
    async fn sync_state(
        &self,
        agent_did: &AgentDid,
        device_id: &str,
    ) -> Result<MemorySyncState, MemoryStoreError>;
    async fn pending_sync_changes(
        &self,
        agent_did: &AgentDid,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<MemorySyncChange>, MemoryStoreError>;
    async fn enqueue_sync_outbox(
        &self,
        agent_did: &AgentDid,
        device_id: &str,
        entries: Vec<MemorySyncOutboxEntry>,
        next_change_seq: i64,
        now: DateTime<Utc>,
    ) -> Result<(), MemoryStoreError>;
    async fn pending_sync_outbox(
        &self,
        agent_did: &AgentDid,
        device_id: &str,
        limit: usize,
    ) -> Result<Vec<MemorySyncOutboxEntry>, MemoryStoreError>;
    async fn ack_sync_outbox(
        &self,
        agent_did: &AgentDid,
        device_id: &str,
        envelope_ids: &[Uuid],
        now: DateTime<Utc>,
    ) -> Result<(), MemoryStoreError>;
    async fn current_sync_document(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
    ) -> Result<Option<MemorySyncDocument>, MemoryStoreError>;
    async fn apply_remote_sync_document(
        &self,
        agent_did: &AgentDid,
        document: MemorySyncDocument,
        now: DateTime<Utc>,
    ) -> Result<(), MemoryStoreError>;
    async fn advance_sync_cursor(
        &self,
        agent_did: &AgentDid,
        device_id: &str,
        cursor: u64,
        now: DateTime<Utc>,
    ) -> Result<(), MemoryStoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    fn did() -> AgentDid {
        "did:example:agent".to_owned().try_into().unwrap()
    }

    fn item(now: DateTime<Utc>) -> MemoryItem {
        MemoryItem::new(
            did(),
            MemoryKind::Preference,
            "Window seat".to_owned(),
            MemoryProvenance::UserAuthored,
            None,
            now,
        )
        .unwrap()
    }

    #[test]
    fn sync_document_order_is_total_and_tombstones_win_ties() {
        let now = DateTime::from_timestamp(1_768_435_200, 0).unwrap();
        let item = item(now);
        let update = MemorySyncDocument::from_item(item.clone(), "device-a");
        let tombstone = MemorySyncDocument::tombstone(
            item.agent_did.clone(),
            item.memory_id,
            0,
            "device-a",
            now,
        );
        assert!(tombstone.wins_over(&update));
        assert!(!update.wins_over(&tombstone));

        let later = MemorySyncDocument::from_item(
            {
                let mut next = item.clone();
                next.updated_at = now + TimeDelta::seconds(1);
                next
            },
            "device-a",
        );
        assert!(later.wins_over(&tombstone));

        let higher_revision = MemorySyncDocument::tombstone(
            item.agent_did.clone(),
            item.memory_id,
            1,
            "device-a",
            now,
        );
        assert!(higher_revision.wins_over(&tombstone));
        let other_device = MemorySyncDocument::tombstone(
            item.agent_did.clone(),
            item.memory_id,
            1,
            "device-b",
            now,
        );
        assert!(other_device.wins_over(&higher_revision));
        assert!(!higher_revision.wins_over(&other_device));
    }

    #[test]
    fn selective_sync_eligibility_excludes_candidates_non_global_scopes_and_secret_refs() {
        let now = DateTime::from_timestamp(1_768_435_200, 0).unwrap();
        let active = item(now);
        assert!(memory_sync_eligible(&active));

        let mut candidate = active.clone();
        candidate.status = MemoryStatus::Candidate;
        candidate.provenance = MemoryProvenance::AgentInferred;
        assert!(!memory_sync_eligible(&candidate));

        for scope in [
            MemoryScopeKind::Project,
            MemoryScopeKind::Trip,
            MemoryScopeKind::Session,
        ] {
            let mut scoped = active.clone();
            scoped.scope_kind = scope;
            scoped.scope_id = Some("scope-id".to_owned());
            assert!(!memory_sync_eligible(&scoped), "{scope:?}");
        }

        let mut secret = active.clone();
        secret.sensitivity = MemorySensitivity::SecretRef;
        assert!(!memory_sync_eligible(&secret));

        let mut imported = active.clone();
        imported.provenance = MemoryProvenance::Imported;
        assert!(!memory_sync_eligible(&imported));

        let mut archived = active;
        archived.status = MemoryStatus::Archived;
        archived.provenance = MemoryProvenance::AgentConfirmed;
        assert!(memory_sync_eligible(&archived));
    }

    #[test]
    fn sync_document_validation_rejects_mismatched_and_malformed_documents() {
        let now = DateTime::from_timestamp(1_768_435_200, 0).unwrap();
        let mut document = MemorySyncDocument::from_item(item(now), "device-a");
        assert!(document.validate().is_ok());
        document.revision = 9;
        assert!(document.validate().is_err());
        let mut both = document.clone();
        both.deleted_at = Some(now);
        assert!(both.validate().is_err());
        let mut blank = document;
        blank.item = None;
        assert!(blank.validate().is_err());
    }
}
