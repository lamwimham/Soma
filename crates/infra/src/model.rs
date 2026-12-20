//! 供应商协议归一化。
//!
//! 这里是唯一允许出现供应商私有结构的位置；输出必须是 `agent_core::model` 的中性契约。
//! 归一化是纯函数：不发起网络请求、不读取凭证，解析失败只返回结构化错误码。

use agent_core::model::{
    ModelProviderError, ModelResponse, ModelResponseIssue, ModelStopReason, ModelToolCall,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct ChatCompletionResponse {
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    message: Message,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct Message {
    content: Option<String>,
    tool_calls: Option<Vec<ToolCall>>,
}

#[derive(Deserialize)]
struct ToolCall {
    id: Option<String>,
    function: Option<FunctionCall>,
}

#[derive(Deserialize)]
struct FunctionCall {
    name: Option<String>,
    arguments: Option<String>,
}

fn invalid_response(issue: ModelResponseIssue) -> ModelProviderError {
    ModelProviderError::InvalidResponse(issue)
}

/// 将 chat-completions 风格响应体归一化为中性 `ModelResponse`。
///
/// 供应商原始正文可能包含私密数据，因此解析失败的错误只携带结构化原因，不携带正文。
pub fn normalize_chat_completion(body: &str) -> Result<ModelResponse, ModelProviderError> {
    let envelope: ChatCompletionResponse = serde_json::from_str(body)
        .map_err(|_| invalid_response(ModelResponseIssue::MalformedProtocol))?;
    let choice = envelope
        .choices
        .into_iter()
        .next()
        .ok_or_else(|| invalid_response(ModelResponseIssue::MalformedProtocol))?;

    let stop_reason = match choice.finish_reason.as_deref() {
        // 旧供应商可能省略 finish_reason；缺少时按正常结束处理以保持兼容。
        None | Some("stop") => ModelStopReason::EndTurn,
        Some("tool_calls") => ModelStopReason::ToolCalls,
        Some("length") => ModelStopReason::MaxTokens,
        Some("content_filter") => ModelStopReason::ContentFilter,
        Some(_) => return Err(invalid_response(ModelResponseIssue::UnsupportedStopReason)),
    };

    let text = choice.message.content.unwrap_or_default();
    let raw_calls = choice.message.tool_calls.unwrap_or_default();
    let mut tool_calls = Vec::with_capacity(raw_calls.len());
    for (index, raw_call) in raw_calls.into_iter().enumerate() {
        let call_id = raw_call.id.unwrap_or_default();
        if call_id.trim().is_empty() {
            return Err(invalid_response(ModelResponseIssue::EmptyCallId { index }));
        }
        let function = raw_call
            .function
            .ok_or_else(|| invalid_response(ModelResponseIssue::EmptyToolName { index }))?;
        let name = function.name.unwrap_or_default();
        if name.trim().is_empty() {
            return Err(invalid_response(ModelResponseIssue::EmptyToolName {
                index,
            }));
        }
        let arguments = match function.arguments {
            // 缺失参数按空 object 处理；供应商必须提供可解析的 JSON object 字符串。
            None => serde_json::json!({}),
            Some(raw) => {
                let value: serde_json::Value = serde_json::from_str(&raw).map_err(|_| {
                    invalid_response(ModelResponseIssue::MalformedArguments { index })
                })?;
                if !value.is_object() {
                    return Err(invalid_response(ModelResponseIssue::MalformedArguments {
                        index,
                    }));
                }
                value
            }
        };
        tool_calls.push(ModelToolCall {
            call_id,
            name,
            arguments,
        });
    }

    Ok(ModelResponse {
        text,
        tool_calls,
        stop_reason,
    })
}
