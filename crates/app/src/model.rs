use std::collections::HashSet;

use agent_core::model::{
    ModelContext, ModelProvider, ModelProviderError, ModelRequest, ModelRequestIssue,
    ModelResponse, ModelResponseIssue, ModelRole, ModelStopReason,
};

/// 在调用供应商前校验通用输入，并在返回后校验中性响应契约。
/// 宿主须在进入用例前建立身份并授权出站操作。
pub async fn generate_reply(
    provider: &dyn ModelProvider,
    context: &ModelContext,
    request: &ModelRequest,
) -> Result<ModelResponse, ModelProviderError> {
    validate_request(request)?;
    // 能力门放在请求校验之后：无效请求始终报告输入问题，且不触达供应商。
    if !request.tools.is_empty() && !provider.supports_tool_calls() {
        return Err(ModelProviderError::UnsupportedCapability);
    }
    let response = provider.generate(context, request).await?;
    validate_response(&response)?;
    Ok(response)
}

fn invalid_request(issue: ModelRequestIssue) -> ModelProviderError {
    ModelProviderError::InvalidRequest(issue)
}

fn invalid_response(issue: ModelResponseIssue) -> ModelProviderError {
    ModelProviderError::InvalidResponse(issue)
}

fn validate_request(request: &ModelRequest) -> Result<(), ModelProviderError> {
    if request.messages.is_empty() {
        return Err(invalid_request(ModelRequestIssue::MissingMessages));
    }

    for (index, message) in request.messages.iter().enumerate() {
        match message.role {
            ModelRole::Tool => {
                if message
                    .tool_call_id
                    .as_deref()
                    .is_none_or(|call_id| call_id.trim().is_empty())
                {
                    return Err(invalid_request(ModelRequestIssue::MissingToolCallId {
                        index,
                    }));
                }
            }
            _ => {
                if message.tool_call_id.is_some() {
                    return Err(invalid_request(ModelRequestIssue::UnexpectedToolCallId {
                        index,
                    }));
                }
            }
        }
        // assistant 消息可以只带工具调用而没有文本；其它消息必须携带非空白文本。
        let may_be_empty = message.role == ModelRole::Assistant && !message.tool_calls.is_empty();
        if message.text.trim().is_empty() && !may_be_empty {
            return Err(invalid_request(ModelRequestIssue::EmptyMessage { index }));
        }
    }

    // 工具结果只能关联到“更早”出现的 assistant 工具调用，避免把乱序或伪造结果送入执行。
    let mut known_calls = HashSet::new();
    for (index, message) in request.messages.iter().enumerate() {
        match message.role {
            ModelRole::Assistant => {
                known_calls.extend(message.tool_calls.iter().map(|call| call.call_id.as_str()));
            }
            ModelRole::Tool => {
                let call_id = message.tool_call_id.as_deref().unwrap_or_default();
                if !known_calls.contains(call_id) {
                    return Err(invalid_request(ModelRequestIssue::UncorrelatedToolResult {
                        index,
                    }));
                }
            }
            _ => {}
        }
    }

    // tools 仅在本次请求作用域内有效：名称唯一，且 input schema 必须是 object。
    let mut names = HashSet::new();
    for (index, tool) in request.tools.iter().enumerate() {
        if tool.name.trim().is_empty() {
            return Err(invalid_request(ModelRequestIssue::EmptyToolName { index }));
        }
        if !names.insert(tool.name.as_str()) {
            return Err(invalid_request(ModelRequestIssue::DuplicateToolName {
                index,
            }));
        }
        if !tool.input_schema.is_object() {
            return Err(invalid_request(ModelRequestIssue::InvalidToolSchema {
                index,
            }));
        }
    }
    Ok(())
}

fn validate_response(response: &ModelResponse) -> Result<(), ModelProviderError> {
    // 只校验结构化调用；assistant 文本始终是数据，绝不解析为工具参数。
    let mut call_ids = HashSet::new();
    for (index, call) in response.tool_calls.iter().enumerate() {
        if call.call_id.trim().is_empty() {
            return Err(invalid_response(ModelResponseIssue::EmptyCallId { index }));
        }
        if call.name.trim().is_empty() {
            return Err(invalid_response(ModelResponseIssue::EmptyToolName {
                index,
            }));
        }
        if !call.arguments.is_object() {
            return Err(invalid_response(ModelResponseIssue::NonObjectArguments {
                index,
            }));
        }
        if !call_ids.insert(call.call_id.as_str()) {
            return Err(invalid_response(ModelResponseIssue::DuplicateCallId {
                index,
            }));
        }
    }

    // 停止原因必须与调用集合一致：缺失、多余或截断的调用都不能进入执行路径。
    let has_calls = !response.tool_calls.is_empty();
    match (response.stop_reason, has_calls) {
        (ModelStopReason::ToolCalls, false) => {
            Err(invalid_response(ModelResponseIssue::MissingToolCalls))
        }
        (ModelStopReason::MaxTokens, true) => {
            Err(invalid_response(ModelResponseIssue::TruncatedToolCalls))
        }
        (ModelStopReason::EndTurn | ModelStopReason::ContentFilter, true) => {
            Err(invalid_response(ModelResponseIssue::UnexpectedToolCalls))
        }
        _ => Ok(()),
    }
}
