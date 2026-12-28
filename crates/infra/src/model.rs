//! 供应商协议归一化。
//!
//! 这里是唯一允许出现供应商私有结构的位置；输出必须是 `agent_core::model` 的中性契约。
//! 归一化是纯函数：不发起网络请求、不读取凭证，解析失败只返回结构化错误码。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use agent_core::model::{
    ModelContext, ModelProvider, ModelProviderError, ModelRequest, ModelRequestIssue,
    ModelResponse, ModelResponseIssue, ModelRole, ModelStopReason, ModelStreamObserver,
    ModelToolCall, ModelUsage,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct ChatCompletionResponse {
    choices: Vec<Choice>,
    usage: Option<ApiUsage>,
}

/// 供应商私有 usage 结构；仅归一化中性 token 数，不保留其它字段。
#[derive(Deserialize)]
struct ApiUsage {
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
}

fn normalize_usage(usage: Option<ApiUsage>) -> Option<ModelUsage> {
    let usage = usage?;
    if usage.prompt_tokens.is_none() && usage.completion_tokens.is_none() {
        return None;
    }
    Some(ModelUsage {
        prompt_tokens: usage
            .prompt_tokens
            .map(|value| u32::try_from(value).unwrap_or(u32::MAX))
            .unwrap_or(0),
        completion_tokens: usage
            .completion_tokens
            .map(|value| u32::try_from(value).unwrap_or(u32::MAX))
            .unwrap_or(0),
    })
}

#[derive(Deserialize)]
struct Choice {
    message: Message,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct Message {
    content: Option<String>,
    #[serde(default, alias = "reasoning")]
    reasoning_content: Option<String>,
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

#[derive(Deserialize)]
struct StreamChunk {
    #[serde(default)]
    choices: Vec<StreamChoice>,
    #[serde(default)]
    error: Option<serde_json::Value>,
    usage: Option<ApiUsage>,
}

#[derive(Deserialize)]
struct StreamChoice {
    delta: Option<StreamDelta>,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct StreamDelta {
    content: Option<String>,
    #[serde(default, alias = "reasoning")]
    reasoning_content: Option<String>,
    tool_calls: Option<Vec<StreamToolCall>>,
}

#[derive(Deserialize)]
struct StreamToolCall {
    index: Option<usize>,
    id: Option<String>,
    function: Option<StreamFunctionCall>,
}

#[derive(Deserialize)]
struct StreamFunctionCall {
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Default)]
struct PartialToolCall {
    id: Option<String>,
    name: Option<String>,
    arguments: String,
}

fn invalid_response(issue: ModelResponseIssue) -> ModelProviderError {
    ModelProviderError::InvalidResponse(issue)
}

fn ensure_response_budget(
    response: &ModelResponse,
    max_response_bytes: usize,
) -> Result<(), ModelProviderError> {
    // JSON 序列化后的字节数才是中性响应的真实大小；
    // 流式阶段另有增量预算用于在解析完成前尽早停止。
    let encoded = serde_json::to_vec(response)
        .map_err(|_| invalid_response(ModelResponseIssue::MalformedProtocol))?;
    if encoded.len() > max_response_bytes {
        return Err(ModelProviderError::ResponseTooLarge);
    }
    Ok(())
}

/// 单个 SSE 事件或非流式 JSON 正文允许的固定框架余量；超出此值即视为异常响应。
const STREAM_FRAME_OVERHEAD_BYTES: usize = 64 * 1024;

fn map_finish_reason(reason: Option<&str>) -> Result<ModelStopReason, ModelProviderError> {
    match reason {
        // 旧供应商可能省略 finish_reason；缺少时按正常结束处理以保持兼容。
        None | Some("stop") => Ok(ModelStopReason::EndTurn),
        Some("tool_calls") => Ok(ModelStopReason::ToolCalls),
        Some("length") => Ok(ModelStopReason::MaxTokens),
        Some("content_filter") => Ok(ModelStopReason::ContentFilter),
        Some(_) => Err(invalid_response(ModelResponseIssue::UnsupportedStopReason)),
    }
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

    let stop_reason = map_finish_reason(choice.finish_reason.as_deref())?;

    let text = choice.message.content.unwrap_or_default();
    let reasoning = choice.message.reasoning_content.unwrap_or_default();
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
        reasoning,
        tool_calls,
        stop_reason,
        usage: normalize_usage(envelope.usage),
    })
}

/// 逐个解析 SSE 事件并累积最终的中性响应。
///
/// 供应商的流式响应可能把 JSON、工具调用参数和 UTF-8 字符切在任意网络分片边界；
/// 解析器按行缓冲，只在收到完整事件后触发文本增量。
struct StreamAccumulator {
    line_buffer: Vec<u8>,
    data_lines: Vec<String>,
    raw: Vec<u8>,
    raw_is_json: Option<bool>,
    text: String,
    reasoning: String,
    tool_calls: BTreeMap<usize, PartialToolCall>,
    finish_reason: Option<String>,
    usage: Option<ModelUsage>,
    saw_event: bool,
    done: bool,
    failure: Option<ModelProviderError>,
    max_response_bytes: usize,
    payload_bytes: usize,
    event_bytes: usize,
}

