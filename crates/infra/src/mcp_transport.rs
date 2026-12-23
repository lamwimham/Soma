//! Concrete MCP transports: Streamable HTTP (JSON or SSE replies) and newline-delimited stdio.
//!
//! Both adapters implement `McpTransport`; `McpManager` owns timeouts and lifecycle. Credentials
//! are placed only into the outbound request or child environment and never appear in errors.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::security::HttpsEndpoint;
use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex as AsyncMutex;
use zeroize::Zeroizing;

use crate::mcp::{
    McpServerConfig, McpTransport, McpTransportConfig, McpTransportError, McpTransportFactory,
};

const MAX_JSONRPC_LINE: usize = 1024 * 1024;
const MAX_SKIPPED_LINES: usize = 128;
const TRANSPORT_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone)]
pub struct McpHttpResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl McpHttpResponse {
    pub fn new(status: u16, headers: Vec<(String, String)>, body: Vec<u8>) -> Self {
        Self {
            status,
            headers,
            body,
        }
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// Outbound HTTP boundary; production uses `ReqwestMcpHttpClient`, tests inject a fake.
#[async_trait]
pub trait McpHttpClient: Send + Sync {
    async fn post(
        &self,
        endpoint: &HttpsEndpoint,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        timeout: Duration,
    ) -> Result<McpHttpResponse, McpTransportError>;
}

pub struct ReqwestMcpHttpClient {
    client: reqwest::Client,
}

impl ReqwestMcpHttpClient {
    pub fn new() -> Result<Self, McpTransportError> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TRANSPORT_TIMEOUT)
            .build()
            .map_err(|_| McpTransportError::Unavailable)?;
        Ok(Self { client })
    }
}

#[async_trait]
impl McpHttpClient for ReqwestMcpHttpClient {
    async fn post(
        &self,
        endpoint: &HttpsEndpoint,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        timeout: Duration,
    ) -> Result<McpHttpResponse, McpTransportError> {
        let mut request = self
            .client
            .post(endpoint.as_str())
            .timeout(timeout)
            .body(body);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        let response = request
            .send()
            .await
            .map_err(|_| McpTransportError::Unavailable)?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_owned(),
                    value.to_str().unwrap_or_default().to_owned(),
                )
            })
            .collect();
        let body = response
            .bytes()
            .await
            .map(|bytes| bytes.to_vec())
            .map_err(|_| McpTransportError::Unavailable)?;
        Ok(McpHttpResponse {
            status,
            headers,
            body,
        })
    }
}

/// Streamable HTTP MCP transport: JSON-RPC over POST, optional SSE reply, session header.
pub struct HttpMcpTransport {
    endpoint: HttpsEndpoint,
    authorization: Option<Zeroizing<String>>,
    client: Arc<dyn McpHttpClient>,
    session_id: Mutex<Option<String>>,
    next_id: AtomicU64,
    closed: AtomicBool,
}

impl HttpMcpTransport {
    pub fn new(endpoint: HttpsEndpoint, client: Arc<dyn McpHttpClient>) -> Self {
        Self {
            endpoint,
            authorization: None,
            client,
            session_id: Mutex::new(None),
            next_id: AtomicU64::new(0),
            closed: AtomicBool::new(false),
        }
    }

    /// Authorization header value (for example `Bearer <token>`), kept only inside the transport.
    pub fn with_authorization(mut self, authorization: Zeroizing<String>) -> Self {
        self.authorization = Some(authorization);
        self
    }

    fn headers(&self) -> Vec<(String, String)> {
        let mut headers = vec![
            (
                "Accept".to_owned(),
                "application/json, text/event-stream".to_owned(),
            ),
            ("Content-Type".to_owned(), "application/json".to_owned()),
        ];
        if let Some(authorization) = &self.authorization {
            headers.push(("Authorization".to_owned(), authorization.to_string()));
        }
        if let Ok(session) = self.session_id.lock() {
            if let Some(session) = session.as_ref() {
                headers.push(("Mcp-Session-Id".to_owned(), session.clone()));
            }
        }
        headers
    }

    fn capture_session(&self, response: &McpHttpResponse) {
        if let Some(session) = response.header("mcp-session-id") {
            if !session.is_empty() {
                if let Ok(mut current) = self.session_id.lock() {
                    *current = Some(session.to_owned());
                }
            }
        }
    }

