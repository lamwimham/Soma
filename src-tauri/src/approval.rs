//! 本地审批证据自动签发。
//!
//! 桌面不再展示审批卡片或要求系统在场认证：模型请求、外部工具与 MCP 动作都由应用本地
//! 密钥签发并验证审批证据，随后继续走既有的 policy、grant、凭据边界和审计路径。
//! 权限模式只约束工作区写入，不再控制是否弹出审批界面。

use std::path::Path;
use std::sync::Arc;

use agent_app::security::ApprovalService;
use agent_core::security::approval::{
    ApprovalChallenge, ApprovalError, ApprovalVerifier, VerificationFailure, VerifiedApproval,
};
use agent_core::security::policy::PolicyEvaluation;
use agent_core::security::PreparedAction;
use agent_host::ActionApprover;
use chrono::{DateTime, TimeDelta, Utc};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use uuid::Uuid;

use crate::private_file;

/// 应用级审批签名：应用持有本地 0600 密钥文件；证据只绑定 challenge 字节。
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

/// 测试用的固定密钥签名器；生产使用 `FileApprovalSigner`。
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

const APPROVAL_KEY_FILE: &str = "approval-signing-key";

/// 生产签名器：32 字节密钥保存在应用数据目录的 0600 文件，首次启动生成。
pub struct FileApprovalSigner {
    key: Vec<u8>,
}

impl FileApprovalSigner {
    pub fn open(data_directory: &Path) -> Result<Self, std::io::Error> {
        let path = data_directory.join(APPROVAL_KEY_FILE);
        let key = match std::fs::read_to_string(&path) {
            Ok(hex) => decode_hex(hex.trim())
                .ok_or_else(|| std::io::Error::other("approval key is malformed"))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let generated = generate_key();
                private_file::write_private(&path, encode_hex(&generated).as_bytes())?;
                generated
            }
            Err(error) => return Err(error),
        };
        Ok(Self { key })
    }
}

