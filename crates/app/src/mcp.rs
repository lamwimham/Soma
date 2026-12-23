//! MCP server status and capability catalog bound to the current Agent.
//!
//! The application only reads domain models from `agent-core`; protocol adapters and connection
//! management stay in `agent-infra` and are surfaced by the host.

use agent_core::identity::AgentDid;
use agent_core::mcp::{
    McpCapability, McpCapabilityKind, McpConnectionState, McpServerCatalog, McpServerId,
};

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

use agent_core::model::ModelToolDefinition;

/// MCP 工具在模型工具目录与策略动作中的命名空间前缀。
pub const MCP_TOOL_NAMESPACE: &str = "mcp";
const MAX_TOOL_NAME_BYTES: usize = 64;

/// 服务器范围内的 MCP 工具路由：对外工具名、原始 server/tool 与策略资源。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpToolRoute {
    pub name: String,
    pub server_id: String,
    pub tool: String,
    pub resource: String,
}

impl McpToolRoute {
    /// 规范化 MCP 工具名：`mcp/<server>/<tool>`，仅保留小写字母、数字、`_`、`-`。
    /// 若服务器或工具名发生改写/截断，追加由原始 server/tool 计算的稳定哈希，避免不同原始名归一后碰撞。
    pub fn new(server_id: &str, tool: &str) -> Self {
        let (server_part, server_changed) = sanitize_segment(server_id, "server");
        let (tool_part, tool_changed) = sanitize_segment(tool, "tool");
        let changed = server_changed || tool_changed;
        let hash = stable_hash(server_id, tool);
        let suffix = if changed {
            format!("_{hash}")
        } else {
            String::new()
        };
        let prefix = format!("{MCP_TOOL_NAMESPACE}/{server_part}/");
        let available = MAX_TOOL_NAME_BYTES.saturating_sub(prefix.len() + suffix.len());
        let mut tool_part = tool_part;
        if tool_part.len() > available {
            // sanitize 只产生 ASCII，按字节截断安全。
            tool_part.truncate(available);
        }
        if tool_part.is_empty() {
            tool_part.push_str("tool");
        }
        let name = format!("{prefix}{tool_part}{suffix}");
        Self {
            name,
            server_id: server_id.to_owned(),
            tool: tool.to_owned(),
            resource: format!("{MCP_TOOL_NAMESPACE}/{server_id}"),
        }
    }

    /// MCP 目录中的工具描述在模型可见定义中带上服务器来源。
    pub fn definition(
        &self,
        description: &str,
        input_schema: serde_json::Value,
    ) -> ModelToolDefinition {
        let description = if description.trim().is_empty() {
            format!("MCP tool from server '{}'.", self.server_id)
        } else {
            format!("MCP tool from server '{}': {description}", self.server_id)
        };
        ModelToolDefinition {
            name: self.name.clone(),
            description,
            input_schema,
        }
    }
}

fn sanitize_segment(value: &str, fallback: &str) -> (String, bool) {
    let mut out = String::new();
    for ch in value.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() || lower == '_' || lower == '-' {
            out.push(lower);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        out.push_str(fallback);
        return (out, true);
    }
    let changed = out != value;
    (out, changed)
}

fn stable_hash(server_id: &str, tool: &str) -> String {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in server_id
        .bytes()
        .chain(std::iter::once(0))
        .chain(tool.bytes())
    {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{hash:08x}")
}

/// 只读资源引用：与可执行工具、prompt、远端 Skill 保持独立类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpResourceRef {
    pub server_id: McpServerId,
    pub server_name: String,
    pub server_version: String,
    pub uri: String,
    pub description: String,
}

/// 可取得的 prompt 引用，同样记录服务器来源与版本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpPromptRef {
    pub server_id: McpServerId,
    pub server_name: String,
    pub server_version: String,
    pub name: String,
    pub description: String,
}

/// 远端 Skill 引用；内容按需加载，当前只暴露目录中实际广告的条目及来源版本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpRemoteSkillRef {
    pub server_id: McpServerId,
    pub server_name: String,
    pub server_version: String,
    pub name: String,
    pub description: String,
}

impl AgentMcpContext {
    fn capability_refs(
        &self,
        kind: McpCapabilityKind,
    ) -> impl Iterator<Item = (&McpServerCatalog, &McpCapability)> {
        self.ready_servers()
            .filter_map(|server| server.catalog.as_ref())
            .flat_map(move |catalog| {
                catalog
                    .capabilities
                    .iter()
                    .filter(move |capability| capability.kind == kind)
                    .map(move |capability| (catalog, capability))
            })
    }

    pub fn resources(&self) -> impl Iterator<Item = McpResourceRef> + '_ {
        self.capability_refs(McpCapabilityKind::Resource)
            .map(|(catalog, capability)| McpResourceRef {
                server_id: catalog.server_id.clone(),
                server_name: catalog.server_name.clone(),
                server_version: catalog.server_version.clone(),
                uri: capability.name.clone(),
                description: capability.description.clone(),
            })
    }

    pub fn prompts(&self) -> impl Iterator<Item = McpPromptRef> + '_ {
        self.capability_refs(McpCapabilityKind::Prompt)
            .map(|(catalog, capability)| McpPromptRef {
                server_id: catalog.server_id.clone(),
                server_name: catalog.server_name.clone(),
                server_version: catalog.server_version.clone(),
                name: capability.name.clone(),
                description: capability.description.clone(),
            })
    }

    pub fn remote_skills(&self) -> impl Iterator<Item = McpRemoteSkillRef> + '_ {
        self.capability_refs(McpCapabilityKind::Skill)
            .map(|(catalog, capability)| McpRemoteSkillRef {
                server_id: catalog.server_id.clone(),
                server_name: catalog.server_name.clone(),
                server_version: catalog.server_version.clone(),
                name: capability.name.clone(),
                description: capability.description.clone(),
            })
    }
}
