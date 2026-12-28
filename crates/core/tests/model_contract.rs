use agent_core::model::{
    ModelMessage, ModelProviderError, ModelRequest, ModelRequestIssue, ModelResponse,
    ModelResponseIssue, ModelRole, ModelStopReason, ModelToolDefinition, ModelUsage,
};
use serde_json::{json, Value};

const FIXTURE: &str = include_str!("fixtures/model-contract-v1.json");

fn fixture() -> Value {
    serde_json::from_str(FIXTURE).unwrap()
}

fn wire<'a>(fixture: &'a Value, path: &[&str]) -> &'a str {
    let mut value = fixture;
    for key in path {
        value = value.get(*key).unwrap();
    }
    value.as_str().unwrap()
}

fn encode<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap()
}

#[test]
fn preserves_the_m0_text_wire_shapes_byte_for_byte() {
    let fixture = fixture();

    let request_wire = wire(&fixture, &["m0", "request"]);
    let request: ModelRequest = serde_json::from_str(request_wire).unwrap();
    assert_eq!(encode(&request), request_wire);

    let response_wire = wire(&fixture, &["m0", "response"]);
    let response: ModelResponse = serde_json::from_str(response_wire).unwrap();
    assert_eq!(encode(&response), response_wire);

    for (key, expected) in [
        (
            "missing_messages",
            ModelProviderError::InvalidRequest(ModelRequestIssue::MissingMessages),
        ),
        (
            "empty_message",
            ModelProviderError::InvalidRequest(ModelRequestIssue::EmptyMessage { index: 2 }),
        ),
        (
            "provider_unavailable",
            ModelProviderError::ProviderUnavailable,
        ),
        (
            "credential_unavailable",
            ModelProviderError::CredentialUnavailable,
        ),
    ] {
        let raw = wire(&fixture, &["m0", "errors", key]);
        assert_eq!(
            serde_json::from_str::<ModelProviderError>(raw).unwrap(),
            expected
        );
        assert_eq!(encode(&expected), raw);
    }
}

