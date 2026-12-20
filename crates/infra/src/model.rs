//! 供应商协议归一化。
//!
//! 这里是唯一允许出现供应商私有结构的位置；输出必须是 `agent_core::model` 的中性契约。
//! 归一化是纯函数：不发起网络请求、不读取凭证，解析失败只返回结构化错误码。

use agent_core::model::{
    ModelContext, ModelProvider, ModelProviderError, ModelRequest, ModelRequestIssue,
    ModelResponse, ModelResponseIssue, ModelRole, ModelStopReason, ModelToolCall,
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

/// 供应商传输边界：负责把已编码的请求发到授权端点并返回响应正文。
///
/// 传输实现必须走 M1 凭据代理：只连接已授权的端点、关闭自动重定向、不记录正文或凭证。
/// 协议适配器本身不接触网络与秘密，因此可以在没有平台凭据的测试中完整验证。
#[async_trait::async_trait]
pub trait ModelTransport: Send + Sync {
    async fn send(&self, body: Vec<u8>) -> Result<Vec<u8>, ModelTransportError>;
}

/// 传输层只暴露可映射为中性错误码的失败原因，不携带供应商正文。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ModelTransportError {
    #[error("the outbound model endpoint is unavailable")]
    Unavailable,
    #[error("the model credential is unavailable")]
    CredentialUnavailable,
}

/// chat-completions 风格适配器：负责请求编码、传输调用与响应归一化。
pub struct ChatCompletionsProvider<T> {
    transport: T,
    model: String,
}

impl<T> ChatCompletionsProvider<T> {
    pub fn new(transport: T, model: impl Into<String>) -> Self {
        Self {
            transport,
            model: model.into(),
        }
    }
}

/// 把中性请求编码成供应商私有形状。编码失败只返回结构化原因。
pub fn encode_chat_completion(
    model: &str,
    request: &ModelRequest,
) -> Result<Vec<u8>, ModelProviderError> {
    if request.messages.is_empty() {
        return Err(ModelProviderError::InvalidRequest(
            ModelRequestIssue::MissingMessages,
        ));
    }

    let mut known_calls = std::collections::BTreeSet::new();
    let mut tool_names = std::collections::BTreeSet::new();
    for (index, tool) in request.tools.iter().enumerate() {
        if tool.name.trim().is_empty() {
            return Err(ModelProviderError::InvalidRequest(
                ModelRequestIssue::EmptyToolName { index },
            ));
        }
        if !tool_names.insert(tool.name.trim().to_owned()) {
            return Err(ModelProviderError::InvalidRequest(
                ModelRequestIssue::DuplicateToolName { index },
            ));
        }
        if !tool.input_schema.is_object() {
            return Err(ModelProviderError::InvalidRequest(
                ModelRequestIssue::InvalidToolSchema { index },
            ));
        }
    }

    let mut messages = Vec::with_capacity(request.messages.len());
    for (index, message) in request.messages.iter().enumerate() {
        if message.role != ModelRole::Assistant && message.text.trim().is_empty() {
            return Err(ModelProviderError::InvalidRequest(
                ModelRequestIssue::EmptyMessage { index },
            ));
        }
        if message.role == ModelRole::Assistant
            && message.text.trim().is_empty()
            && message.tool_calls.is_empty()
        {
            return Err(ModelProviderError::InvalidRequest(
                ModelRequestIssue::EmptyMessage { index },
            ));
        }
        match message.role {
            ModelRole::Tool => {
                let call_id = message
                    .tool_call_id
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
                    .ok_or(ModelProviderError::InvalidRequest(
                        ModelRequestIssue::MissingToolCallId { index },
                    ))?;
                if !known_calls.contains(call_id) {
                    return Err(ModelProviderError::InvalidRequest(
                        ModelRequestIssue::UncorrelatedToolResult { index },
                    ));
                }
                messages.push(serde_json::json!({
                    "role": "tool",
                    "tool_call_id": call_id,
                    "content": message.text,
                }));
            }
            ModelRole::Assistant => {
                let mut encoded = serde_json::json!({
                    "role": "assistant",
                    "content": message.text,
                });
                if !message.tool_calls.is_empty() {
                    let calls =
                        encode_assistant_tool_calls(index, &message.tool_calls, &mut known_calls)?;
                    encoded["tool_calls"] = calls;
                }
                messages.push(encoded);
            }
            ModelRole::System => messages.push(serde_json::json!({
                "role": "system",
                "content": message.text,
            })),
            ModelRole::User => messages.push(serde_json::json!({
                "role": "user",
                "content": message.text,
            })),
        }
        if message.role != ModelRole::Tool && message.tool_call_id.is_some() {
            return Err(ModelProviderError::InvalidRequest(
                ModelRequestIssue::UnexpectedToolCallId { index },
            ));
        }
    }

    let mut body = serde_json::json!({
        "model": model,
        "messages": messages,
    });
    if !request.tools.is_empty() {
        body["tools"] = request
            .tools
            .iter()
            .map(|tool| {
                serde_json::json!({
                    "type": "function",
                    "function": {
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.input_schema,
                    }
                })
            })
            .collect::<Vec<_>>()
            .into();
        body["tool_choice"] = serde_json::Value::String("auto".to_owned());
    }
    serde_json::to_vec(&body).map_err(|_| {
        ModelProviderError::InvalidRequest(ModelRequestIssue::InvalidToolSchema { index: 0 })
    })
}

