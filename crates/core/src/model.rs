use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::identity::{AgentDid, DeviceId, TaskId};

/// 由宿主提供的执行关联信息。适配器应仅发送模型服务所需的字段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelContext {
    pub agent_did: AgentDid,
    pub device_id: DeviceId,
    pub task_id: TaskId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelRequest {
    pub messages: Vec<ModelMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelMessage {
    pub role: ModelRole,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    System,
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelResponse {
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum ModelRequestIssue {
    MissingMessages,
    EmptyMessage { index: usize },
}

/// 对外仅传安全的错误码与结构化参数，不携带供应商错误正文或凭证。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(tag = "code", content = "details", rename_all = "snake_case")]
pub enum ModelProviderError {
    #[error("invalid model request")]
    InvalidRequest(ModelRequestIssue),
    #[error("model provider is unavailable")]
    ProviderUnavailable,
    #[error("model provider credential is unavailable")]
    CredentialUnavailable,
}

#[async_trait]
pub trait ModelProvider: Send + Sync {
    async fn generate(
        &self,
        context: &ModelContext,
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelProviderError>;
}
