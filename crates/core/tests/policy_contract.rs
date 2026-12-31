use agent_core::identity::AgentDid;
use agent_core::security::policy::{LocalPolicy, RiskLevel, SubjectTrust, VerifiedPlugin};
use agent_core::security::{
    ActionContext, ActionDestination, ActionFacts, ActionId, ActionPlugin, ActionResource,
    DataScope, HttpsEndpoint, PolicyDecision, PolicyReason, PreparedAction,
};
use agent_plugin_sdk::manifest::{PluginCapability, PluginManifest, PluginRuntime};
use serde_json::{json, Value};
use uuid::Uuid;

const POLICY_JSON: &str = include_str!("fixtures/policy-contract-v1.json");
const VERIFIED: SubjectTrust = SubjectTrust::Verified;

fn facts(id: &str) -> ActionFacts {
    let did = AgentDid::try_from("did:web:agent.example".to_owned()).unwrap();
    ActionFacts {
        action_id: ActionId::try_from(id.to_owned()).unwrap(),
        context: ActionContext {
            owner: Uuid::from_u128(1).into(),
            agent_did: did.clone(),
            device: Uuid::from_u128(2).into(),
            task: Uuid::from_u128(3).into(),
            request_id: Uuid::from_u128(4),
            attempt_id: Uuid::from_u128(5),
        },
        target: agent_core::security::ActionTarget {
            resource: ActionResource::new(did, "memory/one".to_owned()).unwrap(),
            data_scope: DataScope::Public,
            destination: ActionDestination::Local,
            plugin: None,
        },
        policy_revision: 11.try_into().unwrap(),
    }
}

fn resource(facts: &mut ActionFacts, name: &str) {
    facts.target.resource =
        ActionResource::new(facts.context.agent_did.clone(), name.to_owned()).unwrap();
}

fn endpoint(path: &str) -> ActionDestination {
    let endpoint = format!("https://api.example.test/{path}");
    ActionDestination::Https(HttpsEndpoint::try_from(endpoint.as_str()).unwrap())
}

fn prepare(facts: ActionFacts) -> PreparedAction {
    PreparedAction::new(facts, json!({})).unwrap()
}

