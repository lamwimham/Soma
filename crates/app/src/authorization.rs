//! Agent 循环的授权端口。
//!
//! 循环只依赖这个窄接口；M1 网关落地后由宿主提供实现，并可整体移动到 `agent-core`。
//! 端口在每次出站模型请求和每次工具调用前被询问，未授权时循环不会触达供应商或工具。

use agent_core::conversation::ToolOutcome;
use agent_core::identity::{AgentDid, ConversationId, DeviceId, ExecutionId, TaskId};
use agent_core::model::ModelRequest;
use agent_core::security::{ActionId, DataScope};
use agent_core::skill::SkillMetadata;
use async_trait::async_trait;
use thiserror::Error;

/// 授权端口返回稳定、可映射为工具错误码的拒绝原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum AuthorizationError {
    #[error("outbound action was denied")]
    Denied,
    #[error("authorization has expired")]
    Expired,
    #[error("authorization was revoked")]
    Revoked,
    #[error("authorization service is unavailable")]
    Unavailable,
}

/// 一次出站模型请求的授权事实。请求内容作为事实传入，授权实现不得修改它。
#[derive(Debug)]
pub struct ModelRequestAuthorization<'a> {
    pub agent_did: &'a AgentDid,
    pub device_id: DeviceId,
    pub task_id: TaskId,
    pub conversation_id: ConversationId,
    pub execution_id: ExecutionId,
    pub data_scope: DataScope,
    pub request: &'a ModelRequest,
}

/// 一次工具调用的授权事实。`skill` 仅在 `load_skill` 已解析出目录元数据时提供。
#[derive(Debug)]
pub struct ToolCallAuthorization<'a> {
    pub agent_did: &'a AgentDid,
    pub device_id: DeviceId,
    pub task_id: TaskId,
    pub conversation_id: ConversationId,
    pub execution_id: ExecutionId,
    pub call_id: &'a str,
    pub tool: &'a str,
    /// 工具目录声明的策略动作身份；宿主据此构造动作事实，不再按名称硬编码。
    pub action: &'a ActionId,
    /// 动作事实使用的资源引用，例如 `memory/query` 或 `skill/catalog`。
    pub resource: &'a str,
    pub arguments: &'a serde_json::Value,
    pub skill: Option<&'a SkillMetadata>,
}

#[async_trait]
pub trait AgentAuthorizer: Send + Sync {
    async fn authorize_model_request(
        &self,
        facts: ModelRequestAuthorization<'_>,
    ) -> Result<(), AuthorizationError>;

    async fn authorize_tool_call(
        &self,
        facts: ToolCallAuthorization<'_>,
    ) -> Result<(), AuthorizationError>;

    /// 已派发工具的结果上报；实现可据此写入执行结果审计。默认无操作。
    async fn record_tool_outcome(
        &self,
        _facts: ToolCallAuthorization<'_>,
        _outcome: &ToolOutcome,
    ) -> Result<(), AuthorizationError> {
        Ok(())
    }
}
