//! 本地审计契约：安全事件、规范记录与可验证哈希链。
//!
//! 审计事件只承载稳定的引用、决策/原因码和结果，不承载提示词、请求正文、凭证或
//! 供应商原始报文。记录以版本化规范编码串联哈希链；存储与校验在适配器边界实现。
//! 保留、删除与导出策略属于后续 M1 生命周期任务。

use std::num::NonZeroU64;

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

use crate::hook::{HookOutcome as HookRunOutcome, HookPoint};
use crate::identity::{AgentDid, ConversationId, DeviceId, ExecutionId, TaskId, UserId};
use crate::security::grants::GrantId;
use crate::security::{ActionId, PolicyDecision, PolicyReason, PreparedAction};

/// 记录格式版本。改变字段语义或哈希输入时必须提升并保留旧版本读取路径。
pub const AUDIT_RECORD_VERSION: u8 = 1;
/// 规范化哈希输入的域分隔串，避免与其它摘要共用输入空间。
pub const AUDIT_HASH_DOMAIN: &str = "soma.audit.record.v1";
/// 空链的前驱哈希：64 个小写零。
pub const GENESIS_PREVIOUS_HASH: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";
/// 单页查询上限，避免无界读取本地审计。
pub const MAX_AUDIT_PAGE: u32 = 100;
const MAX_CODE_LEN: usize = 64;
const SHA256_HEX_LEN: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AuditEventError {
    #[error("audit record version is not supported")]
    UnsupportedVersion,
    #[error("audit sequence must be positive")]
    InvalidSequence,
    #[error("audit hash is not a lowercase SHA-256 hex digest")]
    InvalidHash,
    #[error("audit action binding is not a lowercase SHA-256 hex digest")]
    InvalidBinding,
    #[error("audit code contains unsupported characters")]
    InvalidCode,
    #[error("audit event failed validation")]
    InvalidEvent,
    #[error("audit event could not be encoded")]
    EncodingFailed,
}

/// 稳定的原因/结果码，只允许小写标识符字符，避免把自由文本带进审计。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AuditCode(String);

impl AuditCode {
    pub fn new(value: impl Into<String>) -> Result<Self, AuditEventError> {
        let value = value.into();
        if value.is_empty()
            || value.len() > MAX_CODE_LEN
            || !value.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
            })
        {
            return Err(AuditEventError::InvalidCode);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for AuditCode {
    type Error = AuditEventError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<AuditCode> for String {
    fn from(value: AuditCode) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditApprovalOutcome {
    Approved,
    Rejected,
    Cancelled,
    Expired,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditCredentialOutcome {
    Resolved,
    Denied,
    Expired,
    Revoked,
    Unavailable,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditExecutionOutcome {
    Succeeded,
    Failed,
    Denied,
    Cancelled,
    TimedOut,
    Unknown,
}

/// 用户 hook 的处理器种类；审计只记录种类，不记录命令、参数或输出。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditHookHandlerKind {
    Command,
    Http,
}

impl AuditHookHandlerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::Http => "http",
        }
    }
}

/// 事件主体：只记录 ERD 的标识引用。设备或任务在纯本地事件中可以为空。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditSubject {
    pub owner: UserId,
    pub agent_did: AgentDid,
    pub device: Option<DeviceId>,
    pub task: Option<TaskId>,
}

impl AuditSubject {
    /// 从已准备动作派生主体。参数与绑定由调用方另行传入关联信息。
    pub fn for_action(action: &PreparedAction) -> Self {
        let context = &action.facts().context;
        Self {
            owner: context.owner,
            agent_did: context.agent_did.clone(),
            device: Some(context.device),
            task: Some(context.task),
        }
    }
}

/// 关联标识：把策略、审批、授权和执行事件连到同一个动作或回合。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditCorrelation {
    pub request_id: Option<Uuid>,
    pub attempt_id: Option<Uuid>,
    pub execution_id: Option<ExecutionId>,
    pub conversation_id: Option<ConversationId>,
    pub action_id: Option<ActionId>,
    pub action_binding_sha256: Option<String>,
}

impl AuditCorrelation {
    /// 从已准备动作派生关联信息，并带上已验证绑定摘要。
    pub fn for_action(action: &PreparedAction) -> Self {
        let context = &action.facts().context;
        Self {
            request_id: Some(context.request_id),
            attempt_id: Some(context.attempt_id),
            execution_id: None,
            conversation_id: None,
            action_id: Some(action.facts().action_id.clone()),
            action_binding_sha256: Some(action.binding().sha256().to_owned()),
        }
    }

