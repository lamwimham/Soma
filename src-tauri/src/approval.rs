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
use hmac::{Hmac, Mac};
use sha2::Sha256;
use uuid::Uuid;

/// 应用级审批签名：应用持有密钥，密钥由系统钥匙串保护；证据只绑定 challenge 字节。
pub trait ApprovalSigner: Send + Sync {
    fn sign(&self, bytes: &[u8]) -> Result<Vec<u8>, ()>;
    fn verify(&self, bytes: &[u8], evidence: &[u8]) -> bool;
}

type HmacSha256 = Hmac<Sha256>;

fn tag(key: &[u8], bytes: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(bytes);
    mac.finalize().into_bytes().to_vec()
}

/// 开发与测试用的固定密钥签名器；生产使用 `KeychainApprovalSigner`。
#[cfg(test)]
pub struct StaticApprovalSigner {
    key: Vec<u8>,
}

#[cfg(test)]
impl StaticApprovalSigner {
    pub fn new(key: &[u8]) -> Self {
        Self { key: key.to_vec() }
    }
}

#[cfg(test)]
impl ApprovalSigner for StaticApprovalSigner {
    fn sign(&self, bytes: &[u8]) -> Result<Vec<u8>, ()> {
        Ok(tag(&self.key, bytes))
    }

    fn verify(&self, bytes: &[u8], evidence: &[u8]) -> bool {
        let mut mac = HmacSha256::new_from_slice(&self.key).expect("HMAC accepts any key length");
        mac.update(bytes);
        mac.verify_slice(evidence).is_ok()
    }
}

/// 生产签名器：32 字节密钥保存在系统钥匙串，首次启动生成。
pub struct KeychainApprovalSigner {
    key: Vec<u8>,
}

impl KeychainApprovalSigner {
    pub fn open() -> Result<Self, std::io::Error> {
        let entry = keyring::Entry::new("com.soma.agent.approval", "challenge-signing-key")
            .map_err(|_| std::io::Error::other("approval keyring unavailable"))?;
        let key = match entry.get_password() {
            Ok(hex) => decode_hex(&hex)
                .ok_or_else(|| std::io::Error::other("approval key is malformed"))?,
            Err(keyring::Error::NoEntry) => {
                let generated = generate_key();
                entry
                    .set_password(&encode_hex(&generated))
                    .map_err(|_| std::io::Error::other("approval key cannot be stored"))?;
                generated
            }
            Err(_) => return Err(std::io::Error::other("approval keyring unavailable")),
        };
        Ok(Self { key })
    }
}

impl ApprovalSigner for KeychainApprovalSigner {
    fn sign(&self, bytes: &[u8]) -> Result<Vec<u8>, ()> {
        Ok(tag(&self.key, bytes))
    }

    fn verify(&self, bytes: &[u8], evidence: &[u8]) -> bool {
        let mut mac = HmacSha256::new_from_slice(&self.key).expect("HMAC accepts any key length");
        mac.update(bytes);
        mac.verify_slice(evidence).is_ok()
    }
}

fn generate_key() -> Vec<u8> {
    let mut key = Vec::with_capacity(32);
    key.extend_from_slice(Uuid::new_v4().as_bytes());
    key.extend_from_slice(Uuid::new_v4().as_bytes());
    key
}

fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if text.len() != 64 {
        return None;
    }
    (0..32)
        .map(|index| u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok())
        .collect()
}

/// 审批界面返回的授权范围。Session 只对同一动作作用域、限时有效，可随时取消。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalChoice {
    Deny,
    Once,
    Session,
}

/// 平台用户在场确认。失败原因不携带平台错误正文。
///
/// 审批界面先收集用户的 Deny/Once/Session 选择，再调用这里完成系统级在场确认。
#[async_trait::async_trait]
pub trait UserConfirmation: Send + Sync {
    async fn confirm(
        &self,
        action: &PreparedAction,
        evaluation: &PolicyEvaluation,
    ) -> Result<ApprovalChoice, ()>;
}

