//! 上下文 token 估算：保守、确定性、无需 tokenizer 依赖。
//!
//! 供应商未返回 usage 时用作触发与保留预算；估算偏向上界，避免低估导致请求超窗。

use agent_core::model::{ModelMessage, ModelRequest};

const MESSAGE_OVERHEAD_TOKENS: usize = 4;
const TOOL_CALL_OVERHEAD_TOKENS: usize = 8;
const TOOL_DEFINITION_OVERHEAD_TOKENS: usize = 8;

/// 保守估算文本 token：ASCII 每 4 字符 1 token，非 ASCII 每字符 1 token。
pub fn estimate_text_tokens(text: &str) -> usize {
    let mut ascii = 0usize;
    let mut non_ascii = 0usize;
    for character in text.chars() {
        if character.is_ascii() {
            ascii = ascii.saturating_add(1);
        } else {
            non_ascii = non_ascii.saturating_add(1);
        }
    }
    ascii.div_ceil(4).saturating_add(non_ascii)
}

/// 估算一条模型消息的 token，包括角色/消息开销与结构化工具调用。
pub fn estimate_message_tokens(message: &ModelMessage) -> usize {
    let mut tokens = MESSAGE_OVERHEAD_TOKENS.saturating_add(estimate_text_tokens(&message.text));
    if let Some(call_id) = &message.tool_call_id {
        tokens = tokens
            .saturating_add(2)
            .saturating_add(estimate_text_tokens(call_id));
    }
    for call in &message.tool_calls {
        tokens = tokens
            .saturating_add(TOOL_CALL_OVERHEAD_TOKENS)
            .saturating_add(estimate_text_tokens(&call.call_id))
            .saturating_add(estimate_text_tokens(&call.name));
        if let Ok(arguments) = serde_json::to_string(&call.arguments) {
            tokens = tokens.saturating_add(estimate_text_tokens(&arguments));
        }
    }
    tokens
}

/// 估算整个模型请求（消息与工具声明）的 token。
pub fn estimate_request_tokens(request: &ModelRequest) -> usize {
    let mut tokens = 0usize;
    for message in &request.messages {
        tokens = tokens.saturating_add(estimate_message_tokens(message));
    }
    for tool in &request.tools {
        tokens = tokens
            .saturating_add(TOOL_DEFINITION_OVERHEAD_TOKENS)
            .saturating_add(estimate_text_tokens(&tool.name))
            .saturating_add(estimate_text_tokens(&tool.description));
        if let Ok(schema) = serde_json::to_string(&tool.input_schema) {
            tokens = tokens.saturating_add(estimate_text_tokens(&schema));
        }
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_core::model::{ModelRole, ModelToolCall, ModelToolDefinition};
    use serde_json::json;

    fn text_message(role: ModelRole, text: &str) -> ModelMessage {
        ModelMessage {
            role,
            text: text.to_owned(),
            tool_call_id: None,
            tool_calls: Vec::new(),
        }
    }

    #[test]
    fn estimates_ascii_and_non_ascii_text_conservatively() {
        assert_eq!(estimate_text_tokens(""), 0);
        assert_eq!(estimate_text_tokens("abc"), 1);
        assert_eq!(estimate_text_tokens("abcd"), 1);
        assert_eq!(estimate_text_tokens("abcde"), 2);
        // 每个中文字符单独按 1 token 计，避免按字节低估。
        assert_eq!(estimate_text_tokens("你好"), 2);
        assert_eq!(estimate_text_tokens("hello你好"), 2 + 2);
    }

    #[test]
    fn counts_message_overhead_and_tool_calls() {
        let plain = text_message(ModelRole::User, "hi");
        let baseline = estimate_message_tokens(&plain);
        assert!(baseline >= MESSAGE_OVERHEAD_TOKENS + 1);

        let mut with_tool = plain.clone();
        with_tool.role = ModelRole::Assistant;
        with_tool.text.clear();
        with_tool.tool_calls = vec![ModelToolCall {
            call_id: "call_1".to_owned(),
            name: "memory_search".to_owned(),
            arguments: json!({"query": "tea"}),
        }];
        assert!(estimate_message_tokens(&with_tool) > baseline);

        let tool_result = ModelMessage {
            role: ModelRole::Tool,
            text: "{\"kind\":\"result\"}".to_owned(),
            tool_call_id: Some("call_1".to_owned()),
            tool_calls: Vec::new(),
        };
        assert!(estimate_message_tokens(&tool_result) > MESSAGE_OVERHEAD_TOKENS);
    }

    #[test]
    fn counts_tool_definitions_and_scales_with_request_content() {
        let request = ModelRequest {
            messages: vec![text_message(ModelRole::User, "Hello")],
            tools: Vec::new(),
            max_tokens: None,
        };
        let without_tools = estimate_request_tokens(&request);
        let mut with_tools = request;
        with_tools.tools.push(ModelToolDefinition {
            name: "write_file".to_owned(),
            description: "Create or replace a UTF-8 text file inside the workspace.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"],
            }),
        });
        assert!(estimate_request_tokens(&with_tools) > without_tools);

        with_tools.messages[0].text.push_str(&"x".repeat(400));
        assert!(estimate_request_tokens(&with_tools) > without_tools + 80);
    }
}