    fn validate(&self) -> Result<(), AuditEventError> {
        if let Some(binding) = &self.action_binding_sha256 {
            validate_sha256_hex(binding, AuditEventError::InvalidBinding)?;
        }
        Ok(())
    }
}

/// 审计事件正文。变体与 M1 内核实际产生的事件一一对应。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "details", rename_all = "snake_case")]
pub enum AuditEventBody {
    PolicyDecision {
        decision: PolicyDecision,
        reason: PolicyReason,
        policy_revision: NonZeroU64,
    },
    ApprovalOutcome {
        outcome: AuditApprovalOutcome,
        evidence_id: Option<Uuid>,
        expires_at: Option<DateTime<Utc>>,
        max_uses: Option<u8>,
    },
    GrantIssued {
        grant_id: GrantId,
        evidence_id: Uuid,
        expires_at: DateTime<Utc>,
        max_uses: u8,
    },
    GrantUsed {
        grant_id: GrantId,
        use_number: u8,
    },
    GrantRevoked {
        grant_id: GrantId,
    },
    DeviceRevoked {
        device: DeviceId,
    },
    /// 凭证边界只记录不透明引用和结果，绝不记录秘密或带凭证的 URL/头。
    CredentialOutcome {
        outcome: AuditCredentialOutcome,
        credential_id: Option<Uuid>,
    },
    ExecutionOutcome {
        outcome: AuditExecutionOutcome,
        code: AuditCode,
    },
    PolicyChanged {
        revision: NonZeroU64,
    },
    /// MCP 能力引用：只记录来源、版本与能力标识，不记录 URL、头或内容。
    McpCapability {
        server_id: String,
        server_name: String,
        server_version: String,
        capability_kind: String,
        name: String,
    },
    /// 用户与插件 hook 的单次运行结果：事件、处理器种类、结果、稳定码与耗时。
    /// `http` 处理器额外记录目标 HTTPS 端点；不记录命令、参数、请求/响应正文或拒绝理由文本。
    HookOutcome {
        event: HookPoint,
        handler: AuditHookHandlerKind,
        outcome: HookRunOutcome,
        code: AuditCode,
        duration_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        destination: Option<String>,
    },
}

impl AuditEventBody {
    /// 稳定的存储列取值；新增变体时同步扩展。
    pub fn kind(&self) -> &'static str {
        match self {
            Self::PolicyDecision { .. } => "policy_decision",
            Self::ApprovalOutcome { .. } => "approval_outcome",
            Self::GrantIssued { .. } => "grant_issued",
            Self::GrantUsed { .. } => "grant_used",
            Self::GrantRevoked { .. } => "grant_revoked",
            Self::DeviceRevoked { .. } => "device_revoked",
            Self::CredentialOutcome { .. } => "credential_outcome",
            Self::ExecutionOutcome { .. } => "execution_outcome",
            Self::PolicyChanged { .. } => "policy_changed",
            Self::McpCapability { .. } => "mcp_capability",
            Self::HookOutcome { .. } => "hook_outcome",
        }
    }

    fn validate(&self) -> Result<(), AuditEventError> {
        match self {
            Self::ApprovalOutcome { max_uses, .. } => {
                if max_uses.is_some_and(|uses| uses == 0) {
                    return Err(AuditEventError::InvalidEvent);
                }
            }
            Self::GrantIssued { max_uses, .. } if *max_uses == 0 => {
                return Err(AuditEventError::InvalidEvent);
            }
            Self::GrantUsed { use_number, .. } if *use_number == 0 => {
                return Err(AuditEventError::InvalidEvent);
            }
            _ => {}
        }
        Ok(())
    }
}

/// 一条已记录的安全事件。时间由存储侧可信时钟写入，UTC。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEvent {
    pub event_id: Uuid,
    pub recorded_at: DateTime<Utc>,
    pub subject: AuditSubject,
    pub correlation: AuditCorrelation,
    pub body: AuditEventBody,
}

impl AuditEvent {
    pub fn new(
        event_id: Uuid,
        recorded_at: DateTime<Utc>,
        subject: AuditSubject,
        correlation: AuditCorrelation,
        body: AuditEventBody,
    ) -> Result<Self, AuditEventError> {
        if event_id.is_nil() {
            return Err(AuditEventError::InvalidEvent);
        }
        let event = Self {
            event_id,
            recorded_at,
            subject,
            correlation,
            body,
        };
        event.validate()?;
        Ok(event)
    }

