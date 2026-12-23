use agent_app::agent::AgentLoopConfig;
use agent_app::mcp::{McpToolRoute, MCP_TOOL_NAMESPACE};
use agent_app::{Invocation, ToolContext, ToolEffect, ToolExecutor, ToolRegistry};
use agent_core::conversation::ToolOutcome;
use agent_core::security::ActionId;
use agent_core::skill::SkillMetadata;
use async_trait::async_trait;
use serde_json::{json, Value};

struct DummyExecutor;

#[async_trait]
impl ToolExecutor for DummyExecutor {
    fn prepare(
        &self,
        arguments: &Value,
        _config: &AgentLoopConfig,
    ) -> Result<Invocation, &'static str> {
        Ok(Invocation::External {
            name: "dummy".to_owned(),
            arguments: arguments.clone(),
        })
    }

    async fn execute(
        &self,
        _context: &ToolContext<'_>,
        invocation: &Invocation,
        _skill: Option<&SkillMetadata>,
    ) -> ToolOutcome {
        match invocation {
            Invocation::External { arguments, .. } => ToolOutcome::Result {
                value: arguments.clone(),
            },
            _ => ToolOutcome::Error {
                code: agent_app::TOOL_FAILED.to_owned(),
            },
        }
    }
}

#[test]
fn plain_names_use_a_server_scoped_namespace_and_resource() {
    let route = McpToolRoute::new("alpha", "search_files");
    assert_eq!(MCP_TOOL_NAMESPACE, "mcp");
    assert_eq!(route.name, "mcp/alpha/search_files");
    assert_eq!(route.resource, "mcp/alpha");
    assert_eq!(route.server_id, "alpha");
    assert_eq!(route.tool, "search_files");
    let definition = route.definition("Search files", json!({"type": "object"}));
    assert_eq!(definition.name, "mcp/alpha/search_files");
    assert_eq!(
        definition.description,
        "MCP tool from server 'alpha': Search files"
    );
    let empty = route.definition("  ", json!({"type": "object"}));
    assert_eq!(empty.description, "MCP tool from server 'alpha'.");
}

#[test]
fn rewritten_names_are_stable_and_do_not_collide_after_normalization() {
    let upper = McpToolRoute::new("alpha", "Git/Status");
    let other = McpToolRoute::new("alpha", "git_status");
    assert_ne!(upper.name, other.name);
    assert_eq!(upper.name, McpToolRoute::new("alpha", "Git/Status").name);
    assert!(upper.name.starts_with("mcp/alpha/git_status_"));
    assert!(upper.name.len() <= 64);
    assert_eq!(other.name, "mcp/alpha/git_status");

    let server_rewrite = McpToolRoute::new("Alpha.Server", "tool");
    assert!(server_rewrite.name.starts_with("mcp/alpha_server/tool_"));
    assert_eq!(server_rewrite.resource, "mcp/Alpha.Server");

    let long = McpToolRoute::new("alpha", &"X".repeat(120));
    assert!(long.name.len() <= 64);
    assert!(long.name.starts_with("mcp/alpha/"));
}

#[test]
fn registry_accepts_and_removes_server_scoped_mcp_tools() {
    let mut registry = ToolRegistry::builtin(&AgentLoopConfig::default());
    let route = McpToolRoute::new("alpha", "search_files");
    let action = ActionId::try_from("mcp.invoke".to_owned()).unwrap();
    registry
        .register(
            route.definition(
                "Search files",
                json!({"type": "object", "properties": {"q": {"type": "string"}}}),
            ),
            action.clone(),
            route.resource.clone(),
            ToolEffect::SideEffecting,
            std::sync::Arc::new(DummyExecutor),
        )
        .unwrap();
    // The server-scoped name is now part of the catalog and can be removed again on disconnect.
    assert!(registry.remove(&route.name));
    assert!(!registry.remove(&route.name));
    assert!(registry
        .register(
            route.definition("Again", json!({"type": "object"})),
            action.clone(),
            route.resource.clone(),
            ToolEffect::SideEffecting,
            std::sync::Arc::new(DummyExecutor),
        )
        .is_ok());
    assert!(registry
        .register(
            route.definition("Duplicate", json!({"type": "object"})),
            action.clone(),
            route.resource.clone(),
            ToolEffect::SideEffecting,
            std::sync::Arc::new(DummyExecutor),
        )
        .is_err());
    assert!(registry
        .register(
            route.definition("Bad schema", json!({"type": "string"})),
            action,
            route.resource,
            ToolEffect::SideEffecting,
            std::sync::Arc::new(DummyExecutor),
        )
        .is_err());
}
