use agent_app::mcp::{AgentMcpContext, McpServerStatus};
use agent_app::mcp::{McpPromptRef, McpRemoteSkillRef, McpResourceRef};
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

#[test]
fn resources_prompts_and_remote_skills_are_separate_sourced_interfaces() {
    let capability = |kind, name: &str| McpCapability {
        server_id: server_id("alpha"),
        kind,
        name: name.to_owned(),
        description: "desc".to_owned(),
        input_schema: None,
    };
    let context = AgentMcpContext::new(
        did(),
        vec![McpServerStatus {
            server_id: server_id("alpha"),
            state: McpConnectionState::Ready,
            catalog: Some(McpServerCatalog {
                server_id: server_id("alpha"),
                server_name: "alpha-server".to_owned(),
                server_version: "2.3".to_owned(),
                transport: "stdio",
                capabilities: vec![
                    capability(McpCapabilityKind::Tool, "echo"),
                    capability(McpCapabilityKind::Resource, "doc://guide"),
                    capability(McpCapabilityKind::Prompt, "summarize"),
                    capability(McpCapabilityKind::Skill, "notes"),
                ],
            }),
        }],
    );
    let resources = context.resources().collect::<Vec<_>>();
    assert_eq!(
        resources,
        vec![McpResourceRef {
            server_id: server_id("alpha"),
            server_name: "alpha-server".to_owned(),
            server_version: "2.3".to_owned(),
            uri: "doc://guide".to_owned(),
            description: "desc".to_owned(),
        }]
    );
    let prompts = context.prompts().collect::<Vec<_>>();
    assert_eq!(
        prompts,
        vec![McpPromptRef {
            server_id: server_id("alpha"),
            server_name: "alpha-server".to_owned(),
            server_version: "2.3".to_owned(),
            name: "summarize".to_owned(),
            description: "desc".to_owned(),
        }]
    );
    let skills = context.remote_skills().collect::<Vec<_>>();
    assert_eq!(
        skills,
        vec![McpRemoteSkillRef {
            server_id: server_id("alpha"),
            server_name: "alpha-server".to_owned(),
            server_version: "2.3".to_owned(),
            name: "notes".to_owned(),
            description: "desc".to_owned(),
        }]
    );
    assert_eq!(context.ready_capabilities().count(), 4);
}