#[test]
fn desktop_catalog_makes_scoped_local_and_outbound_decisions() {
    use PolicyDecision::*;
    use PolicyReason::*;
    use RiskLevel::*;

    let policy = LocalPolicy::load(Some(POLICY_JSON));
    for (id, destination, decision, reason, risk) in [
        (
            "conversation.open",
            ActionDestination::Local,
            Allow,
            AllowedByPolicy,
            Some(L1),
        ),
        (
            "conversation.list",
            ActionDestination::Local,
            Allow,
            AllowedByPolicy,
            Some(L1),
        ),
        (
            "conversation.save",
            ActionDestination::Local,
            Deny,
            ExplicitDeny,
            Some(L1),
        ),
        (
            "memory.read",
            ActionDestination::Local,
            Allow,
            AllowedByPolicy,
            Some(L1),
        ),
        (
            "memory.write",
            ActionDestination::Local,
            Allow,
            AllowedByPolicy,
            Some(L1),
        ),
        (
            "workspace.write",
            ActionDestination::Local,
            Allow,
            AllowedByPolicy,
            Some(L1),
        ),
        (
            "workspace.list",
            ActionDestination::Local,
            Allow,
            AllowedByPolicy,
            Some(L1),
        ),
        (
            "workspace.read",
            ActionDestination::Local,
            Allow,
            AllowedByPolicy,
            Some(L1),
        ),
        (
            "workspace.glob",
            ActionDestination::Local,
            Allow,
            AllowedByPolicy,
            Some(L1),
        ),
        (
            "workspace.grep",
            ActionDestination::Local,
            Allow,
            AllowedByPolicy,
            Some(L1),
        ),
        (
            "workspace.list_scripts",
            ActionDestination::Local,
            Allow,
            AllowedByPolicy,
            Some(L1),
        ),
        (
            "workspace.script",
            ActionDestination::Local,
            RequireApproval,
            ApprovalRequiredByPolicy,
            Some(L2),
        ),
        (
            "terminal.open",
            ActionDestination::Local,
            RequireApproval,
            ApprovalRequiredByPolicy,
            Some(L2),
        ),
        (
            "terminal.input",
            ActionDestination::Local,
            RequireApproval,
            ApprovalRequiredByPolicy,
            Some(L2),
        ),
        (
            "terminal.close",
            ActionDestination::Local,
            RequireApproval,
            ApprovalRequiredByPolicy,
            Some(L2),
        ),
        (
            "hook.run",
            ActionDestination::Local,
            RequireApproval,
            ApprovalRequiredByPolicy,
            Some(L2),
        ),
        (
            "model.invoke",
            endpoint("chat"),
            RequireApproval,
            ApprovalRequiredByPolicy,
            Some(L2),
        ),
        (
            "model.invoke",
            endpoint("other"),
            Deny,
            DestinationNotAllowed,
            Some(L2),
        ),
        (
            "model.invoke",
            ActionDestination::Local,
            Deny,
            DestinationNotAllowed,
            Some(L2),
        ),
        (
            "credential.add",
            ActionDestination::Local,
            Deny,
            UserOperationRequired,
            Some(L3),
        ),
        (
            "credential.replace",
            ActionDestination::Local,
            Deny,
            UserOperationRequired,
            Some(L3),
        ),
        (
            "payment.transfer",
            endpoint("other"),
            Deny,
            UserOperationRequired,
            Some(L3),
        ),
        (
            "process.spawn",
            ActionDestination::Local,
            Deny,
            UserOperationRequired,
            Some(L3),
        ),
        (
            "unknown.action",
            ActionDestination::Local,
            Deny,
            UnknownAction,
            None,
        ),
    ] {
        let mut facts = facts(id);
        facts.target.destination = destination;
        let action = prepare(facts);
        let result = policy.evaluate(&action, VERIFIED, None);
        assert_eq!(result.decision(), decision, "{id}");
        assert_eq!(result.reason(), reason, "{id}");
        assert_eq!(result.risk(), risk, "{id}");
        assert_eq!(result.policy_revision().unwrap().get(), 11);
        assert_eq!(result.binding(), action.binding());
        assert_eq!(result.constraints().is_none(), decision == Deny);
        assert_eq!(result, policy.evaluate(&action, VERIFIED, None));
    }
}

#[test]
fn scope_trust_and_revision_fail_closed() {
    use PolicyReason::*;

    let policy = LocalPolicy::load(Some(POLICY_JSON));
    let mut cross_agent = facts("memory.read");
    cross_agent.target.resource.agent_did =
        AgentDid::try_from("did:web:other.example".to_owned()).unwrap();
    let mut sensitive = facts("memory.read");
    sensitive.target.data_scope = DataScope::Sensitive;
    let mut stale = facts("memory.read");
    stale.policy_revision = 7.try_into().unwrap();

    for (facts, trust, reason) in [
        (cross_agent, VERIFIED, CrossAgentResource),
        (sensitive, VERIFIED, DataScopeNotAllowed),
        (stale, VERIFIED, PolicyRevisionMismatch),
        (
            facts("memory.read"),
            SubjectTrust::Unverified,
            UntrustedSubject,
        ),
    ] {
        let result = policy.evaluate(&prepare(facts), trust, None);
        assert_eq!(result.decision(), PolicyDecision::Deny);
        assert_eq!(result.reason(), reason);
        assert!(result.constraints().is_none());
    }
}

