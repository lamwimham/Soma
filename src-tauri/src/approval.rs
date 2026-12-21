//! L2 审批模式与可测的委托逻辑；平台弹窗只做薄封装。
//!
//! 审批模式：
//! - `prompt`（默认）：每次 L2 动作都由平台确认。
//! - `session:<秒>`：一次确认后，同一动作作用域在 TTL 内自动放行。
//! - `auto`：开发态自动批准，日志与文档都标注为不可发布默认值。
//!
//! 无论哪种模式，challenge、绑定校验、grant 签发与审计仍走同一条 M1 路径。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use agent_app::security::ApprovalService;
use agent_core::security::approval::{
    ApprovalChallenge, ApprovalError, ApprovalVerifier, VerificationFailure, VerifiedApproval,
};
use agent_core::security::policy::PolicyEvaluation;
use agent_core::security::{ActionDestination, PreparedAction};
use agent_host::ActionApprover;
use chrono::{DateTime, TimeDelta, Utc};
use uuid::Uuid;

/// 平台用户在场确认。失败原因不携带平台错误正文。
#[async_trait::async_trait]
pub trait UserConfirmation: Send + Sync {
    async fn confirm(&self, action: &PreparedAction) -> Result<bool, ()>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalMode {
    Prompt,
    Session { ttl: TimeDelta },
    Auto,
}

impl ApprovalMode {
    pub fn from_env() -> Result<Self, String> {
        match std::env::var("SOMA_APPROVAL_MODE").as_deref() {
            Ok("") | Ok("prompt") | Err(_) => Ok(Self::Prompt),
            Ok("auto") => Ok(Self::Auto),
            Ok(value) if value.starts_with("session:") => {
                let seconds = value
                    .trim_start_matches("session:")
                    .parse::<i64>()
                    .map_err(|_| {
                        "SOMA_APPROVAL_MODE session:<seconds> needs a whole number".to_owned()
                    })?;
                if !(1..=86_400).contains(&seconds) {
                    return Err(
                        "SOMA_APPROVAL_MODE session TTL must be 1..86400 seconds".to_owned()
                    );
                }
                Ok(Self::Session {
                    ttl: TimeDelta::seconds(seconds),
                })
            }
            Ok(other) => Err(format!(
                "SOMA_APPROVAL_MODE must be prompt, auto, or session:<seconds>, got {other}"
            )),
        }
    }
}

type Clock = Arc<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync>;

/// 复用现有 `ActionApprover` 端口的平台审批实现。
pub struct PlatformApprover {
    mode: ApprovalMode,
    confirmation: Arc<dyn UserConfirmation>,
    sessions: Arc<Mutex<HashMap<String, DateTime<Utc>>>>,
    clock: Clock,
}

impl PlatformApprover {
    pub fn new(mode: ApprovalMode, confirmation: Arc<dyn UserConfirmation>, clock: Clock) -> Self {
        Self {
            mode,
            confirmation,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            clock,
        }
    }
}

#[async_trait::async_trait]
impl ActionApprover for PlatformApprover {
    async fn verify(
        &self,
        action: &PreparedAction,
        evaluation: &PolicyEvaluation,
        lifetime: TimeDelta,
        max_uses: u8,
    ) -> Result<VerifiedApproval, ApprovalError> {
        let _ = max_uses;
        let clock = Arc::clone(&self.clock);
        let verifier = SessionVerifier {
            mode: self.mode,
            confirmation: Arc::clone(&self.confirmation),
            sessions: Arc::clone(&self.sessions),
            clock: Arc::clone(&self.clock),
        };
        let service = ApprovalService::new(verifier, move || clock());
        let challenge = service.start(action, evaluation, lifetime)?;
        let evidence = challenge.signing_bytes()?;
        service
            .verify(challenge, action, evaluation, &evidence)
            .await
    }
}

struct SessionVerifier {
    mode: ApprovalMode,
    confirmation: Arc<dyn UserConfirmation>,
    sessions: Arc<Mutex<HashMap<String, DateTime<Utc>>>>,
    clock: Clock,
}

impl SessionVerifier {
    fn scope_key(action: &PreparedAction) -> String {
        let facts = action.facts();
        let destination = match &facts.target.destination {
            ActionDestination::Https(endpoint) => endpoint.as_str().to_owned(),
            ActionDestination::Local => "local".to_owned(),
        };
        format!(
            "{}|{}|{:?}",
            facts.action_id.as_str(),
            destination,
            facts.target.data_scope
        )
    }