    /// 重新校验反序列化得到的事件；存储读取路径在信任内容前调用。
    pub fn validate(&self) -> Result<(), AuditEventError> {
        if self.event_id.is_nil() {
            return Err(AuditEventError::InvalidEvent);
        }
        AgentDid::try_from(self.subject.agent_did.as_str().to_owned())
            .map_err(|_| AuditEventError::InvalidEvent)?;
        self.correlation.validate()?;
        self.body.validate()?;
        Ok(())
    }
}

/// 待写入事件：ID 与时间由存储侧生成，调用方只提供安全的结构化字段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEventDraft {
    pub subject: AuditSubject,
    pub correlation: AuditCorrelation,
    pub body: AuditEventBody,
}

/// 版本化规范记录。`previous_hash` 与 `hash` 都是小写 SHA-256 十六进制。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditRecord {
    pub version: u8,
    pub seq: u64,
    pub event: AuditEvent,
    pub previous_hash: String,
    pub hash: String,
}

impl AuditRecord {
    /// 计算并封装记录摘要。`previous_hash` 必须是已提交前驱的哈希或创世值。
    pub fn seal(
        version: u8,
        seq: u64,
        event: AuditEvent,
        previous_hash: &str,
    ) -> Result<Self, AuditEventError> {
        event.validate()?;
        let hash = compute_record_hash(version, seq, &event, previous_hash)?;
        Ok(Self {
            version,
            seq,
            event,
            previous_hash: previous_hash.to_owned(),
            hash,
        })
    }

    /// 重算摘要，用于读取或校验时发现内容被改写。
    pub fn recompute_hash(&self) -> Result<String, AuditEventError> {
        compute_record_hash(self.version, self.seq, &self.event, &self.previous_hash)
    }

    pub fn hash_matches(&self) -> bool {
        self.recompute_hash().is_ok_and(|hash| hash == self.hash)
    }
}

/// 规范化摘要：同一记录在任何适配器中得到相同哈希。
pub fn compute_record_hash(
    version: u8,
    seq: u64,
    event: &AuditEvent,
    previous_hash: &str,
) -> Result<String, AuditEventError> {
    if version != AUDIT_RECORD_VERSION {
        return Err(AuditEventError::UnsupportedVersion);
    }
    if seq == 0 {
        return Err(AuditEventError::InvalidSequence);
    }
    validate_sha256_hex(previous_hash, AuditEventError::InvalidHash)?;

    // 域分隔 + 定长版本/序号 + 结构化事件 + 前驱哈希，全部进入同一规范输入。
    #[derive(Serialize)]
    struct HashInput<'a> {
        domain: &'static str,
        version: u8,
        seq: u64,
        event: &'a AuditEvent,
        previous_hash: &'a str,
    }

    let bytes = serde_json::to_vec(&HashInput {
        domain: AUDIT_HASH_DOMAIN,
        version,
        seq,
        event,
        previous_hash,
    })
    .map_err(|_| AuditEventError::EncodingFailed)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn validate_sha256_hex(value: &str, error: AuditEventError) -> Result<(), AuditEventError> {
    if value.len() != SHA256_HEX_LEN
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(error);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditQueryError {
    #[error("audit page limit is out of range")]
    InvalidLimit,
}

/// 按 Agent 范围查询审计。关联过滤只缩小范围，不会跨 Agent 读取。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditQuery {
    pub agent_did: AgentDid,
    pub after_seq: Option<u64>,
    pub limit: u32,
    pub request_id: Option<Uuid>,
    pub execution_id: Option<ExecutionId>,
    pub action_id: Option<ActionId>,
}

impl AuditQuery {
    pub fn new(agent_did: AgentDid, limit: u32) -> Result<Self, AuditQueryError> {
        if limit == 0 || limit > MAX_AUDIT_PAGE {
            return Err(AuditQueryError::InvalidLimit);
        }
        Ok(Self {
            agent_did,
            after_seq: None,
            limit,
            request_id: None,
            execution_id: None,
            action_id: None,
        })
    }

    pub fn after_seq(mut self, seq: u64) -> Self {
        self.after_seq = Some(seq);
        self
    }

    pub fn for_request(mut self, request_id: Uuid) -> Self {
        self.request_id = Some(request_id);
        self
    }