impl StreamAccumulator {
    fn new(max_response_bytes: usize) -> Self {
        Self {
            line_buffer: Vec::new(),
            data_lines: Vec::new(),
            raw: Vec::new(),
            raw_is_json: None,
            text: String::new(),
            reasoning: String::new(),
            tool_calls: BTreeMap::new(),
            finish_reason: None,
            usage: None,
            saw_event: false,
            done: false,
            failure: None,
            max_response_bytes,
            payload_bytes: 0,
            event_bytes: 0,
        }
    }

    fn frame_limit(&self) -> usize {
        self.max_response_bytes
            .saturating_add(STREAM_FRAME_OVERHEAD_BYTES)
    }

    fn fail(&mut self, issue: ModelResponseIssue) {
        if self.failure.is_none() {
            self.failure = Some(invalid_response(issue));
        }
    }

    fn fail_budget(&mut self) {
        if self.failure.is_none() {
            self.failure = Some(ModelProviderError::ResponseTooLarge);
        }
    }

    fn accept_payload(&mut self, bytes: usize) -> bool {
        self.payload_bytes = self.payload_bytes.saturating_add(bytes);
        if self.payload_bytes > self.max_response_bytes {
            self.fail_budget();
            return false;
        }
        true
    }

    fn accumulate_raw(&mut self, chunk: &[u8]) {
        if self.raw_is_json.is_none() {
            if let Some(byte) = chunk.iter().find(|byte| !byte.is_ascii_whitespace()) {
                if *byte != b'{' && *byte != b'[' {
                    self.raw_is_json = Some(false);
                    self.raw.clear();
                    return;
                }
                self.raw_is_json = Some(true);
            }
        }
        if self.raw_is_json == Some(true) {
            self.raw.extend_from_slice(chunk);
            if self.raw.len() > self.frame_limit() {
                self.fail_budget();
            }
        }
    }

    fn append(&mut self, chunk: &[u8], observer: &dyn ModelStreamObserver) -> bool {
        if self.done || self.failure.is_some() {
            return false;
        }
        let frame_limit = self.frame_limit();
        let mut rest = chunk;
        while !rest.is_empty() && !self.done && self.failure.is_none() {
            if let Some(position) = rest.iter().position(|byte| *byte == b'\n') {
                self.line_buffer.extend_from_slice(&rest[..position]);
                rest = &rest[position + 1..];
                if self.line_buffer.len() > frame_limit {
                    self.fail_budget();
                    break;
                }
                let mut line = std::mem::take(&mut self.line_buffer);
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                self.process_line(&line, observer);
            } else {
                self.line_buffer.extend_from_slice(rest);
                rest = &[];
                if self.line_buffer.len() > frame_limit {
                    self.fail_budget();
                }
            }
        }
        if !self.saw_event && self.failure.is_none() && !self.done {
            self.accumulate_raw(chunk);
        }
        !self.done && self.failure.is_none()
    }

    fn finish(
        mut self,
        observer: &dyn ModelStreamObserver,
    ) -> Result<ModelResponse, ModelProviderError> {
        if !self.done && self.failure.is_none() {
            if !self.line_buffer.is_empty() {
                let mut line = std::mem::take(&mut self.line_buffer);
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                self.process_line(&line, observer);
            }
            if !self.done && self.failure.is_none() && !self.data_lines.is_empty() {
                self.dispatch_event(observer);
            }
        }
        if let Some(failure) = self.failure {
            return Err(failure);
        }
        let max_response_bytes = self.max_response_bytes;
        if !self.saw_event {
            let raw = String::from_utf8(self.raw)
                .map_err(|_| invalid_response(ModelResponseIssue::MalformedProtocol))?;
            let response = normalize_chat_completion(&raw)?;
            ensure_response_budget(&response, max_response_bytes)?;
            if !response.reasoning.is_empty() {
                observer.on_reasoning_delta(&response.reasoning);
            }
            if !response.text.is_empty() {
                observer.on_text_delta(&response.text);
            }
            return Ok(response);
        }

        let stop_reason = map_finish_reason(self.finish_reason.as_deref())?;
        let mut tool_calls = Vec::with_capacity(self.tool_calls.len());
        for (index, (_, partial)) in self.tool_calls.into_iter().enumerate() {
            let call_id = partial.id.unwrap_or_default();
            if call_id.trim().is_empty() {
                return Err(invalid_response(ModelResponseIssue::EmptyCallId { index }));
            }
            let name = partial.name.unwrap_or_default();
            if name.trim().is_empty() {
                return Err(invalid_response(ModelResponseIssue::EmptyToolName {
                    index,
                }));
            }
            let arguments = if partial.arguments.trim().is_empty() {
                serde_json::json!({})
            } else {
                let value: serde_json::Value =
                    serde_json::from_str(&partial.arguments).map_err(|_| {
                        invalid_response(ModelResponseIssue::MalformedArguments { index })
                    })?;
                if !value.is_object() {
                    return Err(invalid_response(ModelResponseIssue::MalformedArguments {
                        index,
                    }));
                }
                value
            };
            tool_calls.push(ModelToolCall {
                call_id,
                name,
                arguments,
            });
        }
        let response = ModelResponse {
            text: self.text,
            reasoning: self.reasoning,
            tool_calls,
            stop_reason,
            usage: self.usage,
        };
        ensure_response_budget(&response, max_response_bytes)?;
        Ok(response)
    }

