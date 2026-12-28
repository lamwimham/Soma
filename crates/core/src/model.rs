use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::conversation::ToolOutcome;
use crate::identity::{AgentDid, DeviceId, TaskId};

/// 由宿主提供的执行关联信息。适配器应仅发送模型服务所需的字段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelContext {
    pub agent_did: AgentDid,
    pub device_id: DeviceId,
    pub task_id: TaskId,
    /// 本次模型调用的响应字节预算；适配器必须在读取和累积阶段执行该上限。
    pub max_response_bytes: usize,
}

/// 一次模型调用的输入。
///
/// 兼容性不变量：`tools` 只在本次请求提供工具时出现；未提供工具时字段省略，
/// 因此 M0 的纯文本请求仍逐字节保持 `{"messages":[...]}` 形状。
/// `max_tokens` 同理按需出现，用于约束压缩摘要等场景的输出长度。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelRequest {
    pub messages: Vec<ModelMessage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ModelToolDefinition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
}

/// 供应商报告的本次请求 token 用量；缺失表示未报告。
///
/// 仅用于上下文预算锚点，不参与授权或审计正文。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelUsage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
}

/// 本次请求作用域内的工具声明。它不是持久注册表；调用方只提供当前可用工具。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelToolDefinition {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
}

/// 对话历史中的一条消息。
///
/// 兼容性不变量：`tool_call_id` 与 `tool_calls` 只在工具调用流量中出现，
/// 纯文本消息仍逐字节保持 `{"role":...,"text":...}` 形状。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelMessage {
    pub role: ModelRole,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ModelToolCall>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    System,
    User,
    Assistant,
    /// 工具执行结果消息，通过 `tool_call_id` 关联此前 assistant 消息中的调用。
    Tool,
}

/// 模型要求执行的一次工具调用。参数是未执行、未校验的 JSON 值。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelToolCall {
    pub call_id: String,
    pub name: String,
    pub arguments: serde_json::Value,
}

/// 模型停止生成的原因。
///
/// 兼容性不变量：`EndTurn` 是默认值且不序列化，纯文本响应仍保持 `{"text":"..."}`。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelStopReason {
    #[default]
    EndTurn,
    ToolCalls,
    MaxTokens,
    ContentFilter,
}

fn is_end_turn(reason: &ModelStopReason) -> bool {
    matches!(reason, ModelStopReason::EndTurn)
}

/// 一次模型输出：文本、零或多个结构化工具调用，以及停止原因。
///
/// `text` 始终序列化（纯工具调用时为空串）；新增字段一律默认省略，
/// 以维持 M0 的 `{"text":"..."}` 形状。`arguments` 保持原样，绝不由文本推断。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelResponse {
    pub text: String,
    /// 供应商单独返回的推理文本；只用于展示与持久化，不写回模型上下文。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ModelToolCall>,
    #[serde(default, skip_serializing_if = "is_end_turn")]
    pub stop_reason: ModelStopReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<ModelUsage>,
}

/// 供应商请求违反中性契约时的结构化原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum ModelRequestIssue {
    MissingMessages,
    EmptyMessage {
        index: usize,
    },
    /// 工具定义名称为空或仅含空白。
    EmptyToolName {
        index: usize,
    },
    DuplicateToolName {
        index: usize,
    },
    /// 工具输入 schema 必须是 JSON object。
    InvalidToolSchema {
        index: usize,
    },
    /// `role=tool` 的消息缺少关联调用 ID。
    MissingToolCallId {
        index: usize,
    },
    /// 非 `role=tool` 的消息携带了关联调用 ID。
    UnexpectedToolCallId {
        index: usize,
    },
    /// 工具结果无法关联到更早出现的 assistant 工具调用。
    UncorrelatedToolResult {
        index: usize,
    },
}

