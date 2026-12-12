use agent_core::identity::AgentDid;
use agent_core::security::{
    ActionContext, ActionDestination, ActionFacts, ActionId, ActionPlugin, ActionPreparationError,
    ActionProposal, ActionResource, ActionTarget, DataScope, HttpsEndpoint, PolicyDecision,
    PolicyReason, PreparedAction,
};
use serde_json::{json, Value};
use uuid::Uuid;

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/security-contract-v1.json")).unwrap()
}

fn facts() -> ActionFacts {
    let subject = fixture()["facts"]["context"].clone();
    let agent_did: AgentDid = serde_json::from_value(subject["agent_did"].clone()).unwrap();
    ActionFacts {
        action_id: ActionId::try_from("model.invoke".to_owned()).unwrap(),
        context: ActionContext {
            owner: serde_json::from_value(subject["owner"].clone()).unwrap(),
            agent_did: agent_did.clone(),
            device: serde_json::from_value(subject["device"].clone()).unwrap(),
            task: serde_json::from_value(subject["task"].clone()).unwrap(),
            request_id: serde_json::from_value(subject["request_id"].clone()).unwrap(),
            attempt_id: serde_json::from_value(subject["attempt_id"].clone()).unwrap(),
        },
        target: ActionTarget {
            resource: ActionResource::new(agent_did, "conversation/one".to_owned()).unwrap(),
            data_scope: DataScope::AgentPrivate,
            destination: ActionDestination::Https(
                HttpsEndpoint::try_from("https://api.example.test/chat").unwrap(),
            ),
            plugin: Some(ActionPlugin::new("example.model".to_owned(), &"a".repeat(64)).unwrap()),
        },
        policy_revision: 7.try_into().unwrap(),
    }
}

#[test]
fn preserves_security_wire_values_and_versioned_binding() {
    use ActionPreparationError::*;
    use PolicyDecision::*;
    use PolicyReason::*;

    let fixture = fixture();
    let action = PreparedAction::new(facts(), fixture["parameters"].clone()).unwrap();
    let proposal: ActionProposal = serde_json::from_value(fixture["proposal"].clone()).unwrap();
    assert_eq!(&proposal.action_id, &action.facts().action_id);
    assert_eq!(
        serde_json::to_value(action.facts()).unwrap(),
        fixture["facts"]
    );
    assert_eq!(
        serde_json::to_value(action.binding()).unwrap(),
        fixture["binding"]
    );
    let mut local = facts().target;
    local.destination = ActionDestination::Local;
    local.plugin = None;
    local.data_scope = DataScope::Public;
    assert_eq!(
        serde_json::to_value(local).unwrap(),
        fixture["local_target"]
    );
    assert_eq!(
        serde_json::to_value(DataScope::Sensitive).unwrap(),
        "sensitive"
    );

    let decisions = [Allow, RequireApproval, Deny];
    let reasons = [
        AllowedByPolicy,
        ApprovalRequiredByPolicy,
        UnknownAction,
        PolicyUnavailable,
        InvalidPolicy,
        UntrustedSubject,
        CrossAgentResource,
        DestinationNotAllowed,
        DataScopeNotAllowed,
        PluginNotAllowed,
        ExplicitDeny,
        UserOperationRequired,
        ActionNotAllowed,
        PolicyRevisionMismatch,
    ];
    let errors = [
        InvalidActionId,
        RouteMismatch,
        InvalidResource,
        InvalidDestination,
        InvalidPlugin,
        InvalidParameters,
        EncodingFailed,
    ];
    assert_eq!(
        serde_json::to_value(decisions).unwrap(),
        fixture["decisions"]
    );
    assert_eq!(serde_json::to_value(reasons).unwrap(), fixture["reasons"]);
    assert_eq!(serde_json::to_value(errors).unwrap(), fixture["errors"]);
    assert_eq!(
        serde_json::from_value::<Vec<PolicyDecision>>(fixture["decisions"].clone()).unwrap(),
        decisions
    );
    assert_eq!(
        serde_json::from_value::<Vec<PolicyReason>>(fixture["reasons"].clone()).unwrap(),
        reasons
    );
    assert_eq!(
        serde_json::from_value::<Vec<ActionPreparationError>>(fixture["errors"].clone()).unwrap(),
        errors
    );
}