    fn process_line(&mut self, line: &[u8], observer: &dyn ModelStreamObserver) {
        if line.is_empty() {
            self.dispatch_event(observer);
            return;
        }
        if line.starts_with(b":") {
            return;
        }
        let line = match std::str::from_utf8(line) {
            Ok(line) => line,
            Err(_) => {
                self.fail(ModelResponseIssue::MalformedProtocol);
                return;
            }
        };
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        if field == "data" {
            self.saw_event = true;
            self.raw.clear();
            self.raw_is_json = Some(false);
            let next = self
                .event_bytes
                .saturating_add(value.len())
                .saturating_add(1);
            if next > self.frame_limit() {
                self.fail_budget();
                return;
            }
            self.event_bytes = next;
            self.data_lines.push(value.to_owned());
        }
    }

    fn dispatch_event(&mut self, observer: &dyn ModelStreamObserver) {
        if self.data_lines.is_empty() {
            self.event_bytes = 0;
            return;
        }
        let data = self.data_lines.join("\n");
        self.data_lines.clear();
        self.event_bytes = 0;
        if data.trim() == "[DONE]" {
            self.done = true;
            return;
        }
        let chunk: StreamChunk = match serde_json::from_str(&data) {
            Ok(chunk) => chunk,
            Err(_) => {
                self.fail(ModelResponseIssue::MalformedProtocol);
                return;
            }
        };
        self.process_chunk(chunk, observer);
    }

    fn process_chunk(&mut self, chunk: StreamChunk, observer: &dyn ModelStreamObserver) {
        if chunk.error.is_some() {
            self.fail(ModelResponseIssue::MalformedProtocol);
            return;
        }
        if chunk.usage.is_some() {
            self.usage = normalize_usage(chunk.usage);
        }
        for choice in chunk.choices {
            if let Some(reason) = choice.finish_reason {
                self.finish_reason = Some(reason);
            }
            let Some(delta) = choice.delta else {
                continue;
            };
            if let Some(reasoning) = delta.reasoning_content {
                if !reasoning.is_empty() {
                    if !self.accept_payload(reasoning.len()) {
                        return;
                    }
                    self.reasoning.push_str(&reasoning);
                    observer.on_reasoning_delta(&reasoning);
                }
            }
            if let Some(content) = delta.content {
                if !content.is_empty() {
                    if !self.accept_payload(content.len()) {
                        return;
                    }
                    self.text.push_str(&content);
                    observer.on_text_delta(&content);
                }
            }
            let mut tool_bytes = 0usize;
            for (position, raw_call) in delta.tool_calls.unwrap_or_default().into_iter().enumerate()
            {
                let index = raw_call.index.unwrap_or(position);
                let entry = self.tool_calls.entry(index).or_default();
                if let Some(id) = raw_call.id.filter(|value| !value.trim().is_empty()) {
                    if entry.id.is_none() {
                        tool_bytes = tool_bytes.saturating_add(id.len());
                        entry.id = Some(id);
                    }
                }
                if let Some(function) = raw_call.function {
                    if let Some(name) = function.name.filter(|value| !value.trim().is_empty()) {
                        if entry.name.is_none() {
                            tool_bytes = tool_bytes.saturating_add(name.len());
                            entry.name = Some(name);
                        }
                    }
                    if let Some(arguments) = function.arguments {
                        tool_bytes = tool_bytes.saturating_add(arguments.len());
                        entry.arguments.push_str(&arguments);
                    }
                }
            }
            if tool_bytes > 0 && !self.accept_payload(tool_bytes) {
                return;
            }
        }
    }
}

/// 供应商传输边界：负责把已编码的请求发到授权端点并返回响应正文。
///
/// 传输实现必须走 M1 凭据代理：只连接已授权的端点、关闭自动重定向、不记录正文或凭证。
/// 协议适配器本身不接触网络与秘密，因此可以在没有平台凭据的测试中完整验证。
#[async_trait::async_trait]
pub trait ModelTransport: Send + Sync {
    async fn send(&self, body: Vec<u8>) -> Result<Vec<u8>, ModelTransportError>;

    /// 流式发送，成功响应通过回调交付原始响应字节。
    /// 回调返回 `true` 表示继续读取，返回 `false` 表示停止读取并丢弃后续字节。
    async fn send_stream(
        &self,
        body: Vec<u8>,
        on_chunk: &(dyn for<'a> Fn(&'a [u8]) -> bool + Send + Sync),
    ) -> Result<(), ModelTransportError> {
        let response = self.send(body).await?;
        let _ = on_chunk(&response);
        Ok(())
    }
}

fn map_transport_error(error: ModelTransportError) -> ModelProviderError {
    match error {
        ModelTransportError::Unavailable => ModelProviderError::ProviderUnavailable,
        ModelTransportError::CredentialUnavailable => ModelProviderError::CredentialUnavailable,
        ModelTransportError::ContextOverflow => ModelProviderError::ContextOverflow,
    }
}

/// 传输层只暴露可映射为中性错误码的失败原因，不携带供应商正文。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ModelTransportError {
    #[error("the outbound model endpoint is unavailable")]
    Unavailable,
    #[error("the model credential is unavailable")]
    CredentialUnavailable,
    #[error("the model context window is exhausted")]
    ContextOverflow,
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

const MAX_WIRE_TOOL_NAME: usize = 64;

