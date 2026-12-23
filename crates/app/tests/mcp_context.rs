use agent_app::mcp::{AgentMcpContext, McpServerStatus};
use agent_core::identity::AgentDid;
use agent_core::mcp::{
    McpCapability, McpCapabilityKind, McpConnectionState, McpServerCatalog, McpServerId,
};
use serde_json::json;

fn did() -> AgentDid {
    AgentDid::try_from("did:web:agent.example".to_owned()).unwrap()
}

fn server_id(value: &str) -> McpServerId {
    McpServerId::try_from(value).unwrap()
}

fn catalog(id: &str, tool: &str) -> McpServerCatalog {
    McpServerCatalog {
        server_id: server_id(id),
        server_name: "fake".to_owned(),
        server_version: "1.0".to_owned(),
        transport: "stdio",
        capabilities: vec![McpCapability {
            server_id: server_id(id),
            kind: McpCapabilityKind::Tool,
            name: tool.to_owned(),
            description: "A tool".to_owned(),
            input_schema: Some(json!({"type": "object"})),
        }],
    }
}

#[test]
fn ready_servers_contribute_capabilities_and_stale_catalogs_are_ignored() {
    let context = AgentMcpContext::new(
        did(),
        vec![
            McpServerStatus {
                server_id: server_id("alpha"),
                state: McpConnectionState::Ready,
                catalog: Some(catalog("alpha", "echo")),
            },
            McpServerStatus {
                server_id: server_id("beta"),
                state: McpConnectionState::Failed,
                // A failed server keeps a stale snapshot in the view but contributes nothing.
                catalog: Some(catalog("beta", "stale")),
            },
            McpServerStatus {
                server_id: server_id("gamma"),
                state: McpConnectionState::Configured,
                catalog: None,
            },
        ],
    );
    assert_eq!(context.agent_did, did());
    assert_eq!(
        context
            .ready_servers()
            .map(|server| server.server_id.as_str())
            .collect::<Vec<_>>(),
        vec!["alpha"]
    );
    assert_eq!(
        context
            .ready_capabilities()
            .map(|capability| capability.name.as_str())
            .collect::<Vec<_>>(),
        vec!["echo"]
    );
}

#[test]
fn empty_context_has_no_ready_servers() {
    let context = AgentMcpContext::new(did(), Vec::new());
    assert_eq!(context.ready_servers().count(), 0);
    assert_eq!(context.ready_capabilities().count(), 0);
}