    pub fn for_execution(mut self, execution_id: ExecutionId) -> Self {
        self.execution_id = Some(execution_id);
        self
    }

    pub fn for_action(mut self, action_id: ActionId) -> Self {
        self.action_id = Some(action_id);
        self
    }
}

/// 外部保存的可信检查点。用于发现检查点之后的截断或分叉。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditCheckpoint {
    pub record_count: u64,
    pub head_hash: String,
}

impl AuditCheckpoint {
    pub fn new(record_count: u64, head_hash: impl Into<String>) -> Result<Self, AuditEventError> {
        let checkpoint = Self {
            record_count,
            head_hash: head_hash.into(),
        };
        validate_sha256_hex(&checkpoint.head_hash, AuditEventError::InvalidHash)?;
        Ok(checkpoint)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditCheckpointStatus {
    NotProvided,
    Matched,
}

/// 校验结果。检查点存在时返回 `Matched`，只在链与检查点一致时成功。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditVerification {
    pub record_count: u64,
    pub head_hash: String,
    pub checkpoint: AuditCheckpointStatus,
}

/// 本地链完整性失败。只暴露序号，不携带事件内容。
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditIntegrity {
    #[error("audit record {seq} hash does not match its content")]
    HashMismatch { seq: u64 },
    #[error("audit record {seq} does not link to the previous head")]
    BrokenLink { seq: u64 },
    #[error("audit sequence expected {expected} but found {found}")]
    SequenceGap { expected: u64, found: u64 },
    #[error("audit log is truncated: checkpoint expected {expected} records but found {found}")]
    Truncated { expected: u64, found: u64 },
    #[error("audit head does not match the trusted checkpoint")]
    CheckpointHeadMismatch,
    #[error("audit record {seq} cannot be decoded")]
    Malformed { seq: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditStoreError {
    #[error("audit storage is unavailable")]
    Unavailable,
    #[error("trusted time is unavailable")]
    ClockUnavailable,
    #[error("audit event is invalid")]
    InvalidEvent,
    #[error("audit query is invalid")]
    InvalidQuery,
    #[error("audit integrity check failed: {0}")]
    Integrity(AuditIntegrity),
}

/// 强制写入端口：返回成功即表示记录已在本地持久提交。
pub trait AuditSink: Send + Sync {
    fn append(&self, draft: AuditEventDraft) -> Result<AuditRecord, AuditStoreError>;
}

/// 读取与校验端口。查询始终以 Agent 标识为范围。
pub trait AuditStore: AuditSink {
    fn query(&self, query: &AuditQuery) -> Result<Vec<AuditRecord>, AuditStoreError>;
    fn checkpoint(&self) -> Result<AuditCheckpoint, AuditStoreError>;
    fn verify(
        &self,
        checkpoint: Option<&AuditCheckpoint>,
    ) -> Result<AuditVerification, AuditStoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn did(value: &str) -> AgentDid {
        AgentDid::try_from(value.to_owned()).unwrap()
    }

    fn subject() -> AuditSubject {
        AuditSubject {
            owner: UserId::from(Uuid::from_u128(1)),
            agent_did: did("did:web:agent.example"),
            device: Some(DeviceId::from(Uuid::from_u128(2))),
            task: Some(TaskId::from(Uuid::from_u128(3))),
        }
    }

    fn event(seq_hint: u128) -> AuditEvent {
        AuditEvent::new(
            Uuid::from_u128(seq_hint),
            DateTime::from_timestamp(1_800_000_000, 0).unwrap(),
            subject(),
            AuditCorrelation {
                request_id: Some(Uuid::from_u128(10)),
                attempt_id: Some(Uuid::from_u128(11)),
                execution_id: Some(ExecutionId::from(Uuid::from_u128(12))),
                conversation_id: Some(ConversationId::from(Uuid::from_u128(13))),
                action_id: Some(ActionId::try_from("model.invoke".to_owned()).unwrap()),
                action_binding_sha256: Some("a".repeat(64)),
            },
            AuditEventBody::ExecutionOutcome {
                outcome: AuditExecutionOutcome::Succeeded,
                code: AuditCode::new("completed").unwrap(),
            },
        )
        .unwrap()
    }

    #[test]
    fn seals_a_deterministic_versioned_chain() {
        let first =
            AuditRecord::seal(AUDIT_RECORD_VERSION, 1, event(100), GENESIS_PREVIOUS_HASH).unwrap();
        let same =
            AuditRecord::seal(AUDIT_RECORD_VERSION, 1, event(100), GENESIS_PREVIOUS_HASH).unwrap();
        assert_eq!(first, same);
        assert_eq!(first.hash.len(), SHA256_HEX_LEN);
        assert!(first.hash_matches());

        let second = AuditRecord::seal(AUDIT_RECORD_VERSION, 2, event(101), &first.hash).unwrap();
        assert_eq!(second.previous_hash, first.hash);
        assert_ne!(second.hash, first.hash);
    }

    #[test]
    fn rejects_malformed_versions_sequences_hashes_and_codes() {
        assert!(matches!(
            AuditRecord::seal(AUDIT_RECORD_VERSION + 1, 1, event(1), GENESIS_PREVIOUS_HASH),
            Err(AuditEventError::UnsupportedVersion)
        ));
        assert!(matches!(
            AuditRecord::seal(AUDIT_RECORD_VERSION, 0, event(1), GENESIS_PREVIOUS_HASH),
            Err(AuditEventError::InvalidSequence)
        ));
        assert!(matches!(
            AuditRecord::seal(AUDIT_RECORD_VERSION, 1, event(1), "abc"),
            Err(AuditEventError::InvalidHash)
        ));
        assert!(matches!(
            AuditCheckpoint::new(1, "XYZ"),
            Err(AuditEventError::InvalidHash)
        ));
        assert!(AuditCode::new("Mixed Case").is_err());
        assert!(AuditCode::new("x".repeat(MAX_CODE_LEN + 1)).is_err());
        assert!(AuditCode::new("tool_failed").is_ok());
        assert!(AuditQuery::new(did("did:web:agent.example"), 0).is_err());
        assert!(AuditQuery::new(did("did:web:agent.example"), MAX_AUDIT_PAGE + 1).is_err());
    }

    #[test]
    fn rejects_unsafe_event_fields_before_they_can_be_stored() {
        let invalid = AuditEvent::new(
            Uuid::from_u128(1),
            DateTime::from_timestamp(1_800_000_000, 0).unwrap(),
            subject(),
            AuditCorrelation {
                action_binding_sha256: Some("sk-secret".to_owned()),
                ..AuditCorrelation::default()
            },
            AuditEventBody::PolicyChanged {
                revision: NonZeroU64::new(1).unwrap(),
            },
        );
        assert!(matches!(invalid, Err(AuditEventError::InvalidBinding)));

        let zero_use = AuditEvent::new(
            Uuid::from_u128(2),
            DateTime::from_timestamp(1_800_000_000, 0).unwrap(),
            subject(),
            AuditCorrelation::default(),
            AuditEventBody::GrantUsed {
                grant_id: GrantId::from(Uuid::from_u128(3)),
                use_number: 0,
            },
        );
        assert!(matches!(zero_use, Err(AuditEventError::InvalidEvent)));

        let nil = AuditEvent::new(
            Uuid::nil(),
            DateTime::from_timestamp(1_800_000_000, 0).unwrap(),
            subject(),
            AuditCorrelation::default(),
            AuditEventBody::PolicyChanged {
                revision: NonZeroU64::new(1).unwrap(),
            },
        );
        assert!(matches!(nil, Err(AuditEventError::InvalidEvent)));
    }

    #[test]
    fn event_kinds_are_stable_storage_values() {
        let cases = [
            (
                AuditEventBody::PolicyDecision {
                    decision: PolicyDecision::Allow,
                    reason: PolicyReason::AllowedByPolicy,
                    policy_revision: NonZeroU64::new(1).unwrap(),
                },
                "policy_decision",
            ),
            (
                AuditEventBody::GrantUsed {
                    grant_id: GrantId::from(Uuid::from_u128(1)),
                    use_number: 1,
                },
                "grant_used",
            ),
            (
                AuditEventBody::CredentialOutcome {
                    outcome: AuditCredentialOutcome::Resolved,
                    credential_id: Some(Uuid::from_u128(9)),
                },
                "credential_outcome",
            ),
            (
                AuditEventBody::HookOutcome {
                    event: HookPoint::PreToolUse,
                    handler: AuditHookHandlerKind::Command,
                    outcome: HookRunOutcome::Denied,
                    code: AuditCode::new("hook_denied").unwrap(),
                    duration_ms: 12,
                    destination: None,
                },
                "hook_outcome",
            ),
        ];
        for (body, kind) in cases {
            assert_eq!(body.kind(), kind);
        }
        let command = AuditEventBody::HookOutcome {
            event: HookPoint::PreToolUse,
            handler: AuditHookHandlerKind::Command,
            outcome: HookRunOutcome::Ok,
            code: AuditCode::new("ok").unwrap(),
            duration_ms: 4,
            destination: None,
        };
        assert!(serde_json::to_value(&command).unwrap()["details"]
            .get("destination")
            .is_none());
        let http = AuditEventBody::HookOutcome {
            event: HookPoint::PreToolUse,
            handler: AuditHookHandlerKind::Http,
            outcome: HookRunOutcome::Denied,
            code: AuditCode::new("hook_denied").unwrap(),
            duration_ms: 7,
            destination: Some("https://api.example.test/hooks".to_owned()),
        };
        assert_eq!(
            serde_json::to_value(&http).unwrap()["details"]["destination"],
            "https://api.example.test/hooks"
        );
        assert_eq!(
            serde_json::from_value::<AuditEventBody>(serde_json::json!({
                "kind": "hook_outcome",
                "details": {
                    "event": "pre_tool_use",
                    "handler": "command",
                    "outcome": "ok",
                    "code": "ok",
                    "duration_ms": 4
                }
            }))
            .unwrap(),
            command
        );
    }
}

/// 单次本地导出的记录上限。超过时提示用户缩小范围，而不是无界占用内存。
pub const MAX_EXPORT_RECORDS: usize = 10_000;

/// M1 本地保留策略。达到上限只提示用户导出并显式清除，不自动裁剪哈希链。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuditRetentionPolicy {
    pub max_records: u64,
    pub max_age: TimeDelta,
}

impl Default for AuditRetentionPolicy {
    fn default() -> Self {
        Self {
            max_records: 100_000,
            max_age: TimeDelta::days(90),
        }
    }
}

impl AuditRetentionPolicy {
    pub fn new(max_records: u64, max_age: TimeDelta) -> Result<Self, AuditEventError> {
        if max_records == 0 || max_age <= TimeDelta::zero() {
            return Err(AuditEventError::InvalidEvent);
        }
        Ok(Self {
            max_records,
            max_age,
        })
    }

    /// 记录数或最早记录年龄任一超限即提示维护；不会自动删除任何记录。
    pub fn exceeded(&self, status: &AuditRetentionStatus, now: DateTime<Utc>) -> bool {
        status.record_count > self.max_records
            || status
                .oldest_recorded_at
                .is_some_and(|oldest| now - oldest > self.max_age)
    }
}

/// 保留维护所需的本地状态。字节数包含主库与 WAL 的当前大小。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditRetentionStatus {
    pub record_count: u64,
    pub head_hash: String,
    pub oldest_recorded_at: Option<DateTime<Utc>>,
    pub estimated_bytes: u64,
}

/// 只统计当前 Agent 的导出范围，但链证明属于整条本地链。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditChainAttestation {
    pub checkpoint: AuditCheckpoint,
    pub verification: AuditVerification,
}

