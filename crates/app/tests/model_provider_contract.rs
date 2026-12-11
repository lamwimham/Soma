use std::sync::atomic::{AtomicUsize, Ordering};

use agent_app::model::generate_reply;
use agent_core::identity::AgentDid;
use agent_core::model::{
    ModelContext, ModelProvider, ModelProviderError, ModelRequest, ModelRequestIssue, ModelResponse,
};
use async_trait::async_trait;
use serde_json::{json, Value};

const REQUEST: &str = r#"{"messages":[{"role":"user","text":"Hello"}]}"#;

struct FakeProvider {
    calls: AtomicUsize,
    result: Result<ModelResponse, ModelProviderError>,
}

#[async_trait]
impl ModelProvider for FakeProvider {
    async fn generate(
        &self,
        context: &ModelContext,
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelProviderError> {
        assert_eq!(context, &context_fixture());
        assert_eq!(*request, request_fixture());
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.result.clone()
    }
}

fn context_fixture() -> ModelContext {
    ModelContext {
        agent_did: AgentDid::try_from("did:web:agent.example".to_owned()).unwrap(),
        device_id: serde_json::from_str(r#""01890f15-a00f-7d14-8259-b40d66bf9513""#).unwrap(),
        task_id: serde_json::from_str(r#""01890f15-a00f-7d14-8259-b40d66bf9514""#).unwrap(),
    }
}

fn request_fixture() -> ModelRequest {
    serde_json::from_str(REQUEST).unwrap()
}

#[tokio::test]
async fn forwards_valid_requests_and_public_outcomes() {
    for expected in [
        Ok(ModelResponse {
            text: "Welcome".into(),
        }),
        Err(ModelProviderError::ProviderUnavailable),
        Err(ModelProviderError::CredentialUnavailable),
    ] {
        let provider = FakeProvider {
            calls: AtomicUsize::new(0),
            result: expected.clone(),
        };
        assert_eq!(
            generate_reply(&provider, &context_fixture(), &request_fixture()).await,
            expected
        );
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
    }
}

#[tokio::test]
async fn rejects_invalid_input_before_provider_invocation() {
    let provider = FakeProvider {
        calls: AtomicUsize::new(0),
        result: Err(ModelProviderError::ProviderUnavailable),
    };
    let mut blank = request_fixture();
    blank.messages[0].text = " \n".into();
    for (request, issue) in [
        (
            ModelRequest { messages: vec![] },
            ModelRequestIssue::MissingMessages,
        ),
        (blank, ModelRequestIssue::EmptyMessage { index: 0 }),
    ] {
        assert_eq!(
            generate_reply(&provider, &context_fixture(), &request).await,
            Err(ModelProviderError::InvalidRequest(issue))
        );
    }
    assert_eq!(provider.calls.load(Ordering::Relaxed), 0);
}

#[test]
fn keeps_the_request_response_and_error_wire_shapes_stable() {
    assert_eq!(
        serde_json::to_value(request_fixture()).unwrap(),
        serde_json::from_str::<Value>(REQUEST).unwrap()
    );
    assert_eq!(
        serde_json::to_value(ModelResponse {
            text: "Welcome".into()
        })
        .unwrap(),
        json!({"text": "Welcome"})
    );
    for (error, expected) in [
        (
            ModelProviderError::InvalidRequest(ModelRequestIssue::MissingMessages),
            json!({"code":"invalid_request","details":{"reason":"missing_messages"}}),
        ),
        (
            ModelProviderError::InvalidRequest(ModelRequestIssue::EmptyMessage { index: 2 }),
            json!({"code":"invalid_request","details":{"reason":"empty_message","index":2}}),
        ),
        (
            ModelProviderError::ProviderUnavailable,
            json!({"code":"provider_unavailable"}),
        ),
        (
            ModelProviderError::CredentialUnavailable,
            json!({"code":"credential_unavailable"}),
        ),
    ] {
        assert_eq!(serde_json::to_value(error).unwrap(), expected);
        assert_eq!(
            serde_json::from_value::<ModelProviderError>(expected).unwrap(),
            error
        );
    }
}