/// 供应商工具名到线缆别名的双向映射。
///
/// 中性契约保留 `mcp/<server>/<tool>` 等命名空间；部分供应商只接受
/// `[A-Za-z0-9_-]+`。适配器只在出站请求使用安全别名，返回时恢复内部名字。
#[derive(Debug, Default)]
struct ToolNameAliases {
    forward: BTreeMap<String, String>,
    reverse: BTreeMap<String, String>,
}

impl ToolNameAliases {
    fn for_request(request: &ModelRequest) -> Self {
        let mut names = BTreeSet::new();
        for tool in &request.tools {
            if !tool.name.is_empty() {
                names.insert(tool.name.clone());
            }
        }
        for message in &request.messages {
            if message.role == ModelRole::Assistant {
                for call in &message.tool_calls {
                    if !call.name.is_empty() {
                        names.insert(call.name.clone());
                    }
                }
            }
        }

        let mut aliases = Self::default();
        // 先保留本来安全的名称，避免被其它名称的清洗结果挤占。
        for name in &names {
            if wire_safe(name) {
                aliases.forward.insert(name.clone(), name.clone());
                aliases.reverse.insert(name.clone(), name.clone());
            }
        }
        for name in &names {
            if aliases.forward.contains_key(name) {
                continue;
            }
            let mut candidate = sanitize_wire_name(name);
            if candidate.is_empty()
                || candidate.len() > MAX_WIRE_TOOL_NAME
                || aliases.reverse.contains_key(&candidate)
            {
                candidate = hashed_wire_name(name);
            }
            let base = candidate.clone();
            let mut suffix = 1usize;
            while aliases.reverse.contains_key(&candidate) {
                let suffix_text = format!("_{suffix}");
                let mut truncated = base.clone();
                truncated.truncate(MAX_WIRE_TOOL_NAME.saturating_sub(suffix_text.len()));
                candidate = format!("{truncated}{suffix_text}");
                suffix += 1;
            }
            aliases.forward.insert(name.clone(), candidate.clone());
            aliases.reverse.insert(candidate, name.clone());
        }
        aliases
    }

    fn wire_name(&self, name: &str) -> String {
        self.forward
            .get(name)
            .cloned()
            .unwrap_or_else(|| name.to_owned())
    }

    fn restore(&self, response: &mut ModelResponse) {
        for call in &mut response.tool_calls {
            if let Some(internal) = self.reverse.get(&call.name) {
                call.name = internal.clone();
            }
        }
    }
}

fn wire_safe(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_WIRE_TOOL_NAME
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

fn sanitize_wire_name(name: &str) -> String {
    name.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '_' || character == '-' {
                character
            } else {
                '_'
            }
        })
        .collect()
}

fn hashed_wire_name(name: &str) -> String {
    let mut base = sanitize_wire_name(name);
    base.truncate(MAX_WIRE_TOOL_NAME.saturating_sub(17));
    if base.is_empty() {
        base.push_str("tool");
    }
    format!("{base}_{:016x}", stable_hash(name.as_bytes()))
}

