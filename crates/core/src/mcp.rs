//! MCP domain models shared by the host, application and infrastructure: server identity,
//! connection state, discovered capabilities and catalog events.
//!
//! Transport configuration, protocol adapters and connection management stay in `agent-infra`.

use std::fmt;
use std::str::FromStr;

use serde_json::Value;
use thiserror::Error;

/// Stable MCP server identity. Used as the catalog namespace and never derived from a tool name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct McpServerId(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("mcp server id is invalid")]
pub struct McpServerIdError;

impl McpServerId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for McpServerId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl FromStr for McpServerId {
    type Err = McpServerIdError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let valid = !value.is_empty()
            && value.len() <= 48
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
            && value != "."
            && value != "..";
        if valid {
            Ok(Self(value.to_owned()))
        } else {
            Err(McpServerIdError)
        }
    }
}

// 保留 TryFrom 以兼容现有调用方。
impl TryFrom<&str> for McpServerId {
    type Error = McpServerIdError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl TryFrom<String> for McpServerId {
    type Error = McpServerIdError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpConnectionState {
    Configured,
    Connecting,
    Ready,
    NeedsAuth,
    Failed,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum McpCapabilityKind {
    Tool,
    Resource,
    Prompt,
    Skill,
}

impl McpCapabilityKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Tool => "tool",
            Self::Resource => "resource",
            Self::Prompt => "prompt",
            Self::Skill => "skill",
        }
    }
}

/// One discovered capability, attributed to its server. Resources use their URI as name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpCapability {
    pub server_id: McpServerId,
    pub kind: McpCapabilityKind,
    pub name: String,
    pub description: String,
    pub input_schema: Option<Value>,
}

/// The current catalog of one ready server, including origin and protocol version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerCatalog {
    pub server_id: McpServerId,
    pub server_name: String,
    pub server_version: String,
    pub transport: &'static str,
    pub capabilities: Vec<McpCapability>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpCatalogEvent {
    StateChanged {
        server_id: McpServerId,
        state: McpConnectionState,
    },
    CatalogUpdated(McpServerCatalog),
    CatalogCleared {
        server_id: McpServerId,
    },
    ServerRemoved {
        server_id: McpServerId,
    },
}