fn encode_assistant_tool_calls(
    message_index: usize,
    calls: &[ModelToolCall],
    known_calls: &mut std::collections::BTreeSet<String>,
) -> Result<serde_json::Value, ModelProviderError> {
    let mut encoded = Vec::with_capacity(calls.len());
    for (index, call) in calls.iter().enumerate() {
        if call.call_id.trim().is_empty() {
            return Err(ModelProviderError::InvalidRequest(
                ModelRequestIssue::MissingToolCallId {
                    index: message_index,
                },
            ));
        }
        known_calls.insert(call.call_id.clone());
        if call.name.trim().is_empty() {
            return Err(ModelProviderError::InvalidRequest(
                ModelRequestIssue::EmptyToolName { index },
            ));
        }
        let arguments = serde_json::to_string(&call.arguments).map_err(|_| {
            ModelProviderError::InvalidRequest(ModelRequestIssue::InvalidToolSchema { index })
        })?;
        encoded.push(serde_json::json!({
            "id": call.call_id,
            "type": "function",
            "function": {
                "name": call.name,
                "arguments": arguments,
            }
        }));
    }
    Ok(serde_json::Value::Array(encoded))
}

#[async_trait::async_trait]
impl<T: ModelTransport> ModelProvider for ChatCompletionsProvider<T> {
    async fn generate(
        &self,
        _context: &ModelContext,
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelProviderError> {
        let body = encode_chat_completion(&self.model, request)?;
        let response = self
            .transport
            .send(body)
            .await
            .map_err(|error| match error {
                ModelTransportError::Unavailable => ModelProviderError::ProviderUnavailable,
                ModelTransportError::CredentialUnavailable => {
                    ModelProviderError::CredentialUnavailable
                }
            })?;
        let response = String::from_utf8(response).map_err(|_| {
            ModelProviderError::InvalidResponse(ModelResponseIssue::MalformedProtocol)
        })?;
        normalize_chat_completion(&response)
    }

    fn supports_tool_calls(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod provider_tests {
    use std::sync::{Arc, Mutex};

    use agent_core::identity::{AgentDid, DeviceId, TaskId};
    use serde_json::{json, Value};

    use super::*;

    #[derive(Clone, Default)]
    struct FakeTransport {
        state: Arc<TransportState>,
    }

    #[derive(Default)]
    struct TransportState {
        sent: Mutex<Vec<Vec<u8>>>,
        response: Mutex<Option<Result<Vec<u8>, ModelTransportError>>>,
    }

    impl FakeTransport {
        fn responding(response: Value) -> Self {
            let transport = Self::default();
            *transport.state.response.lock().unwrap() =
                Some(Ok(serde_json::to_vec(&response).unwrap()));
            transport
        }

        fn failing(error: ModelTransportError) -> Self {
            let transport = Self::default();
            *transport.state.response.lock().unwrap() = Some(Err(error));
            transport
        }

        fn sent(&self) -> Vec<Vec<u8>> {
            self.state.sent.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl ModelTransport for FakeTransport {
        async fn send(&self, body: Vec<u8>) -> Result<Vec<u8>, ModelTransportError> {
            self.state.sent.lock().unwrap().push(body);
            self.state
                .response
                .lock()
                .unwrap()
                .take()
                .unwrap_or(Err(ModelTransportError::Unavailable))
        }
    }

    fn context() -> ModelContext {
        ModelContext {
            agent_did: AgentDid::try_from("did:web:local.soma".to_owned()).unwrap(),
            device_id: DeviceId::from(uuid::Uuid::from_u128(2)),
            task_id: TaskId::from(uuid::Uuid::from_u128(3)),
        }
    }

    fn user(text: &str) -> agent_core::model::ModelMessage {
        agent_core::model::ModelMessage {
            role: ModelRole::User,
            text: text.to_owned(),
            tool_call_id: None,
            tool_calls: Vec::new(),
        }
    }

    fn chat_response(content: Option<&str>, tool_calls: Option<Value>, finish: &str) -> Value {
        json!({
            "choices": [{
                "message": {"content": content, "tool_calls": tool_calls},
                "finish_reason": finish,
            }]
        })
    }

    #[tokio::test]
    async fn encodes_messages_and_tool_definitions_for_the_wire() {
        let transport = FakeTransport::responding(chat_response(Some("hi"), None, "stop"));
        let provider = ChatCompletionsProvider::new(transport.clone(), "deepseek-chat");
        let request = ModelRequest {
            messages: vec![user("hello")],
            tools: vec![agent_core::model::ModelToolDefinition {
                name: "memory_search".to_owned(),
                description: "Search memory".to_owned(),
                input_schema: json!({"type": "object"}),
            }],
        };
        let response = provider.generate(&context(), &request).await.unwrap();
        assert_eq!(response.text, "hi");

        let sent = transport.sent();
        assert_eq!(sent.len(), 1);
        let body: Value = serde_json::from_slice(&sent[0]).unwrap();
        assert_eq!(body["model"], "deepseek-chat");
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][0]["content"], "hello");
        assert_eq!(body["tools"][0]["function"]["name"], "memory_search");
        assert_eq!(body["tools"][0]["function"]["parameters"]["type"], "object");
        assert_eq!(body["tool_choice"], "auto");
    }

    #[tokio::test]
    async fn encodes_assistant_calls_and_correlated_tool_results() {
        let transport = FakeTransport::responding(chat_response(Some("done"), None, "stop"));
        let provider = ChatCompletionsProvider::new(transport.clone(), "deepseek-chat");
        let request = ModelRequest {
            messages: vec![
                user("find tea"),
                agent_core::model::ModelMessage {
                    role: ModelRole::Assistant,
                    text: String::new(),
                    tool_call_id: None,
                    tool_calls: vec![ModelToolCall {
                        call_id: "call-1".to_owned(),
                        name: "memory_search".to_owned(),
                        arguments: json!({"query": "tea"}),
                    }],
                },
                agent_core::model::ModelMessage {
                    role: ModelRole::Tool,
                    text: "Tea is preferred.".to_owned(),
                    tool_call_id: Some("call-1".to_owned()),
                    tool_calls: Vec::new(),
                },
            ],
            tools: Vec::new(),
        };
        provider.generate(&context(), &request).await.unwrap();
        let body: Value = serde_json::from_slice(&transport.sent()[0]).unwrap();
        assert_eq!(body["messages"][1]["tool_calls"][0]["id"], "call-1");
        assert_eq!(
            body["messages"][1]["tool_calls"][0]["function"]["name"],
            "memory_search"
        );
        let arguments = body["messages"][1]["tool_calls"][0]["function"]["arguments"]
            .as_str()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(arguments).unwrap(),
            json!({"query": "tea"})
        );
        assert_eq!(body["messages"][2]["role"], "tool");
        assert_eq!(body["messages"][2]["tool_call_id"], "call-1");
        assert!(body.get("tools").is_none());
    }

    #[tokio::test]
    async fn rejects_uncorrelated_tool_results_before_any_transport_call() {
        let transport = FakeTransport::responding(chat_response(Some("unused"), None, "stop"));
        let provider = ChatCompletionsProvider::new(transport.clone(), "deepseek-chat");
        let request = ModelRequest {
            messages: vec![agent_core::model::ModelMessage {
                role: ModelRole::Tool,
                text: "orphan".to_owned(),
                tool_call_id: Some("call-missing".to_owned()),
                tool_calls: Vec::new(),
            }],
            tools: Vec::new(),
        };
        assert_eq!(
            provider.generate(&context(), &request).await.unwrap_err(),
            ModelProviderError::InvalidRequest(ModelRequestIssue::UncorrelatedToolResult {
                index: 0
            })
        );
        assert!(transport.sent().is_empty());
    }

    #[tokio::test]
    async fn rejects_invalid_tool_definitions_and_messages() {
        let transport = FakeTransport::responding(chat_response(Some("unused"), None, "stop"));
        let provider = ChatCompletionsProvider::new(transport.clone(), "deepseek-chat");

        let duplicate = ModelRequest {
            messages: vec![user("hello")],
            tools: vec![
                agent_core::model::ModelToolDefinition {
                    name: "same".to_owned(),
                    description: "a".to_owned(),
                    input_schema: json!({"type": "object"}),
                },
                agent_core::model::ModelToolDefinition {
                    name: "same".to_owned(),
                    description: "b".to_owned(),
                    input_schema: json!({"type": "object"}),
                },
            ],
        };
        assert_eq!(
            provider.generate(&context(), &duplicate).await.unwrap_err(),
            ModelProviderError::InvalidRequest(ModelRequestIssue::DuplicateToolName { index: 1 })
        );

        let empty = ModelRequest {
            messages: vec![agent_core::model::ModelMessage {
                role: ModelRole::User,
                text: "  ".to_owned(),
                tool_call_id: None,
                tool_calls: Vec::new(),
            }],
            tools: Vec::new(),
        };
        assert_eq!(
            provider.generate(&context(), &empty).await.unwrap_err(),
            ModelProviderError::InvalidRequest(ModelRequestIssue::EmptyMessage { index: 0 })
        );

        let unexpected_id = ModelRequest {
            messages: vec![agent_core::model::ModelMessage {
                role: ModelRole::Assistant,
                text: "hello".to_owned(),
                tool_call_id: Some("call-1".to_owned()),
                tool_calls: Vec::new(),
            }],
            tools: Vec::new(),
        };
        assert_eq!(
            provider
                .generate(&context(), &unexpected_id)
                .await
                .unwrap_err(),
            ModelProviderError::InvalidRequest(ModelRequestIssue::UnexpectedToolCallId {
                index: 0
            })
        );
        assert!(transport.sent().is_empty());
    }

    #[tokio::test]
    async fn maps_transport_failures_without_leaking_details() {
        let unavailable = FakeTransport::failing(ModelTransportError::Unavailable);
        let provider = ChatCompletionsProvider::new(unavailable, "deepseek-chat");
        assert_eq!(
            provider
                .generate(
                    &context(),
                    &ModelRequest {
                        messages: vec![user("hi")],
                        tools: Vec::new()
                    }
                )
                .await
                .unwrap_err(),
            ModelProviderError::ProviderUnavailable
        );

        let credential = FakeTransport::failing(ModelTransportError::CredentialUnavailable);
        let provider = ChatCompletionsProvider::new(credential, "deepseek-chat");
        assert_eq!(
            provider
                .generate(
                    &context(),
                    &ModelRequest {
                        messages: vec![user("hi")],
                        tools: Vec::new()
                    }
                )
                .await
                .unwrap_err(),
            ModelProviderError::CredentialUnavailable
        );
    }

    #[tokio::test]
    async fn parses_tool_call_responses_and_rejects_malformed_bodies() {
        let transport = FakeTransport::responding(chat_response(
            None,
            Some(json!([{
                "id": "call-1",
                "function": {
                    "name": "memory_search",
                    "arguments": "{\"query\":\"tea\"}"
                }
            }])),
            "tool_calls",
        ));
        let provider = ChatCompletionsProvider::new(transport, "deepseek-chat");
        let response = provider
            .generate(
                &context(),
                &ModelRequest {
                    messages: vec![user("hi")],
                    tools: Vec::new(),
                },
            )
            .await
            .unwrap();
        assert_eq!(response.stop_reason, ModelStopReason::ToolCalls);
        assert_eq!(response.tool_calls[0].name, "memory_search");
        assert_eq!(response.tool_calls[0].arguments, json!({"query": "tea"}));

        let malformed = FakeTransport {
            state: Arc::new(TransportState {
                sent: Mutex::new(Vec::new()),
                response: Mutex::new(Some(Ok(b"not json".to_vec()))),
            }),
        };
        let provider = ChatCompletionsProvider::new(malformed, "deepseek-chat");
        assert_eq!(
            provider
                .generate(
                    &context(),
                    &ModelRequest {
                        messages: vec![user("hi")],
                        tools: Vec::new()
                    }
                )
                .await
                .unwrap_err(),
            ModelProviderError::InvalidResponse(ModelResponseIssue::MalformedProtocol)
        );
    }

    #[tokio::test]
    async fn exposes_tool_call_support() {
        let provider = ChatCompletionsProvider::new(FakeTransport::default(), "deepseek-chat");
        assert!(provider.supports_tool_calls());
    }
}
