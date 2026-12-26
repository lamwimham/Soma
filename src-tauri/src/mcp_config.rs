//! 桌面 MCP 配置：从 app-data 读取显式服务器，并只在本地策略中放行对应的工具动作。
//!
//! 配置文件不含凭据。证书记录与远程资源/提示读取留给后续 UI；stdio 服务器继承应用环境。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_core::security::HttpsEndpoint;
use agent_infra::mcp::{McpServerConfig, McpServerId, McpTransportConfig};
use serde::Deserialize;

const MCP_CONFIG_FILE: &str = "mcp.json";
const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 15_000;
const DEFAULT_REQUEST_TIMEOUT_MS: u64 = 30_000;
const MAX_TIMEOUT_MS: u64 = 600_000;
const MAX_SERVERS: usize = 32;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum McpConfigError {
    #[error("mcp.json could not be read")]
    Unreadable,
    #[error("mcp.json is invalid")]
    InvalidFormat,
    #[error("too many MCP servers are configured")]
    TooManyServers,
    #[error("MCP server entry {0} is invalid")]
    InvalidServer(usize),
    #[error("MCP server ids must be unique")]
    DuplicateServer,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct McpFile {
    #[serde(default)]
    servers: Vec<McpServerFile>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct McpServerFile {
    id: String,
    #[serde(default = "default_enabled")]
    enabled: bool,
    #[serde(default = "default_connect_timeout_ms")]
    connect_timeout_ms: u64,
    #[serde(default = "default_request_timeout_ms")]
    request_timeout_ms: u64,
    transport: McpTransportFile,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum McpTransportFile {
    Http {
        endpoint: String,
    },
    Stdio {
        program: PathBuf,
        #[serde(default)]
        args: Vec<String>,
    },
}

fn default_enabled() -> bool {
    true
}

fn default_connect_timeout_ms() -> u64 {
    DEFAULT_CONNECT_TIMEOUT_MS
}

fn default_request_timeout_ms() -> u64 {
    DEFAULT_REQUEST_TIMEOUT_MS
}

/// 读取 app-data 下的 `mcp.json`；文件不存在时等价于未配置服务器。
pub(crate) fn load(data_directory: &Path) -> Result<Vec<McpServerConfig>, McpConfigError> {
    let path = data_directory.join(MCP_CONFIG_FILE);
    let body = match std::fs::read(&path) {
        Ok(body) => body,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(McpConfigError::Unreadable),
    };
    let file: McpFile = serde_json::from_slice(&body).map_err(|_| McpConfigError::InvalidFormat)?;
    if file.servers.len() > MAX_SERVERS {
        return Err(McpConfigError::TooManyServers);
    }
    let mut servers = Vec::with_capacity(file.servers.len());
    let mut ids = BTreeSet::new();
    for (index, raw) in file.servers.into_iter().enumerate() {
        let id = McpServerId::try_from(raw.id.as_str())
            .map_err(|_| McpConfigError::InvalidServer(index))?;
        if !ids.insert(id.clone()) {
            return Err(McpConfigError::DuplicateServer);
        }
        let transport = match raw.transport {
            McpTransportFile::Http { endpoint } => McpTransportConfig::Http {
                endpoint: HttpsEndpoint::try_from(endpoint.as_str())
                    .map_err(|_| McpConfigError::InvalidServer(index))?,
            },
            McpTransportFile::Stdio { program, args } => {
                if program.as_os_str().is_empty() || !program.is_absolute() {
                    return Err(McpConfigError::InvalidServer(index));
                }
                McpTransportConfig::Stdio {
                    program,
                    args,
                    env: Default::default(),
                }
            }
        };
        let connect_timeout =
            bounded_timeout(raw.connect_timeout_ms).ok_or(McpConfigError::InvalidServer(index))?;
        let request_timeout =
            bounded_timeout(raw.request_timeout_ms).ok_or(McpConfigError::InvalidServer(index))?;
        let mut server = McpServerConfig::new(id, transport);
        server.enabled = raw.enabled;
        server.connect_timeout = connect_timeout;
        server.request_timeout = request_timeout;
        servers.push(server);
    }
    Ok(servers)
}

fn bounded_timeout(milliseconds: u64) -> Option<Duration> {
    if milliseconds == 0 || milliseconds > MAX_TIMEOUT_MS {
        None
    } else {
        Some(Duration::from_millis(milliseconds))
    }
}

/// 在开发/桌面策略基础上为每个已配置服务器追加最小权限的 `mcp.invoke` 与 `mcp.read` 规则。
///
/// HTTP 服务器绑定其 HTTPS 端点；stdio 服务器使用本地目的地。批准路径仍由共享政策、
/// 交互审批、grant 与审计处理，这里只声明目标可被评估。
pub(crate) fn policy_with_mcp_rules(
    policy_document: Option<String>,
    servers: &[McpServerConfig],
) -> Result<Option<String>, ()> {
    let Some(document) = policy_document else {
        return Ok(None);
    };
    if servers.is_empty() {
        return Ok(Some(document));
    }
    let mut root: serde_json::Value = serde_json::from_str(&document).map_err(|_| ())?;
    let rules = root
        .get_mut("rules")
        .and_then(serde_json::Value::as_array_mut)
        .ok_or(())?;
    for server in servers {
        for action_id in ["mcp.invoke", "mcp.read"] {
            let mut rule = serde_json::json!({
                "action_id": action_id,
                "resource": format!("mcp/{}", server.id.as_str()),
                "max_data_scope": "agent_private",
            });
            if let McpTransportConfig::Http { endpoint } = &server.transport {
                rule["destination"] = serde_json::Value::String(endpoint.as_str().to_owned());
            }
            rules.push(rule);
        }
    }
    serde_json::to_string(&root).map(Some).map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn temporary_directory() -> PathBuf {
        let path = std::env::temp_dir().join(format!("soma-mcp-config-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn write(directory: &Path, body: &str) {
        std::fs::write(directory.join(MCP_CONFIG_FILE), body).unwrap();
    }

    #[test]
    fn missing_file_means_no_servers() {
        let directory = temporary_directory();
        assert!(load(&directory).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn loads_stdio_and_http_servers() {
        let directory = temporary_directory();
        write(
            &directory,
            r#"{
              "servers": [
                {"id": "local", "transport": {"type": "stdio", "program": "/bin/echo", "args": ["hello"]}},
                {
                  "id": "remote",
                  "enabled": false,
                  "connect_timeout_ms": 2000,
                  "request_timeout_ms": 4000,
                  "transport": {"type": "http", "endpoint": "https://mcp.example/rpc"}
                }
              ]
            }"#,
        );
        let servers = load(&directory).unwrap();
        assert_eq!(servers.len(), 2);
        let local = &servers[0];
        assert_eq!(local.id.as_str(), "local");
        assert!(local.enabled);
        assert!(matches!(
            &local.transport,
            McpTransportConfig::Stdio { program, args, env }
                if program == &PathBuf::from("/bin/echo") && args == &vec!["hello".to_owned()] && env.is_empty()
        ));
        let remote = &servers[1];
        assert!(!remote.enabled);
        assert_eq!(remote.connect_timeout, Duration::from_millis(2000));
        assert_eq!(remote.request_timeout, Duration::from_millis(4000));
        assert!(matches!(
            &remote.transport,
            McpTransportConfig::Http { endpoint } if endpoint.as_str() == "https://mcp.example/rpc"
        ));
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn rejects_duplicate_invalid_and_relative_entries() {
        let directory = temporary_directory();
        write(
            &directory,
            r#"{"servers": [{"id": "a", "transport": {"type": "stdio", "program": "/bin/echo"}}, {"id": "a", "transport": {"type": "stdio", "program": "/bin/echo"}}]}"#,
        );
        assert!(matches!(
            load(&directory),
            Err(McpConfigError::DuplicateServer)
        ));
        write(
            &directory,
            r#"{"servers": [{"id": "a", "transport": {"type": "stdio", "program": "echo"}}]}"#,
        );
        assert!(matches!(
            load(&directory),
            Err(McpConfigError::InvalidServer(0))
        ));
        write(
            &directory,
            r#"{"servers": [{"id": "a", "transport": {"type": "http", "endpoint": "http://mcp.example/rpc"}}]}"#,
        );
        assert!(matches!(
            load(&directory),
            Err(McpConfigError::InvalidServer(0))
        ));
        write(
            &directory,
            r#"{"servers": [{"id": "a", "connect_timeout_ms": 0, "transport": {"type": "stdio", "program": "/bin/echo"}}]}"#,
        );
        assert!(matches!(
            load(&directory),
            Err(McpConfigError::InvalidServer(0))
        ));
        write(&directory, r#"{"servers": [{"id": "a"}]}"#);
        assert!(matches!(
            load(&directory),
            Err(McpConfigError::InvalidFormat)
        ));
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn appends_only_the_minimal_mcp_policy_rules() {
        let directory = temporary_directory();
        write(
            &directory,
            r#"{
              "servers": [
                {"id": "local", "transport": {"type": "stdio", "program": "/bin/echo"}},
                {"id": "remote", "transport": {"type": "http", "endpoint": "https://mcp.example/rpc"}}
              ]
            }"#,
        );
        let servers = load(&directory).unwrap();
        let base = r#"{"schema_version":1,"revision":2,"rules":[{"action_id":"memory.read","max_data_scope":"agent_private"}]}"#.to_owned();
        let policy = policy_with_mcp_rules(Some(base), &servers)
            .unwrap()
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&policy).unwrap();
        let rules = value["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 5);
        assert_eq!(rules[1]["action_id"], "mcp.invoke");
        assert_eq!(rules[1]["resource"], "mcp/local");
        assert!(rules[1].get("destination").is_none());
        assert_eq!(rules[2]["action_id"], "mcp.read");
        assert_eq!(rules[2]["resource"], "mcp/local");
        assert!(rules[2].get("destination").is_none());
        assert_eq!(rules[3]["action_id"], "mcp.invoke");
        assert_eq!(rules[3]["resource"], "mcp/remote");
        assert_eq!(rules[3]["destination"], "https://mcp.example/rpc");
        assert_eq!(rules[4]["action_id"], "mcp.read");
        assert_eq!(rules[4]["resource"], "mcp/remote");
        assert_eq!(rules[4]["destination"], "https://mcp.example/rpc");
        assert_eq!(rules[1]["max_data_scope"], "agent_private");
        assert_eq!(rules[2]["max_data_scope"], "agent_private");
        let _ = std::fs::remove_dir_all(directory);
    }
}