#[test]
fn decodes_legacy_text_responses_with_defaults() {
    let response: ModelResponse = serde_json::from_str(r#"{"text":"Welcome"}"#).unwrap();
    assert_eq!(
        response,
        ModelResponse {
            reasoning: String::new(),
            text: "Welcome".into(),
            tool_calls: vec![],
            stop_reason: ModelStopReason::EndTurn,
            usage: None,
        }
    );
    assert!(response.tool_calls.is_empty());
}

#[test]
fn omits_optional_fields_for_text_only_values() {
    let fixture = fixture();
    let request = ModelRequest {
        messages: vec![ModelMessage {
            role: ModelRole::User,
            text: "Hello".into(),
            tool_call_id: None,
            tool_calls: vec![],
        }],
        tools: vec![],
        max_tokens: None,
    };
    assert_eq!(encode(&request), wire(&fixture, &["m0", "request"]));

    let response = ModelResponse {
        reasoning: String::new(),
        text: "Welcome".into(),
        tool_calls: vec![],
        stop_reason: ModelStopReason::EndTurn,
        usage: None,
    };
    assert_eq!(encode(&response), wire(&fixture, &["m0", "response"]));
}

#[test]
fn round_trips_structured_tool_traffic() {
    let fixture = fixture();

    let request_wire = wire(&fixture, &["structured", "request"]);
    let request: ModelRequest = serde_json::from_str(request_wire).unwrap();
    assert_eq!(
        serde_json::to_value(&request).unwrap(),
        serde_json::from_str::<Value>(request_wire).unwrap()
    );
    assert_eq!(request.tools.len(), 1);
    assert_eq!(request.tools[0].name, "get_weather");
    assert!(request.tools[0].input_schema.is_object());

    let assistant_wire = wire(&fixture, &["structured", "assistant_tool_message"]);
    let assistant: ModelMessage = serde_json::from_str(assistant_wire).unwrap();
    assert_eq!(assistant.role, ModelRole::Assistant);
    assert_eq!(assistant.text, "");
    assert_eq!(assistant.tool_calls[0].call_id, "call_1");
    assert_eq!(assistant.tool_calls[0].arguments, json!({"city": "Paris"}));
    assert_eq!(encode(&assistant), assistant_wire);

    let tool_wire = wire(&fixture, &["structured", "tool_result_message"]);
    let tool: ModelMessage = serde_json::from_str(tool_wire).unwrap();
    assert_eq!(tool.role, ModelRole::Tool);
    assert_eq!(tool.tool_call_id.as_deref(), Some("call_1"));
    assert!(tool.tool_calls.is_empty());
    assert_eq!(encode(&tool), tool_wire);

    let response_wire = wire(&fixture, &["structured", "response"]);
    let response: ModelResponse = serde_json::from_str(response_wire).unwrap();
    assert_eq!(response.stop_reason, ModelStopReason::ToolCalls);
    assert_eq!(response.text, "");
    assert_eq!(response.tool_calls[0].name, "get_weather");
    assert_eq!(encode(&response), response_wire);
}

#[test]
fn encodes_stop_reason_wire_names() {
    for (reason, expected) in [
        (ModelStopReason::EndTurn, None),
        (ModelStopReason::ToolCalls, Some(json!("tool_calls"))),
        (ModelStopReason::MaxTokens, Some(json!("max_tokens"))),
        (
            ModelStopReason::ContentFilter,
            Some(json!("content_filter")),
        ),
    ] {
        let response = ModelResponse {
            reasoning: String::new(),
            text: "x".into(),
            tool_calls: vec![],
            stop_reason: reason,
            usage: None,
        };
        let encoded = serde_json::to_value(&response).unwrap();
        match expected {
            None => assert_eq!(encoded, json!({"text": "x"})),
            Some(name) => {
                assert_eq!(encoded, json!({"text": "x", "stop_reason": name}));
                assert_eq!(
                    serde_json::from_value::<ModelResponse>(encoded)
                        .unwrap()
                        .stop_reason,
                    reason
                );
            }
        }
    }
    assert!(serde_json::from_value::<ModelResponse>(
        json!({"text": "x", "stop_reason": "unknown_reason"})
    )
    .is_err());
}

#[test]
fn emits_structured_response_errors() {
    let fixture = fixture();
    for (key, expected) in [
        (
            "invalid_response",
            ModelProviderError::InvalidResponse(ModelResponseIssue::MalformedProtocol),
        ),
        (
            "invalid_response_arguments",
            ModelProviderError::InvalidResponse(ModelResponseIssue::MalformedArguments {
                index: 0,
            }),
        ),
        (
            "unsupported_capability",
            ModelProviderError::UnsupportedCapability,
        ),
    ] {
        let raw = wire(&fixture, &["structured", "errors", key]);
        assert_eq!(encode(&expected), raw);
        assert_eq!(
            serde_json::from_str::<ModelProviderError>(raw).unwrap(),
            expected
        );
    }
}

#[test]
fn round_trips_every_response_issue_wire_name() {
    for issue in [
        ModelResponseIssue::MalformedProtocol,
        ModelResponseIssue::UnsupportedStopReason,
        ModelResponseIssue::EmptyCallId { index: 0 },
        ModelResponseIssue::EmptyToolName { index: 1 },
        ModelResponseIssue::MalformedArguments { index: 2 },
        ModelResponseIssue::NonObjectArguments { index: 3 },
        ModelResponseIssue::DuplicateCallId { index: 4 },
        ModelResponseIssue::MissingToolCalls,
        ModelResponseIssue::UnexpectedToolCalls,
        ModelResponseIssue::TruncatedToolCalls,
    ] {
        let error = ModelProviderError::InvalidResponse(issue);
        let encoded = serde_json::to_value(error).unwrap();
        assert_eq!(
            serde_json::from_value::<ModelProviderError>(encoded).unwrap(),
            error
        );
    }
}

#[test]
fn round_trips_every_request_issue_wire_name() {
    for issue in [
        ModelRequestIssue::MissingMessages,
        ModelRequestIssue::EmptyMessage { index: 0 },
        ModelRequestIssue::EmptyToolName { index: 1 },
        ModelRequestIssue::DuplicateToolName { index: 2 },
        ModelRequestIssue::InvalidToolSchema { index: 3 },
        ModelRequestIssue::MissingToolCallId { index: 4 },
        ModelRequestIssue::UnexpectedToolCallId { index: 5 },
        ModelRequestIssue::UncorrelatedToolResult { index: 6 },
    ] {
        let error = ModelProviderError::InvalidRequest(issue);
        let encoded = serde_json::to_value(error).unwrap();
        assert_eq!(
            serde_json::from_value::<ModelProviderError>(encoded).unwrap(),
            error
        );
    }
}

#[test]
fn tool_definitions_serialize_as_a_request_scoped_list() {
    // tools 是请求级声明，不进入任何持久结构；序列化顺序与字段名是对外契约。
    let definition = ModelToolDefinition {
        name: "get_weather".into(),
        description: "Read the current weather".into(),
        input_schema: json!({"type": "object"}),
    };
    let encoded = serde_json::to_value(&definition).unwrap();
    assert_eq!(encoded["name"], json!("get_weather"));
    assert_eq!(encoded["description"], json!("Read the current weather"));
    assert_eq!(encoded["input_schema"], json!({"type": "object"}));
    assert_eq!(
        serde_json::from_value::<ModelToolDefinition>(encoded).unwrap(),
        definition
    );
}

#[test]
fn encodes_optional_usage_and_max_tokens_without_changing_legacy_shapes() {
    let request = ModelRequest {
        messages: vec![ModelMessage {
            role: ModelRole::User,
            text: "Hello".into(),
            tool_call_id: None,
            tool_calls: vec![],
        }],
        tools: vec![],
        max_tokens: Some(512),
    };
    let encoded = serde_json::to_value(&request).unwrap();
    assert_eq!(encoded["max_tokens"], json!(512));
    assert_eq!(
        serde_json::from_value::<ModelRequest>(encoded).unwrap(),
        request
    );

    let response = ModelResponse {
        reasoning: String::new(),
        text: "Welcome".into(),
        tool_calls: vec![],
        stop_reason: ModelStopReason::EndTurn,
        usage: Some(ModelUsage {
            prompt_tokens: 120,
            completion_tokens: 8,
        }),
    };
    let encoded = serde_json::to_value(&response).unwrap();
    assert_eq!(
        serde_json::from_value::<ModelResponse>(encoded).unwrap(),
        response
    );

    let legacy: ModelResponse = serde_json::from_str(r#"{"text":"Welcome","usage":null}"#).unwrap();
    assert_eq!(legacy.usage, None);
}

#[test]
fn serializes_context_overflow_as_a_stable_error_code() {
    let overflow = ModelProviderError::ContextOverflow;
    assert_eq!(
        serde_json::to_string(&overflow).unwrap(),
        r#"{"code":"context_overflow"}"#
    );
    assert_eq!(
        serde_json::from_str::<ModelProviderError>(r#"{"code":"context_overflow"}"#).unwrap(),
        overflow
    );
}

#[test]
fn serializes_response_too_large_as_a_stable_error_code() {
    let error = ModelProviderError::ResponseTooLarge;
    assert_eq!(
        serde_json::to_string(&error).unwrap(),
        r#"{"code":"response_too_large"}"#
    );
    assert_eq!(
        serde_json::from_str::<ModelProviderError>(r#"{"code":"response_too_large"}"#).unwrap(),
        error
    );
}