    fn session_covered(&self, key: &str, now: DateTime<Utc>) -> bool {
        match self.mode {
            ApprovalMode::Session { .. } => self
                .sessions
                .lock()
                .ok()
                .and_then(|sessions| sessions.get(key).copied())
                .is_some_and(|expires_at| now < expires_at),
            ApprovalMode::Prompt | ApprovalMode::Auto => false,
        }
    }

    fn remember(&self, key: String, now: DateTime<Utc>) {
        if let ApprovalMode::Session { ttl } = self.mode {
            if let Ok(mut sessions) = self.sessions.lock() {
                sessions.insert(key, now + ttl);
            }
        }
    }
}

#[async_trait::async_trait]
impl ApprovalVerifier for SessionVerifier {
    async fn verify(
        &self,
        challenge: &ApprovalChallenge<'_>,
        evidence: &[u8],
    ) -> Result<Uuid, VerificationFailure> {
        let signing = challenge
            .signing_bytes()
            .map_err(|_| VerificationFailure::InvalidEvidence)?;
        if signing.as_slice() != evidence {
            return Err(VerificationFailure::InvalidEvidence);
        }
        let now = (self.clock)().ok_or(VerificationFailure::Unavailable)?;
        let key = Self::scope_key(challenge.action());
        if self.session_covered(&key, now) {
            return Ok(Uuid::new_v4());
        }
        match self.mode {
            ApprovalMode::Auto => Ok(Uuid::new_v4()),
            ApprovalMode::Prompt | ApprovalMode::Session { .. } => {
                if self
                    .confirmation
                    .confirm(challenge.action())
                    .await
                    .map_err(|_| VerificationFailure::Unavailable)?
                {
                    self.remember(key, now);
                    Ok(Uuid::new_v4())
                } else {
                    Err(VerificationFailure::Rejected)
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub fn platform_confirmation(reason: String) -> Arc<dyn UserConfirmation> {
    Arc::new(macos::LocalAuthenticationConfirmation { reason })
}

#[cfg(not(target_os = "macos"))]
pub fn platform_confirmation(_reason: String) -> Arc<dyn UserConfirmation> {
    Arc::new(UnsupportedConfirmation)
}

#[cfg(not(target_os = "macos"))]
struct UnsupportedConfirmation;

#[cfg(not(target_os = "macos"))]
#[async_trait::async_trait]
impl UserConfirmation for UnsupportedConfirmation {
    async fn confirm(&self, _action: &PreparedAction) -> Result<bool, ()> {
        Err(())
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::UserConfirmation;
    use agent_core::security::PreparedAction;
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::NSString;
    use objc2_local_authentication::{LAContext, LAPolicy};

    pub struct LocalAuthenticationConfirmation {
        pub reason: String,
    }

    #[async_trait::async_trait]
    impl UserConfirmation for LocalAuthenticationConfirmation {
        async fn confirm(&self, _action: &PreparedAction) -> Result<bool, ()> {
            let (sender, receiver) = tokio::sync::oneshot::channel();
            let sender = std::sync::Arc::new(std::sync::Mutex::new(Some(sender)));
            {
                // 平台对象不跨 await 持有；框架会复制 reply block 供异步回调使用。
                let context = unsafe { LAContext::new() };
                // 允许生物识别或设备密码；锁屏/不可用时直接失败关闭。
                let policy = LAPolicy::DeviceOwnerAuthentication;
                if unsafe { context.canEvaluatePolicy_error(policy) }.is_err() {
                    return Err(());
                }
                let reply_sender = std::sync::Arc::clone(&sender);
                let reply = RcBlock::new(move |success: Bool, _error: *mut _| {
                    if let Ok(mut sender) = reply_sender.lock() {
                        if let Some(sender) = sender.take() {
                            let _ = sender.send(success.as_bool());
                        }
                    }
                });
                unsafe {
                    context.evaluatePolicy_localizedReason_reply(
                        policy,
                        &NSString::from_str(&self.reason),
                        &reply,
                    );
                }
            }
            tokio::time::timeout(std::time::Duration::from_secs(120), receiver)
                .await
                .ok()
                .and_then(Result::ok)
                .ok_or(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_app::security::prepare_action;
    use agent_core::identity::{AgentDid, DeviceId, TaskId, UserId};
    use agent_core::security::policy::{LocalPolicy, SubjectTrust};
    use agent_core::security::{
        ActionContext, ActionFacts, ActionId, ActionProposal, ActionResource, ActionTarget,
        DataScope, HttpsEndpoint,
    };
    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const POLICY: &str = r#"{
      "schema_version": 1,
      "revision": 7,
      "rules": [
        {"action_id": "model.invoke", "destination": "https://provider.example/chat", "max_data_scope": "agent_private"},
        {"action_id": "model.invoke", "destination": "https://other.example/chat", "max_data_scope": "agent_private"}
      ]
    }"#;

    struct FakeConfirmation {
        calls: AtomicUsize,
        responses: Mutex<VecDeque<Result<bool, ()>>>,
    }

    impl FakeConfirmation {
        fn new(responses: Vec<Result<bool, ()>>) -> Arc<Self> {
            Arc::new(Self {
                calls: AtomicUsize::new(0),
                responses: Mutex::new(responses.into()),
            })
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    #[async_trait::async_trait]
    impl UserConfirmation for FakeConfirmation {
        async fn confirm(&self, _action: &PreparedAction) -> Result<bool, ()> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Ok(true))
        }
    }

    fn clock() -> (Arc<Mutex<DateTime<Utc>>>, Clock) {
        let state = Arc::new(Mutex::new(Utc::now()));
        let clock_state = Arc::clone(&state);
        let clock: Clock = Arc::new(move || Some(*clock_state.lock().unwrap()));
        (state, clock)
    }

    fn prepared(policy: &LocalPolicy, destination: &str) -> (PreparedAction, PolicyEvaluation) {
        let agent = AgentDid::try_from("did:web:local.soma".to_owned()).unwrap();
        let facts = ActionFacts {
            action_id: ActionId::try_from("model.invoke".to_owned()).unwrap(),
            context: ActionContext {
                owner: UserId::from(Uuid::from_u128(1)),
                agent_did: agent.clone(),
                device: DeviceId::from(Uuid::from_u128(2)),
                task: TaskId::from(Uuid::from_u128(3)),
                request_id: Uuid::from_u128(4),
                attempt_id: Uuid::from_u128(5),
            },
            target: ActionTarget {
                resource: ActionResource::new(agent, "provider/deepseek".to_owned()).unwrap(),
                data_scope: DataScope::AgentPrivate,
                destination: ActionDestination::Https(
                    HttpsEndpoint::try_from(destination).unwrap(),
                ),
                plugin: None,
            },
            policy_revision: policy.revision().unwrap(),
        };
        let proposal: ActionProposal =
            serde_json::from_value(json!({"action_id": "model.invoke"})).unwrap();
        let action = prepare_action(proposal, facts, json!({"payload": {"messages": []}})).unwrap();
        let evaluation = policy.evaluate(&action, SubjectTrust::Verified, None);
        (action, evaluation)
    }

    fn policy() -> LocalPolicy {
        LocalPolicy::load(Some(POLICY))
    }

    #[test]
    fn parses_approval_modes() {
        std::env::remove_var("SOMA_APPROVAL_MODE");
        assert_eq!(ApprovalMode::from_env(), Ok(ApprovalMode::Prompt));
        std::env::set_var("SOMA_APPROVAL_MODE", "auto");
        assert_eq!(ApprovalMode::from_env(), Ok(ApprovalMode::Auto));
        std::env::set_var("SOMA_APPROVAL_MODE", "session:90");
        assert_eq!(
            ApprovalMode::from_env(),
            Ok(ApprovalMode::Session {
                ttl: TimeDelta::seconds(90)
            })
        );
        std::env::set_var("SOMA_APPROVAL_MODE", "session:0");
        assert!(ApprovalMode::from_env().is_err());
        std::env::set_var("SOMA_APPROVAL_MODE", "sometimes");
        assert!(ApprovalMode::from_env().is_err());
        std::env::remove_var("SOMA_APPROVAL_MODE");
    }

    #[tokio::test]
    async fn auto_mode_never_prompts() {
        let confirmation = FakeConfirmation::new(vec![]);
        let (_, clock) = clock();
        let approver = PlatformApprover::new(ApprovalMode::Auto, confirmation.clone(), clock);
        let policy = policy();
        let (action, evaluation) = prepared(&policy, "https://provider.example/chat");
        approver
            .verify(&action, &evaluation, TimeDelta::seconds(90), 1)
            .await
            .unwrap();
        assert_eq!(confirmation.calls(), 0);
    }

    #[tokio::test]
    async fn prompt_mode_confirms_every_time() {
        let confirmation = FakeConfirmation::new(vec![Ok(true), Ok(true)]);
        let (_, clock) = clock();
        let approver = PlatformApprover::new(ApprovalMode::Prompt, confirmation.clone(), clock);
        let policy = policy();
        let (action, evaluation) = prepared(&policy, "https://provider.example/chat");
        for _ in 0..2 {
            approver
                .verify(&action, &evaluation, TimeDelta::seconds(90), 1)
                .await
                .unwrap();
        }
        assert_eq!(confirmation.calls(), 2);
    }

    #[tokio::test]
    async fn session_mode_delegates_within_ttl_and_expires() {
        let confirmation = FakeConfirmation::new(vec![Ok(true), Ok(true)]);
        let (now, clock) = clock();
        let approver = PlatformApprover::new(
            ApprovalMode::Session {
                ttl: TimeDelta::seconds(60),
            },
            confirmation.clone(),
            clock,
        );
        let policy = policy();
        let (action, evaluation) = prepared(&policy, "https://provider.example/chat");
        approver
            .verify(&action, &evaluation, TimeDelta::seconds(90), 1)
            .await
            .unwrap();
        approver
            .verify(&action, &evaluation, TimeDelta::seconds(90), 1)
            .await
            .unwrap();
        assert_eq!(confirmation.calls(), 1);

        *now.lock().unwrap() += TimeDelta::seconds(61);
        approver
            .verify(&action, &evaluation, TimeDelta::seconds(90), 1)
            .await
            .unwrap();
        assert_eq!(confirmation.calls(), 2);
    }

    #[tokio::test]
    async fn session_scope_does_not_cover_other_destinations() {
        let confirmation = FakeConfirmation::new(vec![Ok(true), Ok(true)]);
        let (_, clock) = clock();
        let approver = PlatformApprover::new(
            ApprovalMode::Session {
                ttl: TimeDelta::seconds(60),
            },
            confirmation.clone(),
            clock,
        );
        let policy = policy();
        let (first, first_eval) = prepared(&policy, "https://provider.example/chat");
        let (second, second_eval) = prepared(&policy, "https://other.example/chat");
        approver
            .verify(&first, &first_eval, TimeDelta::seconds(90), 1)
            .await
            .unwrap();
        approver
            .verify(&second, &second_eval, TimeDelta::seconds(90), 1)
            .await
            .unwrap();
        assert_eq!(confirmation.calls(), 2);
    }

    #[tokio::test]
    async fn rejection_and_unavailable_fail_closed() {
        for response in [Ok(false), Err(())] {
            let confirmation = FakeConfirmation::new(vec![response]);
            let (_, clock) = clock();
            let approver = PlatformApprover::new(ApprovalMode::Prompt, confirmation, clock);
            let policy = policy();
            let (action, evaluation) = prepared(&policy, "https://provider.example/chat");
            assert!(approver
                .verify(&action, &evaluation, TimeDelta::seconds(90), 1)
                .await
                .is_err());
        }
    }

    #[tokio::test]
    async fn verifier_rejects_evidence_that_does_not_match_the_challenge() {
        let confirmation = FakeConfirmation::new(vec![Ok(true)]);
        let (_, clock) = clock();
        let verifier = SessionVerifier {
            mode: ApprovalMode::Prompt,
            confirmation,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            clock: clock.clone(),
        };
        let policy = policy();
        let (action, evaluation) = prepared(&policy, "https://provider.example/chat");
        let challenge =
            ApprovalChallenge::new(&action, &evaluation, Utc::now(), TimeDelta::seconds(90))
                .unwrap();
        assert_eq!(
            verifier.verify(&challenge, b"wrong").await,
            Err(VerificationFailure::InvalidEvidence)
        );
    }
}