    async fn post(
        &self,
        envelope: Value,
        expected_id: Option<u64>,
    ) -> Result<Value, McpTransportError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(McpTransportError::Disconnected);
        }
        let body = serde_json::to_vec(&envelope).map_err(|_| McpTransportError::Protocol)?;
        let response = self
            .client
            .post(&self.endpoint, self.headers(), body, TRANSPORT_TIMEOUT)
            .await?;
        self.capture_session(&response);
        match response.status {
            401 | 403 => return Err(McpTransportError::Unauthorized),
            200..=299 => {}
            _ => return Err(McpTransportError::Unavailable),
        }
        // Notifications may be acknowledged with an empty body; replies are not expected.
        let Some(expected_id) = expected_id else {
            return Ok(Value::Null);
        };
        decode_jsonrpc_reply(
            response
                .header("content-type")
                .unwrap_or("application/json"),
            &response.body,
            expected_id,
        )
    }
}

fn decode_jsonrpc_reply(
    content_type: &str,
    body: &[u8],
    expected_id: u64,
) -> Result<Value, McpTransportError> {
    if content_type.contains("text/event-stream") {
        let text = std::str::from_utf8(body).map_err(|_| McpTransportError::Protocol)?;
        let mut data = Vec::new();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if let Some(payload) = line.strip_prefix("data:") {
                data.push(payload.trim_start());
            } else if line.is_empty() && !data.is_empty() {
                let joined = data.join("\n");
                data.clear();
                if let Ok(value) = serde_json::from_str::<Value>(&joined) {
                    if value.get("id") == Some(&json!(expected_id)) {
                        return jsonrpc_result(value);
                    }
                }
            }
        }
        if !data.is_empty() {
            let joined = data.join("\n");
            if let Ok(value) = serde_json::from_str::<Value>(&joined) {
                if value.get("id") == Some(&json!(expected_id)) {
                    return jsonrpc_result(value);
                }
            }
        }
        return Err(McpTransportError::Protocol);
    }
    let value: Value = serde_json::from_slice(body).map_err(|_| McpTransportError::Protocol)?;
    if value.get("id") != Some(&json!(expected_id)) {
        return Err(McpTransportError::Protocol);
    }
    jsonrpc_result(value)
}

fn jsonrpc_result(value: Value) -> Result<Value, McpTransportError> {
    if value.get("error").is_some() {
        return Err(McpTransportError::Protocol);
    }
    Ok(value.get("result").cloned().unwrap_or(Value::Null))
}

#[async_trait]
impl McpTransport for HttpMcpTransport {
    async fn request(&self, method: &str, params: Value) -> Result<Value, McpTransportError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        let envelope = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        self.post(envelope, Some(id)).await
    }

    async fn notify(&self, method: &str, params: Value) -> Result<(), McpTransportError> {
        let envelope = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        self.post(envelope, None).await.map(|_| ())
    }

    async fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

struct StdioSession {
    reader: BufReader<Box<dyn AsyncRead + Send + Unpin>>,
    writer: Box<dyn AsyncWrite + Send + Unpin>,
    child: Option<Child>,
    closed: bool,
}

/// Newline-delimited JSON-RPC over a child process or any injected reader/writer pair.
pub struct StdioMcpTransport {
    session: AsyncMutex<StdioSession>,
    next_id: AtomicU64,
}

impl StdioMcpTransport {
    pub fn new(
        reader: impl AsyncRead + Send + Unpin + 'static,
        writer: impl AsyncWrite + Send + Unpin + 'static,
    ) -> Self {
        Self {
            session: AsyncMutex::new(StdioSession {
                reader: BufReader::new(Box::new(reader)),
                writer: Box::new(writer),
                child: None,
                closed: false,
            }),
            next_id: AtomicU64::new(0),
        }
    }

    pub fn spawn(
        program: &Path,
        args: &[String],
        env: &BTreeMap<String, String>,
        credential: Option<&str>,
    ) -> Result<Self, McpTransportError> {
        let mut command = Command::new(program);
        command
            .args(args)
            .envs(env)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        if let Some(credential) = credential {
            command.env("SOMA_MCP_CREDENTIAL", credential);
        }
        let mut child = command
            .spawn()
            .map_err(|_| McpTransportError::Unavailable)?;
        let stdin = child.stdin.take().ok_or(McpTransportError::Unavailable)?;
        let stdout = child.stdout.take().ok_or(McpTransportError::Unavailable)?;
        Ok(Self {
            session: AsyncMutex::new(StdioSession {
                reader: BufReader::new(Box::new(stdout)),
                writer: Box::new(stdin),
                child: Some(child),
                closed: false,
            }),
            next_id: AtomicU64::new(0),
        })
    }

    async fn send_line(
        session: &mut StdioSession,
        envelope: &Value,
    ) -> Result<(), McpTransportError> {
        let mut line = serde_json::to_vec(envelope).map_err(|_| McpTransportError::Protocol)?;
        line.push(b'\n');
        session
            .writer
            .write_all(&line)
            .await
            .map_err(|_| McpTransportError::Disconnected)?;
        session
            .writer
            .flush()
            .await
            .map_err(|_| McpTransportError::Disconnected)?;
        Ok(())
    }