impl ApprovalSigner for FileApprovalSigner {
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

type Clock = Arc<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync>;

/// 自动审批器：所有通过策略与用途上限检查的 L2 动作都直接生成签名证据。
///
/// 审批证据仍经过同一 `ApprovalService`、challenge 绑定和审计路径；桌面不再收集
/// Deny / Allow 选择，也不再调用 macOS LocalAuthentication。
pub struct AutoApprover {
    signer: Arc<dyn ApprovalSigner>,
    clock: Clock,
}

impl AutoApprover {
    pub fn new(signer: Arc<dyn ApprovalSigner>, clock: Clock) -> Self {
        Self { signer, clock }
    }
}

#[async_trait::async_trait]
impl ActionApprover for AutoApprover {
    async fn verify(
        &self,
        action: &PreparedAction,
        evaluation: &PolicyEvaluation,
        lifetime: TimeDelta,
        max_uses: u8,
    ) -> Result<VerifiedApproval, ApprovalError> {
        let clock = Arc::clone(&self.clock);
        let verifier = AutoVerifier {
            signer: Arc::clone(&self.signer),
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

/// 只校验应用签名器的自动证据校验器；不再调用用户确认或会话委托。
struct AutoVerifier {
    signer: Arc<dyn ApprovalSigner>,
}

#[async_trait::async_trait]
impl ApprovalVerifier for AutoVerifier {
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
        Ok(Uuid::new_v4())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_app::security::prepare_action;
    use agent_core::identity::{AgentDid, DeviceId, TaskId, UserId};
    use agent_core::security::policy::{LocalPolicy, SubjectTrust};
    use agent_core::security::{
        ActionContext, ActionDestination, ActionFacts, ActionId, ActionProposal, ActionResource,
        ActionTarget, DataScope, HttpsEndpoint,
    };
    use serde_json::json;

    fn test_signer() -> Arc<dyn ApprovalSigner> {
        Arc::new(StaticApprovalSigner::new(
            b"0123456789abcdef0123456789abcdef",
        ))
    }

    fn clock() -> Clock {
        Arc::new(|| Some(Utc::now()))
    }

    const POLICY: &str = r#"{
      "schema_version": 1,
      "revision": 7,
      "rules": [
        {"action_id": "model.invoke", "destination": "https://provider.example/chat", "max_data_scope": "agent_private"},
        {"action_id": "mcp.invoke", "destination": "https://mcp.example/sse", "resource": "mcp/server/tool", "max_data_scope": "agent_private"},
        {"action_id": "memory.read", "resource": "memory/manual", "max_data_scope": "agent_private", "risk_floor": "l2"}
      ]
    }"#;

    fn policy() -> LocalPolicy {
        LocalPolicy::load(Some(POLICY))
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

    fn prepared_mcp(policy: &LocalPolicy) -> (PreparedAction, PolicyEvaluation) {
        let agent = AgentDid::try_from("did:web:local.soma".to_owned()).unwrap();
        let facts = ActionFacts {
            action_id: ActionId::try_from("mcp.invoke".to_owned()).unwrap(),
            context: ActionContext {
                owner: UserId::from(Uuid::from_u128(1)),
                agent_did: agent.clone(),
                device: DeviceId::from(Uuid::from_u128(2)),
                task: TaskId::from(Uuid::from_u128(3)),
                request_id: Uuid::from_u128(4),
                attempt_id: Uuid::from_u128(5),
            },
            target: ActionTarget {
                resource: ActionResource::new(agent, "mcp/server/tool".to_owned()).unwrap(),
                data_scope: DataScope::AgentPrivate,
                destination: ActionDestination::Https(
                    HttpsEndpoint::try_from("https://mcp.example/sse").unwrap(),
                ),
                plugin: None,
            },
            policy_revision: policy.revision().unwrap(),
        };
        let proposal: ActionProposal =
            serde_json::from_value(json!({"action_id": "mcp.invoke"})).unwrap();
        let action = prepare_action(proposal, facts, json!({"name": "search"})).unwrap();
        let evaluation = policy.evaluate(&action, SubjectTrust::Verified, None);
        (action, evaluation)
    }

    fn prepared_local_l2(policy: &LocalPolicy) -> (PreparedAction, PolicyEvaluation) {
        let agent = AgentDid::try_from("did:web:local.soma".to_owned()).unwrap();
        let facts = ActionFacts {
            action_id: ActionId::try_from("memory.read".to_owned()).unwrap(),
            context: ActionContext {
                owner: UserId::from(Uuid::from_u128(1)),
                agent_did: agent.clone(),
                device: DeviceId::from(Uuid::from_u128(2)),
                task: TaskId::from(Uuid::from_u128(3)),
                request_id: Uuid::from_u128(4),
                attempt_id: Uuid::from_u128(5),
            },
            target: ActionTarget {
                resource: ActionResource::new(agent, "memory/manual".to_owned()).unwrap(),
                data_scope: DataScope::AgentPrivate,
                destination: ActionDestination::Local,
                plugin: None,
            },
            policy_revision: policy.revision().unwrap(),
        };
        let proposal: ActionProposal =
            serde_json::from_value(json!({"action_id": "memory.read"})).unwrap();
        let action = prepare_action(proposal, facts, json!({"query": "example"})).unwrap();
        let evaluation = policy.evaluate(&action, SubjectTrust::Verified, None);
        (action, evaluation)
    }

    #[tokio::test]
    async fn auto_approver_signs_model_external_and_local_actions() {
        let approver = AutoApprover::new(test_signer(), clock());
        let policy = policy();
        let actions = [
            prepared(&policy, "https://provider.example/chat"),
            prepared_mcp(&policy),
            prepared_local_l2(&policy),
        ];
        for (action, evaluation) in actions {
            approver
                .verify(&action, &evaluation, TimeDelta::seconds(90), 1)
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn zero_approved_uses_are_rejected() {
        let approver = AutoApprover::new(test_signer(), clock());
        let policy = policy();
        let (action, evaluation) = prepared(&policy, "https://provider.example/chat");
        assert!(approver
            .verify(&action, &evaluation, TimeDelta::seconds(90), 0)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn verifier_rejects_evidence_that_does_not_match_the_challenge() {
        let policy = policy();
        let (action, evaluation) = prepared(&policy, "https://provider.example/chat");
        let verifier = AutoVerifier {
            signer: test_signer(),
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

    #[test]
    fn file_signer_persists_key_and_rejects_changed_bytes() {
        let directory = std::env::temp_dir().join(format!("soma-approval-key-{}", Uuid::new_v4()));
        let signer = FileApprovalSigner::open(&directory).unwrap();
        let evidence = signer.sign(b"approval").unwrap();
        let reopened = FileApprovalSigner::open(&directory).unwrap();
        assert!(reopened.verify(b"approval", &evidence));
        assert!(!reopened.verify(b"changed", &evidence));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(directory.join(APPROVAL_KEY_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&directory);
    }
}
