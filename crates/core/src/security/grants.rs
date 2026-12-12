use std::num::NonZeroU64;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::identity::DeviceId;

use super::approval::{check_policy, VerifiedApproval};
use super::policy::PolicyEvaluation;
use super::{ActionPlugin, PreparedAction};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GrantId(Uuid);

impl From<Uuid> for GrantId {
    fn from(value: Uuid) -> Self {
        Self(value)
    }
}

impl From<GrantId> for Uuid {
    fn from(value: GrantId) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantError {
    #[error("the action or current policy does not match this grant")]
    ScopeMismatch,
    #[error("the grant store policy revision is missing or stale")]
    StalePolicy,
    #[error("the approval nonce or execution attempt has been finalized")]
    AlreadyIssued,
    #[error("the grant was not found")]
    GrantNotFound,
    #[error("approval or grant has expired")]
    Expired,
    #[error("the grant, device, or artifact has been revoked")]
    Revoked,
    #[error("the grant has already been consumed")]
    Exhausted,
    #[error("trusted time is unavailable or moved backwards")]
    ClockUnavailable,
    #[error("grant storage is unavailable")]
    StorageUnavailable,
}

/// 执行入口每次重新评估 L2 策略。同一个授权不能用于不同绑定或绕过策略。
pub struct GrantAccess<'a>(&'a PreparedAction);

impl<'a> GrantAccess<'a> {
    pub fn new(
        action: &'a PreparedAction,
        evaluation: &PolicyEvaluation,
    ) -> Result<Self, GrantError> {
        check_policy(action, evaluation).map_err(|_| GrantError::ScopeMismatch)?;
        Ok(Self(action))
    }

    pub fn action(&self) -> &'a PreparedAction {
        self.0
    }
}

pub struct GrantIssuance<'a> {
    access: GrantAccess<'a>,
    approval: VerifiedApproval,
}

impl<'a> GrantIssuance<'a> {
    pub fn new(access: GrantAccess<'a>, approval: VerifiedApproval) -> Result<Self, GrantError> {
        if access.action().binding() != approval.binding() {
            return Err(GrantError::ScopeMismatch);
        }
        Ok(Self { access, approval })
    }

    pub fn access(&self) -> &GrantAccess<'a> {
        &self.access
    }

    pub fn nonce(&self) -> Uuid {
        self.approval.nonce()
    }

    pub fn evidence_id(&self) -> Uuid {
        self.approval.evidence_id()
    }

    pub fn expires_at(&self) -> DateTime<Utc> {
        self.approval.expires_at()
    }

    pub fn max_uses(&self) -> u8 {
        self.approval.max_uses()
    }

    pub fn verified_at(&self) -> DateTime<Utc> {
        self.approval.verified_at()
    }
}

/// 成功消费只对应本次执行；存储失败和不确定提交都须拒绝执行。
pub trait GrantStore: Send + Sync {
    fn activate_policy(&self, revision: NonZeroU64) -> Result<(), GrantError>;
    fn issue(&self, issuance: &GrantIssuance<'_>) -> Result<GrantId, GrantError>;
    fn consume(&self, grant: GrantId, access: &GrantAccess<'_>) -> Result<(), GrantError>;
    fn revoke_grant(&self, grant: GrantId) -> Result<(), GrantError>;
    fn revoke_device(&self, device: DeviceId) -> Result<(), GrantError>;
    fn revoke_artifact(&self, artifact: &ActionPlugin) -> Result<(), GrantError>;
}
