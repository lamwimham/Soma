use agent_core::model::{
    ModelProviderError, ModelResponse, ModelResponseIssue, ModelStopReason, ModelToolCall,
};
use agent_infra::model::normalize_chat_completion;
use serde_json::json;

fn invalid_issue(body: &str) -> ModelResponseIssue {
    match normalize_chat_completion(body) {
        Err(ModelProviderError::InvalidResponse(issue)) => issue,
        other => panic!("expected an invalid response, got {other:?}"),
    }
}

fn assert_issue(body: &str, expected: ModelResponseIssue) {
    assert_eq!(invalid_issue(body), expected, "{body}");
}

#[test]
fn normalizes_text_completions_to_the_neutral_shape() {
    let body = r#"{
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "choices": [
            {
                "index": 0,
                "message": {"role": "assistant", "content": "Welcome"},
                "finish_reason": "stop"
            }
        ]
    }"#;
    let response = normalize_chat_completion(body).unwrap();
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
    assert_eq!(
        serde_json::to_string(&response).unwrap(),
        r#"{"text":"Welcome"}"#
    );
}

#[test]
fn parses_tool_calls_and_their_argument_json() {
    let body = r#"{
        "choices": [{
            "message": {
                "role": "assistant",
                "content": null,
                "tool_calls": [
                    {
                        "id": "call_1",
                        "type": "function",
                        "function": {
                            "name": "get_weather",
                            "arguments": "{\"city\":\"Paris\"}"
                        }
                    },
                    {
                        "id": "call_2",
                        "type": "function",
                        "function": {
                            "name": "get_time",
                            "arguments": "{\"zone\":\"UTC\"}"
                        }
                    }
                ]
            },
            "finish_reason": "tool_calls"
        }]
    }"#;
    let response = normalize_chat_completion(body).unwrap();
    assert_eq!(response.text, "");
    assert_eq!(response.stop_reason, ModelStopReason::ToolCalls);
    assert_eq!(
        response.tool_calls,
        vec![
            ModelToolCall {
                call_id: "call_1".into(),
                name: "get_weather".into(),
                arguments: json!({"city": "Paris"}),
            },
            ModelToolCall {
                call_id: "call_2".into(),
                name: "get_time".into(),
                arguments: json!({"zone": "UTC"}),
            },
        ]
    );
}

#[test]
fn treats_a_missing_finish_reason_as_a_normal_end_for_legacy_vendors() {
    for body in [
        r#"{"choices":[{"message":{"content":"Welcome"}}]}"#,
        r#"{"choices":[{"message":{"role":"assistant","content":"Welcome"},"finish_reason":null}]}"#,
    ] {
        let response = normalize_chat_completion(body).unwrap();
        assert_eq!(response.stop_reason, ModelStopReason::EndTurn, "{body}");
        assert_eq!(response.text, "Welcome");
    }
}

#[test]
fn defaults_missing_content_to_empty_text() {
    for message in [
        r#"{"role":"assistant"}"#,
        r#"{"role":"assistant","content":null}"#,
    ] {
        let body = format!(r#"{{"choices":[{{"message":{message}}}]}}"#);
        assert_eq!(normalize_chat_completion(&body).unwrap().text, "", "{body}");
    }
}

#[test]
fn maps_known_finish_reasons() {
    for (finish_reason, expected) in [
        ("stop", ModelStopReason::EndTurn),
        ("tool_calls", ModelStopReason::ToolCalls),
        ("length", ModelStopReason::MaxTokens),
        ("content_filter", ModelStopReason::ContentFilter),
    ] {
        let body = format!(
            r#"{{"choices":[{{"message":{{"content":"Welcome"}},"finish_reason":"{finish_reason}"}}]}}"#
        );
        assert_eq!(
            normalize_chat_completion(&body).unwrap().stop_reason,
            expected,
            "{finish_reason}"
        );
    }
}

#[test]
fn rejects_unknown_finish_reasons() {
    for finish_reason in ["eos", "stop_sequence", ""] {
        let body = format!(
            r#"{{"choices":[{{"message":{{"content":"Welcome"}},"finish_reason":"{finish_reason}"}}]}}"#
        );
        assert_issue(&body, ModelResponseIssue::UnsupportedStopReason);
    }
}

#[test]
fn rejects_malformed_envelopes_without_leaking_the_body() {
    for body in [
        "not json sk-secret",
        "{}",
        r#"{"choices":[]}"#,
        r#"{"choices":[{"finish_reason":"stop"}]}"#,
        r#"{"choices":[{"message":"assistant","sk-secret":"leak"}]}"#,
    ] {
        assert_issue(body, ModelResponseIssue::MalformedProtocol);
        let encoded =
            serde_json::to_string(&ModelProviderError::InvalidResponse(invalid_issue(body)))
                .unwrap();
        assert!(!encoded.contains("sk-secret"), "{body}");
    }
}

#[test]
fn rejects_malformed_arguments_without_leaking_them() {
    for arguments in [
        "{not json sk-secret",
        r#"["a","b"]"#,
        r#""text""#,
        "null",
        "42",
    ] {
        let body = format!(
            r#"{{"choices":[{{"message":{{"tool_calls":[{{"id":"call_1","function":{{"name":"get_weather","arguments":{}}}}}]}},"finish_reason":"tool_calls"}}]}}"#,
            serde_json::to_string(arguments).unwrap()
        );
        assert_issue(&body, ModelResponseIssue::MalformedArguments { index: 0 });
        let encoded =
            serde_json::to_string(&ModelProviderError::InvalidResponse(invalid_issue(&body)))
                .unwrap();
        assert!(!encoded.contains("sk-secret"), "{body}");
    }
}

#[test]
fn reports_the_index_of_a_malformed_call() {
    let body = r#"{
        "choices": [{
            "message": {
                "tool_calls": [
                    {"id": "call_1", "function": {"name": "get_weather", "arguments": "{}"}},
                    {"id": "call_2", "function": {"name": "get_time", "arguments": "oops"}}
                ]
            },
            "finish_reason": "tool_calls"
        }]
    }"#;
    assert_issue(body, ModelResponseIssue::MalformedArguments { index: 1 });
}