/// 供应商输出违反中性契约时的结构化原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum ModelResponseIssue {
    /// 供应商信封、`choices` 或 `message` 缺失或不可解析。
    MalformedProtocol,
    /// `finish_reason` 不在已知映射内。
    UnsupportedStopReason,
    EmptyCallId {
        index: usize,
    },
    EmptyToolName {
        index: usize,
    },
    /// 参数字符串在协议层无法解析，或解析后不是 JSON object。
    MalformedArguments {
        index: usize,
    },
    /// 中性契约要求工具参数是 JSON object。
    NonObjectArguments {
        index: usize,
    },
    DuplicateCallId {
        index: usize,
    },
    /// 停止原因声明有工具调用，但响应未提供任何调用。
    MissingToolCalls,
    /// 停止原因不允许工具调用，但响应携带了调用。
    UnexpectedToolCalls,
    /// 输出因长度上限被截断，调用不可执行。
    TruncatedToolCalls,
}

/// 对外仅传安全的错误码与结构化参数，不携带供应商错误正文或凭证。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(tag = "code", content = "details", rename_all = "snake_case")]
pub enum ModelProviderError {
    #[error("invalid model request")]
    InvalidRequest(ModelRequestIssue),
    #[error("model provider returned an invalid response")]
    InvalidResponse(ModelResponseIssue),
    #[error("model provider is unavailable")]
    ProviderUnavailable,
    #[error("model provider credential is unavailable")]
    CredentialUnavailable,
    #[error("model provider does not support the requested capability")]
    UnsupportedCapability,
    #[error("model context window is exhausted")]
    ContextOverflow,
    #[error("model response exceeded the configured byte budget")]
    ResponseTooLarge,
}

/// 接收模型文本与工具生命周期实时事件的观察者。
///
/// 回调在模型请求与工具执行路径中触发，实现必须快速返回且不得阻塞执行。
/// 实时事件只用于展示；最终消息与工具结果仍以提交的历史为准。
pub trait ModelStreamObserver: Send + Sync {
    /// 每一次新的模型调用开始前调用，用于清理上一轮未提交的临时文本。
    fn on_round_started(&self) {}

    /// 追加一段供应商单独返回的推理文本增量。
    fn on_reasoning_delta(&self, _delta: &str) {}

    /// 追加一段已经确认属于 assistant 的文本增量。
    fn on_text_delta(&self, delta: &str);

    /// 工具调用开始执行或即将被校验/拒绝；用于展示运行中的工具行。
    fn on_tool_started(&self, _call_id: &str, _name: &str) {}

    /// 工具调用得到最终结果（含校验失败或未执行）；不携带原始结果正文。
    fn on_tool_finished(
        &self,
        _call_id: &str,
        _name: &str,
        _outcome: &ToolOutcome,
        _duration_ms: Option<u64>,
    ) {
    }
}

#[async_trait]
pub trait ModelProvider: Send + Sync {
    async fn generate(
        &self,
        context: &ModelContext,
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelProviderError>;

    /// 可选的流式生成。默认实现只在完整响应返回后交付一次文本，保持旧适配器兼容。
    /// 返回增量前先校验响应字节预算，超限时不得向观察者发送任何增量。
    async fn generate_stream(
        &self,
        context: &ModelContext,
        request: &ModelRequest,
        observer: &dyn ModelStreamObserver,
    ) -> Result<ModelResponse, ModelProviderError> {
        let response = self.generate(context, request).await?;
        let exceeds_budget = serde_json::to_vec(&response)
            .map(|encoded| encoded.len() > context.max_response_bytes)
            .unwrap_or(true);
        if exceeds_budget {
            return Err(ModelProviderError::ResponseTooLarge);
        }
        if !response.reasoning.is_empty() {
            observer.on_reasoning_delta(&response.reasoning);
        }
        if !response.text.is_empty() {
            observer.on_text_delta(&response.text);
        }
        Ok(response)
    }

    /// 默认不支持工具调用；纯文本适配器无需实现此方法。
    fn supports_tool_calls(&self) -> bool {
        false
    }
}