fn stable_hash(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// 把中性请求编码成供应商私有形状。编码失败只返回结构化原因。
pub fn encode_chat_completion(
    model: &str,
    request: &ModelRequest,
) -> Result<Vec<u8>, ModelProviderError> {
    encode_chat_completion_body(model, request, false, None)
}

fn encode_chat_completion_body(
    model: &str,
    request: &ModelRequest,
    stream: bool,
    aliases: Option<&ToolNameAliases>,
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
                    let calls = encode_assistant_tool_calls(
                        index,
                        &message.tool_calls,
                        &mut known_calls,
                        aliases,
                    )?;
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
    if stream {
        body["stream"] = serde_json::Value::Bool(true);
    }
    if let Some(max_tokens) = request.max_tokens {
        body["max_tokens"] = serde_json::json!(max_tokens);
    }
    if !request.tools.is_empty() {
        body["tools"] = request
            .tools
            .iter()
            .map(|tool| {
                let name = aliases
                    .map(|aliases| aliases.wire_name(tool.name.as_str()))
                    .unwrap_or_else(|| tool.name.clone());
                serde_json::json!({
                    "type": "function",
                    "function": {
                        "name": name,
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
    aliases: Option<&ToolNameAliases>,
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
        let name = aliases
            .map(|aliases| aliases.wire_name(call.name.as_str()))
            .unwrap_or_else(|| call.name.clone());
        encoded.push(serde_json::json!({
            "id": call.call_id,
            "type": "function",
            "function": {
                "name": name,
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
        context: &ModelContext,
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelProviderError> {
        let aliases = ToolNameAliases::for_request(request);
        let body = encode_chat_completion_body(&self.model, request, false, Some(&aliases))?;
        let response = self
            .transport
            .send(body)
            .await
            .map_err(map_transport_error)?;
        if response.len() > context.max_response_bytes {
            return Err(ModelProviderError::ResponseTooLarge);
        }
        let response = String::from_utf8(response).map_err(|_| {
            ModelProviderError::InvalidResponse(ModelResponseIssue::MalformedProtocol)
        })?;
        let mut response = normalize_chat_completion(&response)?;
        aliases.restore(&mut response);
        ensure_response_budget(&response, context.max_response_bytes)?;
        Ok(response)
    }

    async fn generate_stream(
        &self,
        context: &ModelContext,
        request: &ModelRequest,
        observer: &dyn ModelStreamObserver,
    ) -> Result<ModelResponse, ModelProviderError> {
        let aliases = ToolNameAliases::for_request(request);
        let body = encode_chat_completion_body(&self.model, request, true, Some(&aliases))?;
        let max_response_bytes = context.max_response_bytes;
        let accumulator = Mutex::new(StreamAccumulator::new(max_response_bytes));
        self.transport
            .send_stream(body, &|chunk| {
                let mut accumulator = accumulator
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                accumulator.append(chunk, observer)
            })
            .await
            .map_err(map_transport_error)?;
        let mut accumulator = accumulator
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut response = std::mem::replace(
            &mut *accumulator,
            StreamAccumulator::new(max_response_bytes),
        )
        .finish(observer)?;
        aliases.restore(&mut response);
        ensure_response_budget(&response, max_response_bytes)?;
        Ok(response)
    }

    fn supports_tool_calls(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod provider_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use agent_core::identity::{AgentDid, DeviceId, TaskId};
    use agent_core::model::ModelStreamObserver;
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

    #[derive(Clone)]
    struct ChunkedTransport {
        chunks: Arc<Vec<Vec<u8>>>,
        sent: Arc<Mutex<Vec<Vec<u8>>>>,
        delivered: Arc<AtomicUsize>,
    }

    impl ChunkedTransport {
        fn new(body: &str, width: usize) -> Self {
            Self::from_chunks(
                body.as_bytes()
                    .chunks(width)
                    .map(|chunk| chunk.to_vec())
                    .collect(),
            )
        }

        fn from_chunks(chunks: Vec<Vec<u8>>) -> Self {
            Self {
                chunks: Arc::new(chunks),
                sent: Arc::new(Mutex::new(Vec::new())),
                delivered: Arc::new(AtomicUsize::new(0)),
            }
        }

        fn sent(&self) -> Vec<Vec<u8>> {
            self.sent.lock().unwrap().clone()
        }

        fn delivered(&self) -> usize {
            self.delivered.load(Ordering::SeqCst)
        }
    }

    #[async_trait::async_trait]
    impl ModelTransport for ChunkedTransport {
        async fn send(&self, _body: Vec<u8>) -> Result<Vec<u8>, ModelTransportError> {
            Err(ModelTransportError::Unavailable)
        }

        async fn send_stream(
            &self,
            body: Vec<u8>,
            on_chunk: &(dyn for<'a> Fn(&'a [u8]) -> bool + Send + Sync),
        ) -> Result<(), ModelTransportError> {
            self.sent.lock().unwrap().push(body);
            for chunk in self.chunks.iter() {
                self.delivered.fetch_add(1, Ordering::SeqCst);
                if !on_chunk(chunk) {
                    break;
                }
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct RecordingObserver {
        deltas: Mutex<Vec<String>>,
        reasoning_deltas: Mutex<Vec<String>>,
    }

    impl RecordingObserver {
        fn deltas(&self) -> Vec<String> {
            self.deltas.lock().unwrap().clone()
        }

        fn reasoning_deltas(&self) -> Vec<String> {
            self.reasoning_deltas.lock().unwrap().clone()
        }

        fn text(&self) -> String {
            self.deltas.lock().unwrap().concat()
        }
    }

    impl ModelStreamObserver for RecordingObserver {
        fn on_reasoning_delta(&self, delta: &str) {
            self.reasoning_deltas.lock().unwrap().push(delta.to_owned());
        }

        fn on_text_delta(&self, delta: &str) {
            self.deltas.lock().unwrap().push(delta.to_owned());
        }
    }

    fn context() -> ModelContext {
        ModelContext {
            agent_did: AgentDid::try_from("did:web:local.soma".to_owned()).unwrap(),
            device_id: DeviceId::from(uuid::Uuid::from_u128(2)),
            task_id: TaskId::from(uuid::Uuid::from_u128(3)),
            max_response_bytes: 32 * 1024,
        }
    }

    fn context_with_budget(max_response_bytes: usize) -> ModelContext {
        ModelContext {
            max_response_bytes,
            ..context()
        }
    }

    fn text_request(text: &str) -> ModelRequest {
        ModelRequest {
            messages: vec![user(text)],
            tools: Vec::new(),
            max_tokens: None,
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

    fn mcp_request() -> ModelRequest {
        ModelRequest {
            messages: vec![
                user("call echo"),
                agent_core::model::ModelMessage {
                    role: ModelRole::Assistant,
                    text: String::new(),
                    tool_call_id: None,
                    tool_calls: vec![ModelToolCall {
                        call_id: "call-1".to_owned(),
                        name: "mcp/alpha/echo".to_owned(),
                        arguments: json!({"text": "hi"}),
                    }],
                },
                agent_core::model::ModelMessage {
                    role: ModelRole::Tool,
                    text: "echoed".to_owned(),
                    tool_call_id: Some("call-1".to_owned()),
                    tool_calls: Vec::new(),
                },
            ],
            tools: vec![agent_core::model::ModelToolDefinition {
                name: "mcp/alpha/echo".to_owned(),
                description: "Echo".to_owned(),
                input_schema: json!({"type": "object"}),
            }],
            max_tokens: None,
        }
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
            max_tokens: None,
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
            max_tokens: None,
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
            max_tokens: None,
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
            max_tokens: None,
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
            max_tokens: None,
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
            max_tokens: None,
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
                        tools: Vec::new(),
                        max_tokens: None,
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
                        tools: Vec::new(),
                        max_tokens: None,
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
                    max_tokens: None,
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
                        tools: Vec::new(),
                        max_tokens: None,
                    }
                )
                .await
                .unwrap_err(),
            ModelProviderError::InvalidResponse(ModelResponseIssue::MalformedProtocol)
        );
    }

    #[tokio::test]
    async fn streams_text_deltas_across_arbitrary_byte_boundaries() {
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"lo 你好\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        );
        let transport = ChunkedTransport::new(body, 7);
        let provider = ChatCompletionsProvider::new(transport.clone(), "deepseek-chat");
        let observer = RecordingObserver::default();
        let response = provider
            .generate_stream(
                &context(),
                &ModelRequest {
                    messages: vec![user("hello")],
                    tools: Vec::new(),
                    max_tokens: None,
                },
                &observer,
            )
            .await
            .unwrap();

        assert_eq!(response.text, "Hello 你好");
        assert_eq!(
            observer.deltas(),
            vec!["Hel".to_owned(), "lo 你好".to_owned()]
        );
        let sent = transport.sent();
        assert_eq!(sent.len(), 1);
        let sent_body: Value = serde_json::from_slice(&sent[0]).unwrap();
        assert_eq!(sent_body["stream"], true);
    }

    #[tokio::test]
    async fn streams_reasoning_and_answer_deltas_separately() {
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Think \"},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"first\",\"content\":\"Ans\"},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"wer\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        );
        let provider =
            ChatCompletionsProvider::new(ChunkedTransport::new(body, 13), "deepseek-chat");
        let observer = RecordingObserver::default();
        let response = provider
            .generate_stream(
                &context(),
                &ModelRequest {
                    messages: vec![user("hello")],
                    tools: Vec::new(),
                    max_tokens: None,
                },
                &observer,
            )
            .await
            .unwrap();

        assert_eq!(response.reasoning, "Think first");
        assert_eq!(response.text, "Answer");
        assert_eq!(
            observer.reasoning_deltas(),
            vec!["Think ".to_owned(), "first".to_owned()]
        );
        assert_eq!(observer.deltas(), vec!["Ans".to_owned(), "wer".to_owned()]);
    }

    #[tokio::test]
    async fn streams_and_assembles_fragmented_tool_calls() {
        let events = [
            json!({
                "choices": [{
                    "delta": {
                        "content": "Checking ",
                        "tool_calls": [{
                            "index": 0,
                            "id": "call-1",
                            "function": {"name": "memory_search", "arguments": ""}
                        }]
                    },
                    "finish_reason": null
                }]
            }),
            json!({
                "choices": [{
                    "delta": {
                        "tool_calls": [{
                            "index": 0,
                            "function": {"arguments": "{\"query\":\"tea\"}"}
                        }]
                    },
                    "finish_reason": null
                }]
            }),
            json!({
                "choices": [{"delta": {}, "finish_reason": "tool_calls"}]
            }),
        ];
        let mut body = String::new();
        for event in events {
            body.push_str(&format!("data: {event}\n\n"));
        }
        body.push_str("data: [DONE]\n\n");
        let transport = ChunkedTransport::new(&body, 11);
        let provider = ChatCompletionsProvider::new(transport, "deepseek-chat");
        let observer = RecordingObserver::default();
        let response = provider
            .generate_stream(
                &context(),
                &ModelRequest {
                    messages: vec![user("hi")],
                    tools: Vec::new(),
                    max_tokens: None,
                },
                &observer,
            )
            .await
            .unwrap();

        assert_eq!(response.stop_reason, ModelStopReason::ToolCalls);
        assert_eq!(response.text, "Checking ");
        assert_eq!(
            response.tool_calls,
            vec![ModelToolCall {
                call_id: "call-1".to_owned(),
                name: "memory_search".to_owned(),
                arguments: json!({"query": "tea"}),
            }]
        );
        assert_eq!(observer.text(), "Checking ");
    }

    #[tokio::test]
    async fn falls_back_to_whole_json_responses_from_non_streaming_providers() {
        let transport = FakeTransport::responding(chat_response(Some("hi"), None, "stop"));
        let provider = ChatCompletionsProvider::new(transport, "deepseek-chat");
        let observer = RecordingObserver::default();
        let response = provider
            .generate_stream(
                &context(),
                &ModelRequest {
                    messages: vec![user("hello")],
                    tools: Vec::new(),
                    max_tokens: None,
                },
                &observer,
            )
            .await
            .unwrap();

        assert_eq!(response.text, "hi");
        assert_eq!(observer.deltas(), vec!["hi".to_owned()]);
    }

    #[tokio::test]
    async fn rejects_a_malformed_stream_event() {
        let transport = ChunkedTransport::new("data: not-json\n\n", 5);
        let provider = ChatCompletionsProvider::new(transport, "deepseek-chat");
        let observer = RecordingObserver::default();
        let error = provider
            .generate_stream(
                &context(),
                &ModelRequest {
                    messages: vec![user("hello")],
                    tools: Vec::new(),
                    max_tokens: None,
                },
                &observer,
            )
            .await
            .unwrap_err();

        assert_eq!(
            error,
            ModelProviderError::InvalidResponse(ModelResponseIssue::MalformedProtocol)
        );
    }

    #[tokio::test]
    async fn maps_mcp_tool_names_to_wire_safe_aliases_and_back() {
        let request = mcp_request();
        let wire_name = ToolNameAliases::for_request(&request).wire_name("mcp/alpha/echo");
        assert!(wire_safe(&wire_name));
        assert_ne!(wire_name, "mcp/alpha/echo");

        let transport = FakeTransport::responding(chat_response(
            None,
            Some(json!([{
                "id": "call-1",
                "function": {
                    "name": wire_name,
                    "arguments": "{}"
                }
            }])),
            "tool_calls",
        ));
        let provider = ChatCompletionsProvider::new(transport.clone(), "deepseek-chat");
        let response = provider.generate(&context(), &request).await.unwrap();

        assert_eq!(response.tool_calls[0].name, "mcp/alpha/echo");
        let sent = transport.sent();
        let body: Value = serde_json::from_slice(&sent[0]).unwrap();
        assert_eq!(body["tools"][0]["function"]["name"], wire_name);
        assert_eq!(
            body["messages"][1]["tool_calls"][0]["function"]["name"],
            wire_name
        );
    }

    #[tokio::test]
    async fn stops_streaming_once_response_budget_is_exceeded() {
        let event =
            b"data: {\"choices\":[{\"delta\":{\"content\":\"0123456789\"},\"finish_reason\":null}]}\n\n";
        let mut chunks = vec![event.to_vec(); 12];
        chunks.push(b"data: [DONE]\n\n".to_vec());
        let transport = ChunkedTransport::from_chunks(chunks);
        let provider = ChatCompletionsProvider::new(transport.clone(), "deepseek-chat");
        let observer = RecordingObserver::default();
        let result = provider
            .generate_stream(&context_with_budget(16), &text_request("hello"), &observer)
            .await;

        assert_eq!(result, Err(ModelProviderError::ResponseTooLarge));
        assert_eq!(observer.deltas(), vec!["0123456789".to_owned()]);
        assert_eq!(transport.delivered(), 2);
    }

    #[tokio::test]
    async fn bounds_oversized_stream_frames_without_emitting_deltas() {
        let line = format!(
            "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{}\"}},\"finish_reason\":null}}]}}\n\n",
            "x".repeat(200_000)
        );
        let chunks: Vec<Vec<u8>> = line
            .as_bytes()
            .chunks(1024)
            .map(|chunk| chunk.to_vec())
            .collect();
        let total = chunks.len();
        let transport = ChunkedTransport::from_chunks(chunks);
        let provider = ChatCompletionsProvider::new(transport.clone(), "deepseek-chat");
        let observer = RecordingObserver::default();
        let result = provider
            .generate_stream(&context_with_budget(32), &text_request("hello"), &observer)
            .await;

        assert_eq!(result, Err(ModelProviderError::ResponseTooLarge));
        assert!(observer.deltas().is_empty());
        assert!(transport.delivered() < total);
    }

    #[tokio::test]
    async fn enforces_response_budget_for_reasoning_and_tool_arguments() {
        let reasoning_chunks = vec![
            b"data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"0123456789\"},\"finish_reason\":null}]}\n\n".to_vec(),
            b"data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"0123456789\"},\"finish_reason\":null}]}\n\n".to_vec(),
        ];
        let reasoning_transport = ChunkedTransport::from_chunks(reasoning_chunks);
        let reasoning_provider =
            ChatCompletionsProvider::new(reasoning_transport.clone(), "deepseek-chat");
        let reasoning_observer = RecordingObserver::default();
        let reasoning = reasoning_provider
            .generate_stream(
                &context_with_budget(16),
                &text_request("hello"),
                &reasoning_observer,
            )
            .await;
        assert_eq!(reasoning, Err(ModelProviderError::ResponseTooLarge));
        assert_eq!(
            reasoning_observer.reasoning_deltas(),
            vec!["0123456789".to_owned()]
        );
        assert_eq!(reasoning_transport.delivered(), 2);

        let tool_chunks = vec![
            b"data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"run_script\",\"arguments\":\"{\\\"x\\\":\\\"\"}}]},\"finish_reason\":null}]}\n\n".to_vec(),
            b"data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"0123456789\"}}]},\"finish_reason\":null}]}\n\n".to_vec(),
            b"data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"0123456789\"}}]},\"finish_reason\":null}]}\n\n".to_vec(),
        ];
        let tool_transport = ChunkedTransport::from_chunks(tool_chunks);
        let tool_provider = ChatCompletionsProvider::new(tool_transport.clone(), "deepseek-chat");
        let tool_observer = RecordingObserver::default();
        let tools = tool_provider
            .generate_stream(
                &context_with_budget(24),
                &text_request("hello"),
                &tool_observer,
            )
            .await;
        assert_eq!(tools, Err(ModelProviderError::ResponseTooLarge));
        assert_eq!(tool_transport.delivered(), 2);
    }

    #[tokio::test]
    async fn enforces_response_budget_for_non_streaming_generate() {
        let response = chat_response(Some(&"x".repeat(200)), None, "stop");
        let transport = FakeTransport::responding(response);
        let provider = ChatCompletionsProvider::new(transport, "deepseek-chat");
        let result = provider
            .generate(&context_with_budget(32), &text_request("hello"))
            .await;
        assert_eq!(result, Err(ModelProviderError::ResponseTooLarge));
    }

    #[tokio::test]
    async fn restores_mcp_tool_names_from_streamed_tool_calls() {
        let request = mcp_request();
        let wire_name = ToolNameAliases::for_request(&request).wire_name("mcp/alpha/echo");
        let events = [
            json!({
                "choices": [{
                    "delta": {
                        "tool_calls": [{
                            "index": 0,
                            "id": "call-2",
                            "function": {
                                "name": wire_name,
                                "arguments": "{\"text\":\"hi\"}"
                            }
                        }]
                    },
                    "finish_reason": null
                }]
            }),
            json!({
                "choices": [{"delta": {}, "finish_reason": "tool_calls"}]
            }),
        ];
        let mut body = String::new();
        for event in events {
            body.push_str(&format!("data: {event}\n\n"));
        }
        body.push_str("data: [DONE]\n\n");
        let transport = ChunkedTransport::new(&body, 9);
        let provider = ChatCompletionsProvider::new(transport.clone(), "deepseek-chat");
        let observer = RecordingObserver::default();
        let response = provider
            .generate_stream(&context(), &request, &observer)
            .await
            .unwrap();

        assert_eq!(
            response.tool_calls,
            vec![ModelToolCall {
                call_id: "call-2".to_owned(),
                name: "mcp/alpha/echo".to_owned(),
                arguments: json!({"text": "hi"}),
            }]
        );
        let sent = transport.sent();
        let body: Value = serde_json::from_slice(&sent[0]).unwrap();
        assert_eq!(body["tools"][0]["function"]["name"], wire_name);
    }

    #[test]
    fn preserves_safe_tool_names_and_avoids_alias_collisions() {
        let request = ModelRequest {
            messages: vec![user("call")],
            tools: vec![
                agent_core::model::ModelToolDefinition {
                    name: "mcp/alpha/echo".to_owned(),
                    description: String::new(),
                    input_schema: json!({"type": "object"}),
                },
                agent_core::model::ModelToolDefinition {
                    name: "mcp_alpha_echo".to_owned(),
                    description: String::new(),
                    input_schema: json!({"type": "object"}),
                },
            ],
            max_tokens: None,
        };
        let aliases = ToolNameAliases::for_request(&request);
        let mcp_wire = aliases.wire_name("mcp/alpha/echo");
        let safe_wire = aliases.wire_name("mcp_alpha_echo");

        assert_eq!(safe_wire, "mcp_alpha_echo");
        assert!(wire_safe(&mcp_wire));
        assert_ne!(mcp_wire, safe_wire);
    }

    #[tokio::test]
    async fn exposes_tool_call_support() {
        let provider = ChatCompletionsProvider::new(FakeTransport::default(), "deepseek-chat");
        assert!(provider.supports_tool_calls());
    }

    #[tokio::test]
    async fn normalizes_usage_and_sends_max_tokens_only_when_requested() {
        let transport = FakeTransport::responding(json!({
            "choices": [{
                "message": {"role": "assistant", "content": "ok"},
                "finish_reason": "stop",
            }],
            "usage": {"prompt_tokens": 42, "completion_tokens": 7},
        }));
        let provider = ChatCompletionsProvider::new(transport.clone(), "deepseek-chat");
        let response = provider
            .generate(
                &context(),
                &ModelRequest {
                    messages: vec![user("hi")],
                    tools: Vec::new(),
                    max_tokens: Some(256),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            response.usage,
            Some(ModelUsage {
                prompt_tokens: 42,
                completion_tokens: 7,
            })
        );
        let body: Value = serde_json::from_slice(&transport.sent()[0]).unwrap();
        assert_eq!(body["max_tokens"], 256);

        let transport = FakeTransport::responding(chat_response(Some("ok"), None, "stop"));
        let provider = ChatCompletionsProvider::new(transport.clone(), "deepseek-chat");
        let response = provider
            .generate(
                &context(),
                &ModelRequest {
                    messages: vec![user("hi")],
                    tools: Vec::new(),
                    max_tokens: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(response.usage, None);
        let body: Value = serde_json::from_slice(&transport.sent()[0]).unwrap();
        assert!(body.get("max_tokens").is_none());
    }

    #[tokio::test]
    async fn collects_streamed_usage_from_the_final_chunk() {
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":2}}\n\n",
            "data: [DONE]\n\n",
        );
        let transport = ChunkedTransport::new(body, 5);
        let provider = ChatCompletionsProvider::new(transport, "deepseek-chat");
        let observer = RecordingObserver::default();
        let response = provider
            .generate_stream(
                &context(),
                &ModelRequest {
                    messages: vec![user("hi")],
                    tools: Vec::new(),
                    max_tokens: None,
                },
                &observer,
            )
            .await
            .unwrap();
        assert_eq!(
            response.usage,
            Some(ModelUsage {
                prompt_tokens: 9,
                completion_tokens: 2,
            })
        );
    }

    #[tokio::test]
    async fn maps_context_overflow_transport_errors_to_the_stable_provider_error() {
        let provider = ChatCompletionsProvider::new(
            FakeTransport::failing(ModelTransportError::ContextOverflow),
            "deepseek-chat",
        );
        assert_eq!(
            provider
                .generate(
                    &context(),
                    &ModelRequest {
                        messages: vec![user("hi")],
                        tools: Vec::new(),
                        max_tokens: None,
                    },
                )
                .await
                .unwrap_err(),
            ModelProviderError::ContextOverflow
        );
    }
}