/// 版本化导出文档。记录已按 Agent 范围过滤；链证明说明导出时的整链校验结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditExportDocument {
    pub schema_version: u8,
    pub agent_did: AgentDid,
    pub generated_at: DateTime<Utc>,
    pub records: Vec<AuditRecord>,
    pub chain: AuditChainAttestation,
}

impl AuditExportDocument {
    pub fn new(
        agent_did: AgentDid,
        generated_at: DateTime<Utc>,
        records: Vec<AuditRecord>,
        chain: AuditChainAttestation,
    ) -> Result<Self, AuditEventError> {
        if records.len() > MAX_EXPORT_RECORDS {
            return Err(AuditEventError::InvalidEvent);
        }
        if records
            .iter()
            .any(|record| record.event.subject.agent_did != agent_did)
        {
            return Err(AuditEventError::InvalidEvent);
        }
        Ok(Self {
            schema_version: 1,
            agent_did,
            generated_at,
            records,
            chain,
        })
    }
}

/// 用户操作的本地审计生命周期端口。应用层只通过宿主调用，不注册 Agent 工具能力。
pub trait AuditLifecycle: AuditStore {
    fn retention_status(&self) -> Result<AuditRetentionStatus, AuditStoreError>;
    /// 整条本地链一次性删除。部分删除会破坏哈希链，因此不支持按条裁剪。
    fn erase_all(&self) -> Result<(), AuditStoreError>;
}
