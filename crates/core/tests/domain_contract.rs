use agent_core::identity::{AgentDid, DeviceId, TaskId, UserId};
use agent_core::task::{InvalidTaskTransition, TaskStatus};
use serde_json::{json, Value};
use uuid::Uuid;

#[test]
fn preserves_erd_wire_representations() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/domain-contract.json")).unwrap();
    let did: AgentDid = serde_json::from_value(fixture["agent_did"].clone()).unwrap();
    let user: UserId = serde_json::from_value(fixture["owner_user_id"].clone()).unwrap();
    let device: DeviceId = serde_json::from_value(fixture["device_id"].clone()).unwrap();
    let task: TaskId = serde_json::from_value(fixture["task_id"].clone()).unwrap();
    let states: Vec<TaskStatus> = serde_json::from_value(fixture["task_statuses"].clone()).unwrap();

    assert_eq!(did.as_str(), fixture["agent_did"].as_str().unwrap());
    assert_eq!(serde_json::to_value(&did).unwrap(), fixture["agent_did"]);
    assert_eq!(
        serde_json::to_value(user).unwrap(),
        fixture["owner_user_id"]
    );
    assert_eq!(serde_json::to_value(device).unwrap(), fixture["device_id"]);
    assert_eq!(serde_json::to_value(task).unwrap(), fixture["task_id"]);
    assert_eq!(
        serde_json::to_value(states).unwrap(),
        fixture["task_statuses"]
    );
    assert_eq!(DeviceId::from(Uuid::from(device)), device);
}

#[test]
fn validates_identity_references_on_construction_and_decode() {
    for invalid in [
        "example.com",
        "did:Web:example.com",
        "did::x",
        "did:web:",
        "did:x:a:",
        "did:x:a%",
        "did:x:a%2G",
        "did:x:a/path",
        "did:x:a?query",
        "did:x:a#key",
        "did:x: space",
        "did:x:é",
    ] {
        assert!(AgentDid::try_from(invalid.to_owned()).is_err(), "{invalid}");
        assert!(
            serde_json::from_value::<AgentDid>(json!(invalid)).is_err(),
            "{invalid}"
        );
    }
    let encoded = "did:x:part%3A:value";
    assert_eq!(
        AgentDid::try_from(encoded.to_owned()).unwrap().as_str(),
        encoded
    );
    assert!(serde_json::from_value::<DeviceId>(json!("not-a-uuid")).is_err());
    assert!(serde_json::from_value::<TaskStatus>(json!("unknown")).is_err());
}

#[test]
fn enforces_the_task_transition_matrix() {
    use TaskStatus::{Done, Failed, Pending, Running};
    assert_eq!(TaskStatus::default(), Pending);

    for (from, allowed) in [
        (Pending, &[Running][..]),
        (Running, &[Done, Failed]),
        (Done, &[]),
        (Failed, &[]),
    ] {
        assert_eq!(from.is_terminal(), allowed.is_empty());
        for to in [Pending, Running, Done, Failed] {
            let expected = if allowed.contains(&to) {
                Ok(to)
            } else {
                Err(InvalidTaskTransition { from, to })
            };
            assert_eq!(from.transition(to), expected);
        }
    }
}
