use agent_app::security::prepare_action;
use agent_core::identity::AgentDid;
use agent_core::security::{
    ActionContext, ActionDestination, ActionFacts, ActionId, ActionPreparationError,
    ActionProposal, ActionResource, ActionTarget, DataScope,
};
use serde_json::{json, Value};
use uuid::Uuid;

fn trusted_facts() -> ActionFacts {
    let agent_did = AgentDid::try_from("did:web:agent.example".to_owned()).unwrap();
    ActionFacts {
        action_id: ActionId::try_from("memory.read".to_owned()).unwrap(),
        context: ActionContext {
            owner: Uuid::from_u128(1).into(),
            agent_did: agent_did.clone(),
            device: Uuid::from_u128(2).into(),
            task: Uuid::from_u128(3).into(),
            request_id: Uuid::from_u128(4),
            attempt_id: Uuid::from_u128(5),
        },
        target: ActionTarget {
            resource: ActionResource::new(agent_did, "memory/one".to_owned()).unwrap(),
            data_scope: DataScope::AgentPrivate,
            destination: ActionDestination::Local,
            plugin: None,
        },
        policy_revision: 1.try_into().unwrap(),
    }
}

#[test]
fn proposals_cannot_supply_host_or_presentation_facts() {
    for field in [
        "owner",
        "agent_did",
        "device",
        "task",
        "request_id",
        "attempt_id",
        "context",
        "target",
        "resource",
        "data_scope",
        "destination",
        "plugin",
        "risk",
        "policy_revision",
        "locale",
        "label",
    ] {
        let mut proposal = json!({"action_id": "memory.read"});
        proposal[field] = Value::Null;
        assert!(
            serde_json::from_value::<ActionProposal>(proposal).is_err(),
            "{field}"
        );
    }
    assert!(serde_json::from_str::<ActionProposal>(
        r#"{"action_id":"memory.read","action_id":"memory.write"}"#
    )
    .is_err());
}

#[test]
fn preparation_requires_the_trusted_route_and_keeps_the_execution_parameters() {
    let mismatch = serde_json::from_value(json!({"action_id": "memory.write"})).unwrap();
    assert_eq!(
        prepare_action(mismatch, trusted_facts(), json!({})).unwrap_err(),
        ActionPreparationError::RouteMismatch
    );

    let proposal = serde_json::from_value(json!({"action_id": "memory.read"})).unwrap();
    let parameters = json!({"limit": 1, "query": "sample"});
    let action = prepare_action(proposal, trusted_facts(), parameters.clone()).unwrap();
    assert_eq!(action.facts().action_id.as_str(), "memory.read");
    assert_eq!(action.facts().target.resource.reference(), "memory/one");
    assert_eq!(action.parameters(), &parameters);
}

#[test]
fn presentation_locale_and_label_leave_the_binding_unchanged() {
    let present = |locale: &str, label: &str| {
        let proposal = serde_json::from_value(json!({"action_id": "memory.read"})).unwrap();
        let action = prepare_action(proposal, trusted_facts(), json!({"limit": 1})).unwrap();
        json!({
            "locale": locale,
            "label": label,
            "binding": action.binding(),
            "resource": action.facts().target.resource.reference(),
        })
    };
    let english = present("en", "Read memory");
    let french = present("fr", "Lire la memoire");
    assert_ne!(english["label"], french["label"]);
    assert_eq!(english["resource"], french["resource"]);
    assert_eq!(english["binding"], french["binding"]);
}
