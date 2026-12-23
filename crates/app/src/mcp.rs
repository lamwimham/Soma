//! MCP server status and capability catalog bound to the current Agent.
//!
//! The application only reads domain models from `agent-core`; protocol adapters and connection
//! management stay in `agent-infra` and are surfaced by the host.

use agent_core::identity::AgentDid;
use agent_core::mcp::{McpCapability, McpConnectionState, McpServerCatalog, McpServerId};

/// One configured server as seen from the current Agent context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerStatus {
    pub server_id: McpServerId,
    pub state: McpConnectionState,
    pub catalog: Option<McpServerCatalog>,
}

/// MCP status bound to one Agent. Only ready servers contribute capabilities; stale catalogs on
/// failed or disconnected servers are ignored even if a snapshot still carries them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentMcpContext {
    pub agent_did: AgentDid,
    pub servers: Vec<McpServerStatus>,
}

impl AgentMcpContext {
    pub fn new(agent_did: AgentDid, servers: Vec<McpServerStatus>) -> Self {
        Self { agent_did, servers }
    }

    pub fn ready_servers(&self) -> impl Iterator<Item = &McpServerStatus> {
        self.servers
            .iter()
            .filter(|server| server.state == McpConnectionState::Ready)
    }

    pub fn ready_capabilities(&self) -> impl Iterator<Item = &McpCapability> {
        self.ready_servers()
            .filter_map(|server| server.catalog.as_ref())
            .flat_map(|catalog| catalog.capabilities.iter())
    }
}
