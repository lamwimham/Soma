use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use super::policy::{PolicyEvaluation, RiskLevel};
use super::{ActionBinding, PolicyDecision, PreparedAction};

const CHALLENGE_VERSION: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalError {
    #[error("the current policy does not require L2 approval for this action")]
    IneligibleAction,
    #[error("approval lifetime is invalid")]
    InvalidLifetime,
    #[error("approval use count must be positive")]
    InvalidUseCount,
    #[error("approval no longer matches the prepared action")]
    ActionChanged,
    #[error("approval time is unavailable or moved backwards")]
    ClockUnavailable,
    #[error("the approval challenge has expired")]
    Expired,
    #[error("evidence was not supplied")]
    MissingEvidence,
    #[error("evidence does not verify")]
    InvalidEvidence,
    #[error("approval was cancelled")]
    Cancelled,
    #[error("the user rejected approval")]
    Rejected,
    #[error("trusted verification is unavailable")]
    VerifierUnavailable,
    #[error("approval challenge could not be encoded")]
    EncodingFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationFailure {
    InvalidEvidence,
    Cancelled,
    Rejected,
    Unavailable,
}

impl From<VerificationFailure> for ApprovalError {
    fn from(failure: VerificationFailure) -> Self {
        match failure {
            VerificationFailure::InvalidEvidence => Self::InvalidEvidence,
            VerificationFailure::Cancelled => Self::Cancelled,
            VerificationFailure::Rejected => Self::Rejected,
            VerificationFailure::Unavailable => Self::VerifierUnavailable,
        }
    }
}

#[async_trait]
pub trait ApprovalVerifier: Send + Sync {
    /// 平台适配器校验签名、现场用户验证及动作主体，成功时只返回可审计的证据引用。
    async fn verify(
        &self,
        input: &ApprovalChallenge<'_>,
        evidence: &[u8],
    ) -> Result<Uuid, VerificationFailure>;
}

pub struct ApprovalChallenge<'a> {
    action: &'a PreparedAction,
    nonce: Uuid,
    issued_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    max_uses: u8,
}

impl<'a> ApprovalChallenge<'a> {
    pub fn new(
        action: &'a PreparedAction,
        policy: &PolicyEvaluation,
        issued_at: DateTime<Utc>,
        lifetime: TimeDelta,
    ) -> Result<Self, ApprovalError> {
        Self::new_with_uses(action, policy, issued_at, lifetime, 1)
    }

    pub fn new_with_uses(
        action: &'a PreparedAction,
        policy: &PolicyEvaluation,
        issued_at: DateTime<Utc>,
        lifetime: TimeDelta,
        max_uses: u8,
    ) -> Result<Self, ApprovalError> {
        check_policy(action, policy)?;
        if max_uses == 0 {
            return Err(ApprovalError::InvalidUseCount);
        }
        let expires_at = issued_at
            .checked_add_signed(lifetime)
            .filter(|expiry| *expiry > issued_at)
            .ok_or(ApprovalError::InvalidLifetime)?;
        Ok(Self {
            action,
            nonce: Uuid::new_v4(),
            issued_at,
            expires_at,
            max_uses,
        })
    }

    /// 可信界面从同一动作读取目标、数据范围及效果参数，避免展示与执行分离。
    pub fn action(&self) -> &'a PreparedAction {
        self.action
    }

    pub fn nonce(&self) -> Uuid {
        self.nonce
    }

    pub fn version(&self) -> u8 {
        CHALLENGE_VERSION
    }

    pub fn expires_at(&self) -> DateTime<Utc> {
        self.expires_at
    }

    pub fn max_uses(&self) -> u8 {
        self.max_uses
    }

    pub fn signing_bytes(&self) -> Result<Vec<u8>, ApprovalError> {
        // 动作摘要已覆盖全部执行事实。签名域、随机数和时间窗口用于区分每次挑战。
        serde_json::to_vec(&(
            "soma.l2_approval",
            CHALLENGE_VERSION,
            self.action.binding(),
            self.nonce,
            self.max_uses,
            self.issued_at,
            self.expires_at,
        ))
        .map_err(|_| ApprovalError::EncodingFailed)
    }

    pub async fn verify(
        self,
        current_action: &PreparedAction,
        current_policy: &PolicyEvaluation,
        evidence: &[u8],
        verifier: &dyn ApprovalVerifier,
        clock: impl Fn() -> Option<DateTime<Utc>> + Send,
    ) -> Result<VerifiedApproval, ApprovalError> {
        if self.action.binding() != current_action.binding() {
            return Err(ApprovalError::ActionChanged);
        }
        check_policy(current_action, current_policy)?;
        let started_at = self.check_time(&clock, self.issued_at)?;
        if evidence.is_empty() {
            return Err(ApprovalError::MissingEvidence);
        }
        let evidence_id = verifier.verify(&self, evidence).await?;
        // 平台验证可能跨过到期时间。时钟失败或回退时拒绝交接。
        let verified_at = self.check_time(&clock, started_at)?;
        Ok(VerifiedApproval {
            nonce: self.nonce,
            evidence_id,
            verified_at,
            expires_at: self.expires_at,
            max_uses: self.max_uses,
            binding: self.action.binding().clone(),
        })
    }

    fn check_time(
        &self,
        clock: &impl Fn() -> Option<DateTime<Utc>>,
        earliest: DateTime<Utc>,
    ) -> Result<DateTime<Utc>, ApprovalError> {
        let now = clock()
            .filter(|now| *now >= earliest)
            .ok_or(ApprovalError::ClockUnavailable)?;
        if now >= self.expires_at {
            return Err(ApprovalError::Expired);
        }
        Ok(now)
    }
}

pub(super) fn check_policy(
    action: &PreparedAction,
    policy: &PolicyEvaluation,
) -> Result<(), ApprovalError> {
    if policy.binding() != action.binding()
        || policy.policy_revision() != Some(action.facts().policy_revision)
        || policy.risk() != Some(RiskLevel::L2)
        || policy.decision() != PolicyDecision::RequireApproval
    {
        return Err(ApprovalError::IneligibleAction);
    }
    Ok(())
}

/// 授权存储签发时须在同一事务内终结随机数，并复核绑定、到期时间和当前策略。
pub struct VerifiedApproval {
    nonce: Uuid,
    evidence_id: Uuid,
    verified_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    max_uses: u8,
    binding: ActionBinding,
}

impl VerifiedApproval {
    pub fn nonce(&self) -> Uuid {
        self.nonce
    }

    pub fn evidence_id(&self) -> Uuid {
        self.evidence_id
    }

    pub fn verified_at(&self) -> DateTime<Utc> {
        self.verified_at
    }

    pub fn expires_at(&self) -> DateTime<Utc> {
        self.expires_at
    }

    pub fn max_uses(&self) -> u8 {
        self.max_uses
    }

    pub fn binding(&self) -> &ActionBinding {
        &self.binding
    }
}