#[test]
fn every_trusted_fact_participates_in_the_binding() {
    let parameters = fixture()["parameters"].clone();
    let baseline = PreparedAction::new(facts(), parameters.clone()).unwrap();
    type FactChange = (&'static str, fn(&mut ActionFacts));
    let changes: [FactChange; 14] = [
        ("action", |facts| {
            facts.action_id = ActionId::try_from("model.status".to_owned()).unwrap()
        }),
        ("owner", |facts| {
            facts.context.owner = Uuid::from_u128(1).into()
        }),
        ("agent", |facts| {
            facts.context.agent_did =
                AgentDid::try_from("did:web:other.example".to_owned()).unwrap()
        }),
        ("device", |facts| {
            facts.context.device = Uuid::from_u128(1).into()
        }),
        ("task", |facts| {
            facts.context.task = Uuid::from_u128(1).into()
        }),
        ("request", |facts| {
            facts.context.request_id = Uuid::from_u128(1)
        }),
        ("attempt", |facts| {
            facts.context.attempt_id = Uuid::from_u128(1)
        }),
        ("resource owner", |facts| {
            facts.target.resource.agent_did =
                AgentDid::try_from("did:web:other.example".to_owned()).unwrap()
        }),
        ("resource reference", |facts| {
            facts.target.resource = ActionResource::new(
                facts.context.agent_did.clone(),
                "conversation/two".to_owned(),
            )
            .unwrap()
        }),
        ("data scope", |facts| {
            facts.target.data_scope = DataScope::Sensitive
        }),
        ("destination", |facts| {
            facts.target.destination = ActionDestination::Https(
                HttpsEndpoint::try_from("https://api.example.test/other").unwrap(),
            )
        }),
        ("plugin identity", |facts| {
            facts.target.plugin =
                Some(ActionPlugin::new("other.model".to_owned(), &"a".repeat(64)).unwrap())
        }),
        ("plugin artifact", |facts| {
            facts.target.plugin =
                Some(ActionPlugin::new("example.model".to_owned(), &"b".repeat(64)).unwrap())
        }),
        ("policy revision", |facts| {
            facts.policy_revision = 8.try_into().unwrap()
        }),
    ];
    for (name, change) in changes {
        let mut changed = facts();
        change(&mut changed);
        let changed = PreparedAction::new(changed, parameters.clone()).unwrap();
        assert_ne!(baseline.binding(), changed.binding(), "{name}");
    }
}

#[test]
fn binding_canonicalizes_fact_and_parameter_spelling() {
    let original = fixture()["parameters"].clone();
    let reordered: Value = serde_json::from_str(
        r#"{"messages":["first","second"],"context":{"stream":false,"model":"model-1"}}"#,
    )
    .unwrap();
    let mut equivalent = facts();
    equivalent.target.destination = ActionDestination::Https(
        HttpsEndpoint::try_from("HTTPS://API.EXAMPLE.TEST:443/v1/../chat").unwrap(),
    );
    equivalent.target.plugin =
        Some(ActionPlugin::new("example.model".to_owned(), &"A".repeat(64)).unwrap());
    let action = PreparedAction::new(facts(), original).unwrap();
    let equivalent = PreparedAction::new(equivalent, reordered).unwrap();
    assert_eq!(action.binding(), equivalent.binding());
    assert_eq!(action.parameters(), equivalent.parameters());

    for parameters in [
        json!({"context": {"model": "model-1", "stream": false}, "messages": ["second", "first"]}),
        json!({"context": {"model": "model-2", "stream": false}, "messages": ["first", "second"]}),
    ] {
        let changed = PreparedAction::new(facts(), parameters).unwrap();
        assert_ne!(action.binding(), changed.binding());
    }
}

#[test]
fn validates_action_fields_and_excludes_private_parameters_from_debug() {
    for id in [
        "",
        "Model.invoke",
        "model..invoke",
        "model.1",
        "model.invoke ",
        "model/invoke",
    ] {
        assert_eq!(
            ActionId::try_from(id.to_owned()),
            Err(ActionPreparationError::InvalidActionId),
            "{id}"
        );
    }
    for value in [
        "",
        "../one",
        "/one",
        "conversation//one",
        "conversation/..",
        "conversation/%2e",
        "a b",
    ] {
        assert_eq!(
            ActionResource::new(facts().context.agent_did, value.to_owned()),
            Err(ActionPreparationError::InvalidResource),
            "{value}"
        );
    }
    for destination in [
        "http://example.test/",
        "https:///example.test/",
        "https://user@example.test/",
        "https://@example.test/",
        "https://example.test/?",
        "https://example.test/#",
        "https://example.test/invalid%2",
        " https://example.test/",
        "https://example.test\\path",
    ] {
        assert_eq!(
            HttpsEndpoint::try_from(destination),
            Err(ActionPreparationError::InvalidDestination),
            "{destination}"
        );
    }
    assert_eq!(
        ActionPlugin::new("example.model".to_owned(), &"x".repeat(64)),
        Err(ActionPreparationError::InvalidPlugin)
    );
    assert_eq!(
        PreparedAction::new(facts(), json!([])).unwrap_err(),
        ActionPreparationError::InvalidParameters
    );
    let action =
        PreparedAction::new(facts(), json!({"query": "example-private-parameter"})).unwrap();
    let diagnostic = format!("{action:?}");
    assert!(diagnostic.contains(action.binding().sha256()));
    assert!(!diagnostic.contains("example-private-parameter"));
    assert!(!diagnostic.contains("conversation/one"));
}