/// Prompt 模式下用户选择“本次会话允许”时的默认委托时长。
const DEFAULT_DELEGATION_TTL: TimeDelta = TimeDelta::minutes(5);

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
    signer: Arc<dyn ApprovalSigner>,
    sessions: Arc<Mutex<HashMap<String, DateTime<Utc>>>>,
    clock: Clock,
}

impl PlatformApprover {
    pub fn new(
        mode: ApprovalMode,
        confirmation: Arc<dyn UserConfirmation>,
        signer: Arc<dyn ApprovalSigner>,
        clock: Clock,
    ) -> Self {
        Self {
            mode,
            confirmation,
            signer,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            clock,
        }
    }

    /// 清理过期委托后返回最晚的会话授权到期时间，供桌面界面展示可撤销的状态。
    pub fn active_session_until(&self) -> Option<DateTime<Utc>> {
        let now = (self.clock)()?;
        let mut sessions = self.sessions.lock().ok()?;
        sessions.retain(|_, expires_at| now < *expires_at);
        sessions.values().copied().max()
    }

    /// 撤销当前所有内存中的会话委托；下一次相同动作必须重新审批。
    pub fn revoke_sessions(&self) {
        if let Ok(mut sessions) = self.sessions.lock() {
            sessions.clear();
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
        let clock = Arc::clone(&self.clock);
        let verifier = SessionVerifier {
            mode: self.mode,
            confirmation: Arc::clone(&self.confirmation),
            signer: Arc::clone(&self.signer),
            sessions: Arc::clone(&self.sessions),
            clock: Arc::clone(&self.clock),
            evaluation,
        };
        let service = ApprovalService::new(verifier, move || clock());
        let challenge = service.start_with_uses(action, evaluation, lifetime, max_uses)?;
        let signing = challenge.signing_bytes()?;
        let evidence = self
            .signer
            .sign(&signing)
            .map_err(|_| ApprovalError::VerifierUnavailable)?;
        service
            .verify(challenge, action, evaluation, &evidence)
            .await
    }
}

struct SessionVerifier<'a> {
    mode: ApprovalMode,
    confirmation: Arc<dyn UserConfirmation>,
    signer: Arc<dyn ApprovalSigner>,
    sessions: Arc<Mutex<HashMap<String, DateTime<Utc>>>>,
    clock: Clock,
    evaluation: &'a PolicyEvaluation,
}

impl SessionVerifier<'_> {
    fn scope_key(action: &PreparedAction) -> String {
        let facts = action.facts();
        let destination = match &facts.target.destination {
            ActionDestination::Https(endpoint) => endpoint.as_str().to_owned(),
            ActionDestination::Local => "local".to_owned(),
        };
        // 委托只覆盖完全相同的动作作用域：资源与插件制品变化必须重新询问。
        let plugin = facts
            .target
            .plugin
            .as_ref()
            .map(|plugin| format!("{}#{}", plugin.identity(), plugin.artifact_sha256()))
            .unwrap_or_default();
        format!(
            "{}|{}|{:?}|{}|{}|{}",
            facts.action_id.as_str(),
            destination,
            facts.target.data_scope,
            facts.target.resource.agent_did.as_str(),
            facts.target.resource.reference(),
            plugin
        )
    }

    fn session_covered(&self, key: &str, now: DateTime<Utc>) -> bool {
        self.sessions
            .lock()
            .ok()
            .and_then(|sessions| sessions.get(key).copied())
            .is_some_and(|expires_at| now < expires_at)
    }

    fn remember(&self, key: String, now: DateTime<Utc>, ttl: TimeDelta) {
        if let Ok(mut sessions) = self.sessions.lock() {
            sessions.insert(key, now + ttl);
        }
    }

    fn delegation_ttl(&self) -> TimeDelta {
        match self.mode {
            ApprovalMode::Session { ttl } => ttl,
            ApprovalMode::Prompt | ApprovalMode::Auto => DEFAULT_DELEGATION_TTL,
        }
    }
}

