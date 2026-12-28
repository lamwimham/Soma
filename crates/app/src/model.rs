use std::collections::HashSet;

use agent_core::model::{
    ModelContext, ModelProvider, ModelProviderError, ModelRequest, ModelRequestIssue,
    ModelResponse, ModelResponseIssue, ModelRole, ModelStopReason, ModelStreamObserver,
};

/// 在调用供应商前校验通用输入，并在返回后校验中性响应契约。
/// 宿主须在进入用例前建立身份并授权出站操作。
pub(crate) async fn generate_reply(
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

/// 流式变体：请求和响应校验与 `generate_reply` 一致，文本增量只用于临时展示。
pub(crate) async fn generate_reply_streaming(
    provider: &dyn ModelProvider,
    context: &ModelContext,
    request: &ModelRequest,
    observer: &dyn ModelStreamObserver,
) -> Result<ModelResponse, ModelProviderError> {
    validate_request(request)?;
    if !request.tools.is_empty() && !provider.supports_tool_calls() {
        return Err(ModelProviderError::UnsupportedCapability);
    }
    let response = provider.generate_stream(context, request, observer).await?;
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

#[cfg(test)]
mod provider_contract {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    use super::generate_reply;
    use agent_core::identity::AgentDid;
    use agent_core::model::{
        ModelContext, ModelMessage, ModelProvider, ModelProviderError, ModelRequest,
        ModelRequestIssue, ModelResponse, ModelResponseIssue, ModelRole, ModelStopReason,
        ModelStreamObserver, ModelToolCall, ModelToolDefinition,
    };
    use async_trait::async_trait;
    use serde_json::{json, Value};

    const REQUEST: &str = r#"{"messages":[{"role":"user","text":"Hello"}]}"#;
    const TEXT_RESPONSE: &str = r#"{"text":"Welcome"}"#;

    struct FakeProvider {
        calls: AtomicUsize,
        result: Result<ModelResponse, ModelProviderError>,
        supports_tool_calls: bool,
        expected_request: Option<ModelRequest>,
    }

    impl FakeProvider {
        fn new(
            result: Result<ModelResponse, ModelProviderError>,
            expected_request: Option<ModelRequest>,
            supports_tool_calls: bool,
        ) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                result,
                supports_tool_calls,
                expected_request,
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::Relaxed)
        }
    }

    #[async_trait]
    impl ModelProvider for FakeProvider {
        async fn generate(
            &self,
            context: &ModelContext,
            request: &ModelRequest,
        ) -> Result<ModelResponse, ModelProviderError> {
            assert_eq!(context, &context_fixture());
            if let Some(expected) = &self.expected_request {
                assert_eq!(request, expected);
            }
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.result.clone()
        }

        fn supports_tool_calls(&self) -> bool {
            self.supports_tool_calls
        }
    }

    /// 只实现纯文本路径的供应商；能力标志使用 trait 默认值。
    struct TextOnlyProvider;

    #[async_trait]
    impl ModelProvider for TextOnlyProvider {
        async fn generate(
            &self,
            _context: &ModelContext,
            _request: &ModelRequest,
        ) -> Result<ModelResponse, ModelProviderError> {
            Ok(text_response("Welcome"))
        }
    }

    fn context_fixture() -> ModelContext {
        ModelContext {
            agent_did: AgentDid::try_from("did:web:agent.example".to_owned()).unwrap(),
            device_id: serde_json::from_str(r#""01890f15-a00f-7d14-8259-b40d66bf9513""#).unwrap(),
            task_id: serde_json::from_str(r#""01890f15-a00f-7d14-8259-b40d66bf9514""#).unwrap(),
            max_response_bytes: 32 * 1024,
        }
    }

    fn request_fixture() -> ModelRequest {
        serde_json::from_str(REQUEST).unwrap()
    }

    fn text_response(text: &str) -> ModelResponse {
        ModelResponse {
            reasoning: String::new(),
            text: text.into(),
            tool_calls: vec![],
            stop_reason: ModelStopReason::EndTurn,
            usage: None,
        }
    }

    fn user_message(text: &str) -> ModelMessage {
        ModelMessage {
            role: ModelRole::User,
            text: text.into(),
            tool_call_id: None,
            tool_calls: vec![],
        }
    }

    fn tool_result(call_id: Option<&str>, text: &str) -> ModelMessage {
        ModelMessage {
            role: ModelRole::Tool,
            text: text.into(),
            tool_call_id: call_id.map(str::to_owned),
            tool_calls: vec![],
        }
    }

    fn assistant_tool_call(call_id: &str, name: &str) -> ModelMessage {
        ModelMessage {
            role: ModelRole::Assistant,
            text: String::new(),
            tool_call_id: None,
            tool_calls: vec![tool_call(call_id, name, json!({"city": "Paris"}))],
        }
    }

    fn tool_call(call_id: &str, name: &str, arguments: Value) -> ModelToolCall {
        ModelToolCall {
            call_id: call_id.into(),
            name: name.into(),
            arguments,
        }
    }

    fn tool_definition(name: &str) -> ModelToolDefinition {
        ModelToolDefinition {
            name: name.into(),
            description: format!("{name} tool"),
            input_schema: json!({"type": "object"}),
        }
    }

    fn tool_request() -> ModelRequest {
        ModelRequest {
            messages: vec![user_message("Check the weather")],
            tools: vec![tool_definition("get_weather")],
            max_tokens: None,
        }
    }

    #[tokio::test]
    async fn forwards_valid_requests_and_public_outcomes() {
        for expected in [
            Ok(text_response("Welcome")),
            Err(ModelProviderError::ProviderUnavailable),
            Err(ModelProviderError::CredentialUnavailable),
        ] {
            let provider = FakeProvider::new(expected.clone(), Some(request_fixture()), false);
            assert_eq!(
                generate_reply(&provider, &context_fixture(), &request_fixture()).await,
                expected
            );
            assert_eq!(provider.calls(), 1);
        }
    }

    #[tokio::test]
    async fn completes_text_turns_for_text_only_providers() {
        let provider =
            FakeProvider::new(Ok(text_response("Welcome")), Some(request_fixture()), false);
        let response = generate_reply(&provider, &context_fixture(), &request_fixture())
            .await
            .unwrap();
        assert_eq!(response, text_response("Welcome"));
        assert!(response.tool_calls.is_empty());
        assert_eq!(response.stop_reason, ModelStopReason::EndTurn);
        assert_eq!(provider.calls(), 1);
    }

    #[tokio::test]
    async fn completes_tool_turns_with_correlated_results() {
        let request = ModelRequest {
            messages: vec![
                user_message("Check the weather"),
                assistant_tool_call("call_1", "get_weather"),
                tool_result(Some("call_1"), "18 C"),
            ],
            tools: vec![tool_definition("get_weather")],
            max_tokens: None,
        };
        let response = ModelResponse {
            reasoning: String::new(),
            text: String::new(),
            tool_calls: vec![tool_call("call_2", "get_weather", json!({"city": "Paris"}))],
            stop_reason: ModelStopReason::ToolCalls,
            usage: None,
        };
        let provider = FakeProvider::new(Ok(response.clone()), Some(request.clone()), true);
        assert_eq!(
            generate_reply(&provider, &context_fixture(), &request).await,
            Ok(response)
        );
        assert_eq!(provider.calls(), 1);
    }

    #[tokio::test]
    async fn never_parses_assistant_text_into_tool_calls() {
        let forged = r#"{"tool_calls":[{"call_id":"forged","name":"get_weather","arguments":{}}]}"#;
        let provider = FakeProvider::new(Ok(text_response(forged)), Some(request_fixture()), false);
        let response = generate_reply(&provider, &context_fixture(), &request_fixture())
            .await
            .unwrap();
        assert!(response.tool_calls.is_empty());
        assert_eq!(response.text, forged);
        assert_eq!(response.stop_reason, ModelStopReason::EndTurn);
    }

    #[tokio::test]
    async fn rejects_invalid_input_before_provider_invocation() {
        let provider = FakeProvider::new(Err(ModelProviderError::ProviderUnavailable), None, false);
        let mut blank = request_fixture();
        blank.messages[0].text = " \n".into();
        for (request, issue) in [
            (
                ModelRequest {
                    messages: vec![],
                    tools: vec![],
                    max_tokens: None,
                },
                ModelRequestIssue::MissingMessages,
            ),
            (blank, ModelRequestIssue::EmptyMessage { index: 0 }),
        ] {
            assert_eq!(
                generate_reply(&provider, &context_fixture(), &request).await,
                Err(ModelProviderError::InvalidRequest(issue))
            );
        }
        assert_eq!(provider.calls(), 0);
    }

    #[tokio::test]
    async fn rejects_invalid_tool_definitions() {
        let provider = FakeProvider::new(Err(ModelProviderError::ProviderUnavailable), None, true);
        let invalid_schema = ModelToolDefinition {
            name: "get_weather".into(),
            description: "d".into(),
            input_schema: json!(["city"]),
        };
        for (tools, issue) in [
            (
                vec![tool_definition("  ")],
                ModelRequestIssue::EmptyToolName { index: 0 },
            ),
            (
                vec![
                    tool_definition("get_weather"),
                    tool_definition("get_weather"),
                ],
                ModelRequestIssue::DuplicateToolName { index: 1 },
            ),
            (
                vec![invalid_schema],
                ModelRequestIssue::InvalidToolSchema { index: 0 },
            ),
        ] {
            let request = ModelRequest {
                messages: vec![user_message("Hello")],
                tools,
                max_tokens: None,
            };
            assert_eq!(
                generate_reply(&provider, &context_fixture(), &request).await,
                Err(ModelProviderError::InvalidRequest(issue))
            );
        }
        assert_eq!(provider.calls(), 0);
    }

    #[tokio::test]
    async fn rejects_uncorrelated_or_malformed_tool_results() {
        let provider = FakeProvider::new(Err(ModelProviderError::ProviderUnavailable), None, false);
        let unexpected_call_id = ModelMessage {
            role: ModelRole::User,
            text: "Hello".into(),
            tool_call_id: Some("call_1".into()),
            tool_calls: vec![],
        };
        for (messages, issue) in [
            (
                vec![user_message("Hello"), tool_result(None, "18 C")],
                ModelRequestIssue::MissingToolCallId { index: 1 },
            ),
            (
                vec![unexpected_call_id],
                ModelRequestIssue::UnexpectedToolCallId { index: 0 },
            ),
            (
                vec![user_message("Hello"), tool_result(Some("call_1"), "18 C")],
                ModelRequestIssue::UncorrelatedToolResult { index: 1 },
            ),
            (
                vec![
                    user_message("Hello"),
                    tool_result(Some("call_1"), "18 C"),
                    assistant_tool_call("call_1", "get_weather"),
                ],
                ModelRequestIssue::UncorrelatedToolResult { index: 1 },
            ),
            (
                vec![
                    user_message("Hello"),
                    assistant_tool_call("call_1", "get_weather"),
                    tool_result(Some("call_1"), "  "),
                ],
                ModelRequestIssue::EmptyMessage { index: 2 },
            ),
        ] {
            let request = ModelRequest {
                messages,
                tools: vec![],
                max_tokens: None,
            };
            assert_eq!(
                generate_reply(&provider, &context_fixture(), &request).await,
                Err(ModelProviderError::InvalidRequest(issue))
            );
        }
        assert_eq!(provider.calls(), 0);
    }

    #[tokio::test]
    async fn rejects_tool_requests_for_providers_without_the_capability() {
        let provider = FakeProvider::new(Err(ModelProviderError::ProviderUnavailable), None, false);
        assert_eq!(
            generate_reply(&provider, &context_fixture(), &tool_request()).await,
            Err(ModelProviderError::UnsupportedCapability)
        );
        assert_eq!(provider.calls(), 0);

        // 请求校验优先于能力门：无效请求报告输入问题，而不是 unsupported_capability。
        let invalid = ModelRequest {
            messages: vec![user_message(" ")],
            tools: vec![tool_definition("get_weather")],
            max_tokens: None,
        };
        assert_eq!(
            generate_reply(&provider, &context_fixture(), &invalid).await,
            Err(ModelProviderError::InvalidRequest(
                ModelRequestIssue::EmptyMessage { index: 0 }
            ))
        );
        assert_eq!(provider.calls(), 0);
    }

    #[tokio::test]
    async fn rejects_incomplete_or_duplicate_tool_calls() {
        for (tool_calls, stop_reason, issue) in [
            (
                vec![tool_call(" ", "get_weather", json!({}))],
                ModelStopReason::EndTurn,
                ModelResponseIssue::EmptyCallId { index: 0 },
            ),
            (
                vec![tool_call("call_1", " ", json!({}))],
                ModelStopReason::EndTurn,
                ModelResponseIssue::EmptyToolName { index: 0 },
            ),
            (
                vec![tool_call("call_1", "get_weather", json!(["not-an-object"]))],
                ModelStopReason::EndTurn,
                ModelResponseIssue::NonObjectArguments { index: 0 },
            ),
            (
                vec![
                    tool_call("call_1", "get_weather", json!({})),
                    tool_call("call_1", "get_weather", json!({})),
                ],
                ModelStopReason::ToolCalls,
                ModelResponseIssue::DuplicateCallId { index: 1 },
            ),
        ] {
            let response = ModelResponse {
                reasoning: String::new(),
                text: String::new(),
                tool_calls,
                stop_reason,
                usage: None,
            };
            let provider = FakeProvider::new(Ok(response), None, true);
            assert_eq!(
                generate_reply(&provider, &context_fixture(), &request_fixture()).await,
                Err(ModelProviderError::InvalidResponse(issue))
            );
            assert_eq!(provider.calls(), 1);
        }
    }

    #[tokio::test]
    async fn enforces_the_stop_reason_and_call_matrix() {
        let calls = vec![tool_call("call_1", "get_weather", json!({"city": "Paris"}))];
        for (tool_calls, stop_reason, issue) in [
            (
                vec![],
                ModelStopReason::ToolCalls,
                ModelResponseIssue::MissingToolCalls,
            ),
            (
                calls.clone(),
                ModelStopReason::MaxTokens,
                ModelResponseIssue::TruncatedToolCalls,
            ),
            (
                calls.clone(),
                ModelStopReason::EndTurn,
                ModelResponseIssue::UnexpectedToolCalls,
            ),
            (
                calls.clone(),
                ModelStopReason::ContentFilter,
                ModelResponseIssue::UnexpectedToolCalls,
            ),
        ] {
            let response = ModelResponse {
                reasoning: String::new(),
                text: String::new(),
                tool_calls,
                stop_reason,
                usage: None,
            };
            let provider = FakeProvider::new(Ok(response), None, true);
            assert_eq!(
                generate_reply(&provider, &context_fixture(), &request_fixture()).await,
                Err(ModelProviderError::InvalidResponse(issue))
            );
            assert_eq!(provider.calls(), 1);
        }

        // 合法的边界组合保持可用：无调用的正常结束、无调用的长度截断、带调用的 tool_calls。
        for (tool_calls, stop_reason) in [
            (vec![], ModelStopReason::EndTurn),
            (vec![], ModelStopReason::MaxTokens),
            (calls.clone(), ModelStopReason::ToolCalls),
        ] {
            let response = ModelResponse {
                reasoning: String::new(),
                text: "x".into(),
                tool_calls,
                stop_reason,
                usage: None,
            };
            let provider = FakeProvider::new(Ok(response.clone()), None, true);
            assert_eq!(
                generate_reply(&provider, &context_fixture(), &request_fixture()).await,
                Ok(response)
            );
            assert_eq!(provider.calls(), 1);
        }
    }

    #[tokio::test]
    async fn keeps_new_error_codes_structured_without_provider_payload() {
        let provider = FakeProvider::new(
            Err(ModelProviderError::InvalidResponse(
                ModelResponseIssue::MalformedProtocol,
            )),
            Some(request_fixture()),
            false,
        );
        let error = generate_reply(&provider, &context_fixture(), &request_fixture())
            .await
            .unwrap_err();
        assert_eq!(
            error,
            ModelProviderError::InvalidResponse(ModelResponseIssue::MalformedProtocol)
        );
        let encoded = serde_json::to_string(&error).unwrap();
        assert_eq!(
            encoded,
            r#"{"code":"invalid_response","details":{"reason":"malformed_protocol"}}"#
        );
        assert!(!encoded.contains("sk-secret"));
        assert!(!encoded.contains("choices"));
    }

    #[test]
    fn keeps_the_request_response_and_error_wire_shapes_stable() {
        assert_eq!(serde_json::to_string(&request_fixture()).unwrap(), REQUEST);
        assert_eq!(
            serde_json::to_string(&text_response("Welcome")).unwrap(),
            TEXT_RESPONSE
        );
        for (error, expected) in [
            (
                ModelProviderError::InvalidRequest(ModelRequestIssue::MissingMessages),
                r#"{"code":"invalid_request","details":{"reason":"missing_messages"}}"#,
            ),
            (
                ModelProviderError::InvalidRequest(ModelRequestIssue::EmptyMessage { index: 2 }),
                r#"{"code":"invalid_request","details":{"reason":"empty_message","index":2}}"#,
            ),
            (
                ModelProviderError::InvalidRequest(ModelRequestIssue::EmptyToolName { index: 0 }),
                r#"{"code":"invalid_request","details":{"reason":"empty_tool_name","index":0}}"#,
            ),
            (
                ModelProviderError::InvalidRequest(ModelRequestIssue::UncorrelatedToolResult {
                    index: 1,
                }),
                r#"{"code":"invalid_request","details":{"reason":"uncorrelated_tool_result","index":1}}"#,
            ),
            (
                ModelProviderError::InvalidResponse(ModelResponseIssue::MalformedProtocol),
                r#"{"code":"invalid_response","details":{"reason":"malformed_protocol"}}"#,
            ),
            (
                ModelProviderError::InvalidResponse(ModelResponseIssue::TruncatedToolCalls),
                r#"{"code":"invalid_response","details":{"reason":"truncated_tool_calls"}}"#,
            ),
            (
                ModelProviderError::ProviderUnavailable,
                r#"{"code":"provider_unavailable"}"#,
            ),
            (
                ModelProviderError::CredentialUnavailable,
                r#"{"code":"credential_unavailable"}"#,
            ),
            (
                ModelProviderError::UnsupportedCapability,
                r#"{"code":"unsupported_capability"}"#,
            ),
            (
                ModelProviderError::ResponseTooLarge,
                r#"{"code":"response_too_large"}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&error).unwrap(), expected);
            assert_eq!(
                serde_json::from_str::<ModelProviderError>(expected).unwrap(),
                error
            );
        }
    }

    #[test]
    fn text_only_providers_use_the_default_capability() {
        assert!(!TextOnlyProvider.supports_tool_calls());
    }

    #[tokio::test]
    async fn accepts_text_requests_from_text_only_providers() {
        let response = generate_reply(&TextOnlyProvider, &context_fixture(), &request_fixture())
            .await
            .unwrap();
        assert_eq!(response, text_response("Welcome"));
    }

    struct LargeProvider;

    #[async_trait]
    impl ModelProvider for LargeProvider {
        async fn generate(
            &self,
            _context: &ModelContext,
            _request: &ModelRequest,
        ) -> Result<ModelResponse, ModelProviderError> {
            Ok(text_response(&"x".repeat(64)))
        }
    }

    #[derive(Default)]
    struct RecordingObserver {
        deltas: Mutex<Vec<String>>,
        reasoning: Mutex<Vec<String>>,
    }

    impl ModelStreamObserver for RecordingObserver {
        fn on_reasoning_delta(&self, delta: &str) {
            self.reasoning.lock().unwrap().push(delta.to_owned());
        }

        fn on_text_delta(&self, delta: &str) {
            self.deltas.lock().unwrap().push(delta.to_owned());
        }
    }

    #[tokio::test]
    async fn default_generate_stream_enforces_budget_before_emitting_deltas() {
        let observer = RecordingObserver::default();
        let context = ModelContext {
            max_response_bytes: 16,
            ..context_fixture()
        };
        let result = LargeProvider
            .generate_stream(&context, &request_fixture(), &observer)
            .await;
        assert_eq!(result, Err(ModelProviderError::ResponseTooLarge));
        assert!(observer.deltas.lock().unwrap().is_empty());
        assert!(observer.reasoning.lock().unwrap().is_empty());
    }
}