    async fn read_line(
        reader: &mut BufReader<Box<dyn AsyncRead + Send + Unpin>>,
    ) -> Result<Option<Vec<u8>>, McpTransportError> {
        let mut line = Vec::new();
        loop {
            let available = reader
                .fill_buf()
                .await
                .map_err(|_| McpTransportError::Disconnected)?;
            if available.is_empty() {
                return if line.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(line))
                };
            }
            if let Some(position) = available.iter().position(|byte| *byte == b'\n') {
                if line.len() + position > MAX_JSONRPC_LINE {
                    return Err(McpTransportError::Protocol);
                }
                line.extend_from_slice(&available[..position]);
                reader.consume(position + 1);
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return Ok(Some(line));
            }
            if line.len() + available.len() > MAX_JSONRPC_LINE {
                return Err(McpTransportError::Protocol);
            }
            let length = available.len();
            line.extend_from_slice(available);
            reader.consume(length);
        }
    }
}

#[async_trait]
impl McpTransport for StdioMcpTransport {
    async fn request(&self, method: &str, params: Value) -> Result<Value, McpTransportError> {
        let mut session = self.session.lock().await;
        if session.closed {
            return Err(McpTransportError::Disconnected);
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        let envelope = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        Self::send_line(&mut session, &envelope).await?;
        for _ in 0..MAX_SKIPPED_LINES {
            let Some(line) = Self::read_line(&mut session.reader).await? else {
                return Err(McpTransportError::Disconnected);
            };
            if line.is_empty() {
                continue;
            }
            let value: Value =
                serde_json::from_slice(&line).map_err(|_| McpTransportError::Protocol)?;
            let Some(object) = value.as_object() else {
                return Err(McpTransportError::Protocol);
            };
            if object.get("id").is_none() {
                // Server notification; not a reply to this request.
                continue;
            }
            if object.get("method").is_some() {
                // Server-initiated request; this client does not serve them.
                return Err(McpTransportError::Protocol);
            }
            if object.get("id") != Some(&json!(id)) {
                continue;
            }
            return jsonrpc_result(value);
        }
        Err(McpTransportError::Protocol)
    }

    async fn notify(&self, method: &str, params: Value) -> Result<(), McpTransportError> {
        let mut session = self.session.lock().await;
        if session.closed {
            return Err(McpTransportError::Disconnected);
        }
        let envelope = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        Self::send_line(&mut session, &envelope).await
    }

    async fn close(&self) {
        let mut session = self.session.lock().await;
        if session.closed {
            return;
        }
        session.closed = true;
        let _ = session.writer.shutdown().await;
        if let Some(mut child) = session.child.take() {
            let _ = child.kill().await;
        }
    }
}

/// Production factory: reqwest-backed HTTP and spawned stdio children. Tests can replace the HTTP
/// client; stdio tests use `StdioMcpTransport::new` directly.
pub struct InfraMcpTransportFactory {
    http: Arc<dyn McpHttpClient>,
}

impl InfraMcpTransportFactory {
    pub fn new() -> Result<Self, McpTransportError> {
        Ok(Self {
            http: Arc::new(ReqwestMcpHttpClient::new()?),
        })
    }

    pub fn with_client(http: Arc<dyn McpHttpClient>) -> Self {
        Self { http }
    }
}

#[async_trait]
impl McpTransportFactory for InfraMcpTransportFactory {
    async fn open(
        &self,
        config: &McpServerConfig,
        credential: Option<Zeroizing<Vec<u8>>>,
    ) -> Result<Arc<dyn McpTransport>, McpTransportError> {
        match &config.transport {
            McpTransportConfig::Http { endpoint } => {
                let authorization = match credential {
                    Some(bytes) => {
                        let token = std::str::from_utf8(&bytes)
                            .map_err(|_| McpTransportError::Unavailable)?;
                        Some(Zeroizing::new(format!("Bearer {token}")))
                    }
                    None => None,
                };
                let mut transport = HttpMcpTransport::new(endpoint.clone(), Arc::clone(&self.http));
                if let Some(authorization) = authorization {
                    transport = transport.with_authorization(authorization);
                }
                Ok(Arc::new(transport))
            }
            McpTransportConfig::Stdio { program, args, env } => {
                let credential = match credential {
                    Some(bytes) => Some(
                        String::from_utf8(bytes.to_vec())
                            .map_err(|_| McpTransportError::Unavailable)?,
                    ),
                    None => None,
                };
                let transport =
                    StdioMcpTransport::spawn(program, args, env, credential.as_deref())?;
                Ok(Arc::new(transport))
            }
        }
    }
}