#[async_trait::async_trait]
impl ApprovalVerifier for SessionVerifier<'_> {
    async fn verify(
        &self,
        challenge: &ApprovalChallenge<'_>,
        evidence: &[u8],
    ) -> Result<Uuid, VerificationFailure> {
        let signing = challenge
            .signing_bytes()
            .map_err(|_| VerificationFailure::InvalidEvidence)?;
        if !self.signer.verify(&signing, evidence) {
            return Err(VerificationFailure::InvalidEvidence);
        }
        let now = (self.clock)().ok_or(VerificationFailure::Unavailable)?;
        let key = Self::scope_key(challenge.action());
        if self.session_covered(&key, now) {
            return Ok(Uuid::new_v4());
        }
        if matches!(self.mode, ApprovalMode::Auto) {
            return Ok(Uuid::new_v4());
        }
        let choice = self
            .confirmation
            .confirm(challenge.action(), self.evaluation)
            .await
            .map_err(|_| VerificationFailure::Unavailable)?;
        match choice {
            ApprovalChoice::Deny => Err(VerificationFailure::Rejected),
            ApprovalChoice::Once => {
                // 环境级 session 模式保留原有“确认即委托到 TTL”的行为。
                if matches!(self.mode, ApprovalMode::Session { .. }) {
                    self.remember(key, now, self.delegation_ttl());
                }
                Ok(Uuid::new_v4())
            }
            ApprovalChoice::Session => {
                self.remember(key, now, self.delegation_ttl());
                Ok(Uuid::new_v4())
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
    async fn confirm(
        &self,
        _action: &PreparedAction,
        _evaluation: &PolicyEvaluation,
    ) -> Result<ApprovalChoice, ()> {
        Err(())
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::{ApprovalChoice, UserConfirmation};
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
        async fn confirm(
            &self,
            _action: &PreparedAction,
            _evaluation: &agent_core::security::policy::PolicyEvaluation,
        ) -> Result<ApprovalChoice, ()> {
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
                .filter(|confirmed| *confirmed)
                .map(|_| ApprovalChoice::Once)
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

    fn test_signer() -> Arc<dyn ApprovalSigner> {
        Arc::new(StaticApprovalSigner::new(
            b"0123456789abcdef0123456789abcdef",
        ))
    }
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
        responses: Mutex<VecDeque<Result<ApprovalChoice, ()>>>,
    }

    impl FakeConfirmation {
        fn new(responses: Vec<Result<ApprovalChoice, ()>>) -> Arc<Self> {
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
        async fn confirm(
            &self,
            _action: &PreparedAction,
            _evaluation: &PolicyEvaluation,
        ) -> Result<ApprovalChoice, ()> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Ok(ApprovalChoice::Once))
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
        let approver = PlatformApprover::new(
            ApprovalMode::Auto,
            confirmation.clone(),
            test_signer(),
            clock,
        );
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
        let confirmation =
            FakeConfirmation::new(vec![Ok(ApprovalChoice::Once), Ok(ApprovalChoice::Once)]);
        let (_, clock) = clock();
        let approver = PlatformApprover::new(
            ApprovalMode::Prompt,
            confirmation.clone(),
            test_signer(),
            clock,
        );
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
    async fn prompt_session_choice_delegates_within_the_ttl() {
        let confirmation =
            FakeConfirmation::new(vec![Ok(ApprovalChoice::Once), Ok(ApprovalChoice::Session)]);
        let (now, clock) = clock();
        let approver = PlatformApprover::new(
            ApprovalMode::Prompt,
            confirmation.clone(),
            test_signer(),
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
        approver
            .verify(&action, &evaluation, TimeDelta::seconds(90), 1)
            .await
            .unwrap();
        assert_eq!(confirmation.calls(), 2);

        *now.lock().unwrap() += TimeDelta::seconds(301);
        approver
            .verify(&action, &evaluation, TimeDelta::seconds(90), 1)
            .await
            .unwrap();
        assert_eq!(confirmation.calls(), 3);
    }

    #[tokio::test]
    async fn session_mode_delegates_within_ttl_and_expires() {
        let confirmation =
            FakeConfirmation::new(vec![Ok(ApprovalChoice::Once), Ok(ApprovalChoice::Once)]);
        let (now, clock) = clock();
        let approver = PlatformApprover::new(
            ApprovalMode::Session {
                ttl: TimeDelta::seconds(60),
            },
            confirmation.clone(),
            test_signer(),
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
        let confirmation =
            FakeConfirmation::new(vec![Ok(ApprovalChoice::Once), Ok(ApprovalChoice::Once)]);
        let (_, clock) = clock();
        let approver = PlatformApprover::new(
            ApprovalMode::Session {
                ttl: TimeDelta::seconds(60),
            },
            confirmation.clone(),
            test_signer(),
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
    async fn session_scope_does_not_cover_another_resource() {
        let confirmation =
            FakeConfirmation::new(vec![Ok(ApprovalChoice::Session), Ok(ApprovalChoice::Once)]);
        let (_, clock) = clock();
        let approver = PlatformApprover::new(
            ApprovalMode::Prompt,
            confirmation.clone(),
            test_signer(),
            clock,
        );
        let policy = policy();
        let (first, first_eval) = prepared(&policy, "https://provider.example/chat");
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
                resource: ActionResource::new(agent, "provider/other".to_owned()).unwrap(),
                data_scope: DataScope::AgentPrivate,
                destination: ActionDestination::Https(
                    HttpsEndpoint::try_from("https://provider.example/chat").unwrap(),
                ),
                plugin: None,
            },
            policy_revision: policy.revision().unwrap(),
        };
        let proposal: ActionProposal =
            serde_json::from_value(json!({"action_id": "model.invoke"})).unwrap();
        let second = prepare_action(proposal, facts, json!({"payload": {"messages": []}})).unwrap();
        let second_eval = policy.evaluate(&second, SubjectTrust::Verified, None);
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
    async fn zero_approved_uses_are_rejected_before_prompting() {
        let confirmation = FakeConfirmation::new(vec![Ok(ApprovalChoice::Once)]);
        let (_, clock) = clock();
        let approver = PlatformApprover::new(
            ApprovalMode::Prompt,
            confirmation.clone(),
            test_signer(),
            clock,
        );
        let policy = policy();
        let (action, evaluation) = prepared(&policy, "https://provider.example/chat");
        assert!(approver
            .verify(&action, &evaluation, TimeDelta::seconds(90), 0)
            .await
            .is_err());
        assert_eq!(confirmation.calls(), 0);
    }

    #[tokio::test]
    async fn rejection_and_unavailable_fail_closed() {
        for response in [Ok(ApprovalChoice::Deny), Err(())] {
            let confirmation = FakeConfirmation::new(vec![response]);
            let (_, clock) = clock();
            let approver =
                PlatformApprover::new(ApprovalMode::Prompt, confirmation, test_signer(), clock);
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
        let confirmation = FakeConfirmation::new(vec![Ok(ApprovalChoice::Once)]);
        let (_, clock) = clock();
        let policy = policy();
        let (action, evaluation) = prepared(&policy, "https://provider.example/chat");
        let verifier = SessionVerifier {
            mode: ApprovalMode::Prompt,
            confirmation,
            signer: test_signer(),
            sessions: Arc::new(Mutex::new(HashMap::new())),
            clock: clock.clone(),
            evaluation: &evaluation,
        };
        let challenge =
            ApprovalChallenge::new(&action, &evaluation, Utc::now(), TimeDelta::seconds(90))
                .unwrap();
        assert_eq!(
            verifier.verify(&challenge, b"wrong").await,
            Err(VerificationFailure::InvalidEvidence)
        );
    }
}

#[cfg(test)]
mod signer_tests {
    use super::*;

    #[test]
    fn app_signer_round_trips_and_rejects_changed_bytes() {
        let signer = StaticApprovalSigner::new(b"0123456789abcdef0123456789abcdef");
        let evidence = signer.sign(b"approval").unwrap();
        assert!(signer.verify(b"approval", &evidence));
        assert!(!signer.verify(b"changed", &evidence));
        let mut tampered = evidence.clone();
        tampered[0] ^= 1;
        assert!(!signer.verify(b"approval", &tampered));
    }
}