#[test]
fn invalid_and_missing_policy_deny_without_a_revision() {
    let action = prepare(facts("memory.read"));
    let missing = LocalPolicy::load(None).evaluate(&action, VERIFIED, None);
    assert_eq!(missing.decision(), PolicyDecision::Deny);
    assert_eq!(missing.reason(), PolicyReason::PolicyUnavailable);
    assert_eq!(missing.policy_revision(), None);

    for invalid in [
        "{",
        r#"{"schema_version":2,"revision":7,"rules":[]}"#,
        r#"{"schema_version":1,"revision":0,"rules":[]}"#,
        r#"{"schema_version":1,"revision":7,"revision":8,"rules":[]}"#,
        r#"{"schema_version":1,"revision":7,"rules":[{"action_id":"model.invoke","max_data_scope":"public","destination":"http://example.test"}]}"#,
        r#"{"schema_version":1,"revision":7,"rules":[{"action_id":"memory.read","max_data_scope":"public","unexpected":true}]}"#,
        r#"{"schema_version":1,"revision":7,"rules":[{"action_id":"mcp.invoke","destination":"https://example.test","max_data_scope":"public"}]}"#,
        r#"{"schema_version":1,"revision":7,"rules":[{"action_id":"unknown.action","max_data_scope":"public"}]}"#,
    ] {
        let result = LocalPolicy::load(Some(invalid)).evaluate(&action, VERIFIED, None);
        assert_eq!(result.decision(), PolicyDecision::Deny, "{invalid}");
        assert_eq!(result.reason(), PolicyReason::InvalidPolicy, "{invalid}");
        assert_eq!(result.policy_revision(), None);
    }
    let empty = LocalPolicy::load(Some(r#"{"schema_version":1,"revision":11,"rules":[]}"#));
    assert_eq!(
        empty.evaluate(&action, VERIFIED, None).reason(),
        PolicyReason::ActionNotAllowed
    );
}

#[test]
fn overlapping_rules_raise_risk_and_explicit_denial_takes_precedence() {
    let mut read = facts("memory.read");
    resource(&mut read, "memory/shared");
    let action = prepare(read);
    let policy = LocalPolicy::load(Some(POLICY_JSON));
    let result = policy.evaluate(&action, VERIFIED, None);
    assert_eq!(result.decision(), PolicyDecision::RequireApproval);
    assert_eq!(result.risk(), Some(RiskLevel::L2));
    assert_eq!(
        result.constraints().unwrap().max_data_scope,
        DataScope::Public
    );
    assert_eq!(
        serde_json::to_value(&result).unwrap(),
        json!({
            "binding": action.binding(),
            "decision": "require_approval",
            "reason": "approval_required_by_policy",
            "risk": "l2",
            "policy_revision": 11,
            "constraints": {"max_data_scope": "public", "plugin_capability": null},
        })
    );

    let mut document: Value = serde_json::from_str(POLICY_JSON).unwrap();
    document["rules"].as_array_mut().unwrap().reverse();
    let reversed = LocalPolicy::load(Some(&document.to_string()));
    assert_eq!(reversed.evaluate(&action, VERIFIED, None), result);

    let mut private = facts("memory.read");
    resource(&mut private, "memory/shared");
    private.target.data_scope = DataScope::AgentPrivate;
    let private = prepare(private);
    for candidate in [&policy, &reversed] {
        let result = candidate.evaluate(&private, VERIFIED, None);
        assert_eq!(result.decision(), PolicyDecision::Deny);
        assert_eq!(result.reason(), PolicyReason::DataScopeNotAllowed);
    }

    document["deny_actions"] = json!(["memory.read"]);
    let deny = LocalPolicy::load(Some(&document.to_string()));
    assert_eq!(
        deny.evaluate(&action, VERIFIED, None).reason(),
        PolicyReason::ExplicitDeny
    );

    let mut manual = facts("memory.read");
    resource(&mut manual, "memory/manual");
    // 执行参数中自报的审批不影响策略，重叠规则提升至 L3 后仍拒绝。
    let manual = PreparedAction::new(manual, json!({"approved": true})).unwrap();
    let result = policy.evaluate(&manual, VERIFIED, None);
    assert_eq!(result.decision(), PolicyDecision::Deny);
    assert_eq!(result.reason(), PolicyReason::UserOperationRequired);
    assert_eq!(result.risk(), Some(RiskLevel::L3));
    assert!(result.constraints().is_none());
}

#[test]
fn wasm_needs_matching_artifact_policy_and_manifest_capability() {
    let policy = LocalPolicy::load(Some(POLICY_JSON));
    let artifact = ActionPlugin::new("example/reader".to_owned(), &"a".repeat(64)).unwrap();
    let changed = ActionPlugin::new("example/reader".to_owned(), &"b".repeat(64)).unwrap();
    let mut manifest: PluginManifest = serde_json::from_value(json!({
        "id": "example/reader", "version": "1.0.0", "name": "Example Reader",
        "runtime": {"type": "wasm", "module_path": "reader.wasm"},
        "capabilities": ["memory_read"],
    }))
    .unwrap();

    let evaluate_read =
        |expected: &ActionPlugin, verified: &ActionPlugin, manifest: &PluginManifest| {
            let mut facts = facts("wasm.memory_read");
            facts.target.plugin = Some(expected.clone());
            policy.evaluate(
                &prepare(facts),
                VERIFIED,
                Some(VerifiedPlugin {
                    artifact: verified,
                    manifest,
                }),
            )
        };
    let result = evaluate_read(&artifact, &artifact, &manifest);
    assert_eq!(result.decision(), PolicyDecision::Allow);
    assert_eq!(
        result.constraints().unwrap().plugin_capability,
        Some(PluginCapability::MemoryRead)
    );
    assert_eq!(
        evaluate_read(&artifact, &changed, &manifest).reason(),
        PolicyReason::PluginNotAllowed
    );
    assert_eq!(
        evaluate_read(&changed, &changed, &manifest).reason(),
        PolicyReason::PluginNotAllowed
    );

    let mut outbound = facts("wasm.network_outbound");
    outbound.target.destination = endpoint("tasks");
    outbound.target.plugin = Some(artifact.clone());
    let outbound = prepare(outbound);
    let evaluate_outbound = |manifest: &PluginManifest| {
        policy.evaluate(
            &outbound,
            VERIFIED,
            Some(VerifiedPlugin {
                artifact: &artifact,
                manifest,
            }),
        )
    };
    assert_eq!(
        evaluate_outbound(&manifest).reason(),
        PolicyReason::PluginNotAllowed
    );
    manifest
        .capabilities
        .push(PluginCapability::NetworkOutbound);
    assert_eq!(
        evaluate_outbound(&manifest).decision(),
        PolicyDecision::RequireApproval
    );
    manifest.id = "example/other".to_owned();
    assert_eq!(
        evaluate_outbound(&manifest).reason(),
        PolicyReason::PluginNotAllowed
    );
    manifest.id = "example/reader".to_owned();
    manifest.runtime = PluginRuntime::Native {
        abi_version: 1,
        entry_path: "example".to_owned(),
    };
    assert_eq!(
        evaluate_outbound(&manifest).reason(),
        PolicyReason::PluginNotAllowed
    );
}

#[test]
fn mcp_approval_is_scoped_to_the_configured_endpoint_and_tool() {
    let policy = LocalPolicy::load(Some(POLICY_JSON));
    let mut action = facts("mcp.invoke");
    resource(&mut action, "servers/test/tools/status");
    action.target.destination = endpoint("mcp");
    let result = policy.evaluate(&prepare(action), VERIFIED, None);
    assert_eq!(result.decision(), PolicyDecision::RequireApproval);

    let mut wrong_tool = facts("mcp.invoke");
    wrong_tool.target.destination = endpoint("mcp");
    resource(&mut wrong_tool, "servers/test/tools/other");
    let result = policy.evaluate(&prepare(wrong_tool), VERIFIED, None);
    assert_eq!(result.decision(), PolicyDecision::Deny);
    assert_eq!(result.reason(), PolicyReason::ActionNotAllowed);
}

fn network_policy() -> LocalPolicy {
    let document = json!({
        "schema_version": 1,
        "revision": 11,
        "rules": [{
            "action_id": "wasm.network_outbound",
            "destination": "https://api.example.test/net",
            "resource": "plugin/net",
            "max_data_scope": "agent_private",
            "plugin": {
                "identity": "test/net",
                "artifact_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            }
        }]
    });
    LocalPolicy::load(Some(&document.to_string()))
}

fn network_manifest(capabilities: Vec<PluginCapability>) -> PluginManifest {
    PluginManifest {
        schema_version: Default::default(),
        id: "test/net".to_owned(),
        version: "1.0.0".to_owned(),
        name: "Net".to_owned(),
        description: None,
        runtime: PluginRuntime::Wasm {
            module_path: "net.wasm".to_owned(),
            entry_func: "run".to_owned(),
        },
        capabilities,
        dependencies: Default::default(),
        hooks: None,
    }
}

#[test]
fn wasm_network_outbound_requires_capability_and_destination_binding() {
    use PolicyDecision::*;
    use PolicyReason::*;
    use RiskLevel::*;

    let policy = network_policy();
    let artifact = ActionPlugin::new(
        "test/net".to_owned(),
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    )
    .unwrap();
    let manifest = network_manifest(vec![PluginCapability::NetworkOutbound]);
    let target = |destination: ActionDestination| agent_core::security::ActionTarget {
        resource: ActionResource::new(
            AgentDid::try_from("did:web:agent.example".to_owned()).unwrap(),
            "plugin/net".to_owned(),
        )
        .unwrap(),
        data_scope: DataScope::AgentPrivate,
        destination,
        plugin: Some(artifact.clone()),
    };

    let mut approved = facts("wasm.network_outbound");
    approved.target = target(endpoint("net"));
    let approved = prepare(approved);
    let evaluation = policy.evaluate(
        &approved,
        VERIFIED,
        Some(VerifiedPlugin {
            artifact: &artifact,
            manifest: &manifest,
        }),
    );
    assert_eq!(evaluation.decision(), RequireApproval);
    assert_eq!(evaluation.reason(), ApprovalRequiredByPolicy);
    assert_eq!(evaluation.risk(), Some(L2));

    let mut changed = facts("wasm.network_outbound");
    changed.target = target(endpoint("other"));
    let changed = prepare(changed);
    let evaluation = policy.evaluate(
        &changed,
        VERIFIED,
        Some(VerifiedPlugin {
            artifact: &artifact,
            manifest: &manifest,
        }),
    );
    assert_eq!(evaluation.decision(), Deny);
    assert_eq!(evaluation.reason(), DestinationNotAllowed);

    let read_only = network_manifest(vec![PluginCapability::MemoryRead]);
    assert_eq!(
        policy
            .evaluate(
                &{
                    let mut action = facts("wasm.network_outbound");
                    action.target = target(endpoint("net"));
                    prepare(action)
                },
                VERIFIED,
                Some(VerifiedPlugin {
                    artifact: &artifact,
                    manifest: &read_only,
                }),
            )
            .decision(),
        Deny
    );
}

#[test]
fn hook_run_https_destination_requires_matching_endpoint_rule() {
    use PolicyDecision::*;
    use PolicyReason::*;
    use RiskLevel::*;

    let policy = LocalPolicy::load(Some(
        r#"{
            "schema_version": 1,
            "revision": 3,
            "rules": [
                {"action_id": "hook.run", "max_data_scope": "agent_private"},
                {"action_id": "hook.run", "destination": "https://api.example.test/hooks", "max_data_scope": "agent_private"}
            ]
        }"#,
    ));
    let evaluate = |destination: ActionDestination| {
        let mut action = facts("hook.run");
        action.target.data_scope = DataScope::AgentPrivate;
        action.target.destination = destination;
        action.policy_revision = 3.try_into().unwrap();
        let action = prepare(action);
        let result = policy.evaluate(&action, VERIFIED, None);
        (result.decision(), result.reason(), result.risk())
    };
    assert_eq!(
        evaluate(ActionDestination::Local),
        (RequireApproval, ApprovalRequiredByPolicy, Some(L2))
    );
    assert_eq!(
        evaluate(endpoint("hooks")),
        (RequireApproval, ApprovalRequiredByPolicy, Some(L2))
    );
    assert_eq!(
        evaluate(endpoint("other")),
        (Deny, DestinationNotAllowed, Some(L2))
    );
}