#[test]
fn defaults_missing_arguments_to_an_empty_object() {
    let body = r#"{
        "choices": [{
            "message": {
                "tool_calls": [{"id": "call_1", "function": {"name": "get_weather"}}]
            },
            "finish_reason": "tool_calls"
        }]
    }"#;
    let response = normalize_chat_completion(body).unwrap();
    assert_eq!(response.tool_calls[0].arguments, json!({}));
}

#[test]
fn rejects_missing_or_blank_call_identity_and_name() {
    for (call, issue) in [
        (
            r#"{"function":{"name":"get_weather"}}"#,
            ModelResponseIssue::EmptyCallId { index: 0 },
        ),
        (
            r#"{"id":" ","function":{"name":"get_weather"}}"#,
            ModelResponseIssue::EmptyCallId { index: 0 },
        ),
        (
            r#"{"id":"call_1"}"#,
            ModelResponseIssue::EmptyToolName { index: 0 },
        ),
        (
            r#"{"id":"call_1","function":{}}"#,
            ModelResponseIssue::EmptyToolName { index: 0 },
        ),
        (
            r#"{"id":"call_1","function":{"name":" "}}"#,
            ModelResponseIssue::EmptyToolName { index: 0 },
        ),
    ] {
        let body = format!(
            r#"{{"choices":[{{"message":{{"tool_calls":[{call}]}},"finish_reason":"tool_calls"}}]}}"#
        );
        assert_issue(&body, issue);
    }
}

#[test]
fn normalized_output_contains_no_vendor_protocol_keys() {
    let text_body = r#"{
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "Welcome"},
            "finish_reason": "stop"
        }]
    }"#;
    let encoded = serde_json::to_string(&normalize_chat_completion(text_body).unwrap()).unwrap();
    for vendor_key in ["choices", "finish_reason", "function", "object", "chatcmpl"] {
        assert!(!encoded.contains(vendor_key), "{vendor_key}");
    }

    let tool_body = r#"{
        "choices": [{
            "message": {
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": {"name": "get_weather", "arguments": "{}"}
                }]
            },
            "finish_reason": "tool_calls"
        }]
    }"#;
    let encoded = serde_json::to_string(&normalize_chat_completion(tool_body).unwrap()).unwrap();
    assert!(encoded.contains("call_id"));
    for vendor_key in ["choices", "finish_reason", "function", "\"type\"", "\"id\""] {
        assert!(!encoded.contains(vendor_key), "{vendor_key}");
    }
}

#[test]
fn normalizes_reasoning_content_separately_from_answer_text() {
    let body = r#"{
        "choices": [{
            "message": {
                "role": "assistant",
                "content": "Final answer",
                "reasoning_content": "Step one.\nStep two."
            },
            "finish_reason": "stop"
        }]
    }"#;
    let response = normalize_chat_completion(body).unwrap();
    assert_eq!(response.reasoning, "Step one.\nStep two.");
    assert_eq!(response.text, "Final answer");
    let encoded: serde_json::Value = serde_json::to_value(&response).unwrap();
    assert_eq!(
        encoded,
        json!({"text": "Final answer", "reasoning": "Step one.\nStep two."})
    );
}
