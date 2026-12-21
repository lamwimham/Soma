//! 桌面组合根：配置本地目录、开发策略、开发模型适配器与开发审批端口。

use std::sync::{Arc, Mutex};

use agent_app::agent::Cancellation;
use agent_app::catalog::Translator;
use agent_app::security::ApprovalService;
use agent_app::skill::SkillRoot;
use agent_core::conversation::ConversationScope;
use agent_core::credentials::{
    CredentialProviderId, CredentialReference, CredentialScope, CredentialSecret,
};
use agent_core::identity::{AgentDid, ConversationId, DeviceId, UserId};
use agent_core::model::{
    ModelContext, ModelProvider, ModelProviderError, ModelRequest, ModelResponse, ModelRole,
    ModelStopReason,
};
use agent_core::security::approval::{
    ApprovalChallenge, ApprovalError, ApprovalVerifier, VerificationFailure, VerifiedApproval,
};
use agent_core::security::policy::PolicyEvaluation;
use agent_core::security::{ActionId, HttpsEndpoint, PreparedAction};
use agent_core::skill::SkillScope;
use agent_host::{ActionApprover, DesktopHost, HostConfig, ModelCredential};
use agent_infra::credentials::{HostCredentialBoundary, ReqwestCredentialTransport};

use crate::credential_store::KeyringCredentialStore;
use chrono::{DateTime, TimeDelta, Utc};
use tauri::Manager;
use uuid::Uuid;

const DEV_POLICY: &str = include_str!("../dev-policy.json");
const DEV_PROVIDER_DESTINATION: &str = "https://provider.example/chat";

/// 前端命令共享的宿主状态。
pub struct AppState {
    pub host: Arc<DesktopHost>,
    pub conversation: ConversationScope,
    pub translator: Translator,
    pub active: Mutex<Option<Cancellation>>,
}

impl AppState {
    pub fn scope(&self) -> ConversationScope {
        self.conversation.clone()
    }
}

pub fn init(app: &tauri::AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let data_directory = app.path().app_data_dir()?;
    let user_skills = data_directory.join("skills").join("user");
    let project_skills = data_directory.join("skills").join("project");
    std::fs::create_dir_all(&user_skills)?;
    std::fs::create_dir_all(&project_skills)?;

    let agent_did = AgentDid::try_from("did:web:local.soma".to_owned())?;
    let clock: Arc<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync> = Arc::new(|| Some(Utc::now()));
    let clock_for_approver = Arc::clone(&clock);
    let owner = UserId::from(Uuid::from_u128(1));
    let device_id = DeviceId::from(Uuid::from_u128(2));

    // 配置化模型：设置 SOMA_MODEL_ENDPOINT 后，秘密放系统钥匙串；首次可用
    // SOMA_MODEL_API_KEY 写入，之后可只保留端点配置。没有端点时使用本地回显 provider。
    let endpoint_value = std::env::var("SOMA_MODEL_ENDPOINT")
        .ok()
        .filter(|value| !value.trim().is_empty());
    let api_key = std::env::var("SOMA_MODEL_API_KEY")
        .ok()
        .filter(|value| !value.trim().is_empty());
    let (provider, model_credential, model_destination, policy_document) = match endpoint_value {
        Some(endpoint) => {
            let destination = HttpsEndpoint::try_from(endpoint.as_str())?;
            let provider_id =
                std::env::var("SOMA_MODEL_PROVIDER").unwrap_or_else(|_| "deepseek".to_owned());
            let model_name =
                std::env::var("SOMA_MODEL_NAME").unwrap_or_else(|_| "deepseek-chat".to_owned());
            let now = Utc::now();
            let scope = CredentialScope::new(
                owner,
                agent_did.clone(),
                ActionId::try_from("model.invoke".to_owned())?,
                CredentialProviderId::try_from(provider_id.clone())?,
                destination.clone(),
                now - TimeDelta::minutes(1),
                now + TimeDelta::days(365),
            )?;
            // 稳定 ID：同一提供方与端点复用同一个钥匙串条目。
            let credential_id = Uuid::new_v5(
                &Uuid::NAMESPACE_URL,
                format!("{provider_id}|{}", destination.as_str()).as_bytes(),
            );
            let reference = CredentialReference::from_parts(credential_id, scope);
            let store = Arc::new(KeyringCredentialStore::new("com.soma.agent.model"));
            store.register(&reference)?;
            let provisioned = if let Some(api_key) = api_key {
                store.store(&reference, &CredentialSecret::new(api_key.into_bytes())?)?;
                true
            } else {
                false
            };
            let available = || provisioned || store.load(&reference).is_ok();
            if available() {
                let policy_document =
                    DEV_POLICY.replace(DEV_PROVIDER_DESTINATION, destination.as_str());
                let proxy = Arc::new(HostCredentialBoundary::new(
                    Arc::clone(&store) as Arc<dyn agent_core::credentials::CredentialCatalog>,
                    store as Arc<dyn agent_infra::credentials::CredentialSecretStore>,
                    Arc::new(ReqwestCredentialTransport::new()?),
                    Arc::clone(&clock),
                ));
                eprintln!(
                    "Soma desktop is using the configured model provider at {} \
                             (credential in the system keyring).",
                    destination.as_str()
                );
                (
                    None,
                    Some(ModelCredential {
                        reference,
                        proxy,
                        model_name,
                    }),
                    destination,
                    policy_document,
                )
            } else {
                eprintln!(
                    "SOMA_MODEL_ENDPOINT is set but no API key is available; \
                             set SOMA_MODEL_API_KEY once to provision the keyring."
                );
                (
                    Some(Arc::new(DevProvider) as Arc<dyn ModelProvider>),
                    None,
                    HttpsEndpoint::try_from(DEV_PROVIDER_DESTINATION)?,
                    DEV_POLICY.to_owned(),
                )
            }
        }
        None => {
            eprintln!(
                "Soma desktop is using the development echo provider; set \
                     SOMA_MODEL_ENDPOINT and SOMA_MODEL_API_KEY for a configured provider."
            );
            (
                Some(Arc::new(DevProvider) as Arc<dyn ModelProvider>),
                None,
                HttpsEndpoint::try_from(DEV_PROVIDER_DESTINATION)?,
                DEV_POLICY.to_owned(),
            )
        }
    };
    let config = HostConfig {
        agent_did: agent_did.clone(),
        owner,
        device_id,
        conversation_database: data_directory.join("conversation.sqlite"),
        audit_database: data_directory.join("audit.sqlite"),
        grant_database: data_directory.join("grants.sqlite"),
        skill_roots: vec![
            SkillRoot {
                scope: SkillScope::User,
                directory: user_skills,
            },
            SkillRoot {
                scope: SkillScope::Project,
                directory: project_skills,
            },
        ],
        policy_document: Some(policy_document),
        model_destination,
        instructions:
            "You are Soma, a local-first personal agent. Be concise and cite what you use."
                .to_owned(),
        loop_config: Default::default(),
        approver: Arc::new(DevApprover {
            clock: clock_for_approver,
        }),
        model_credential,
    };
    let host = DesktopHost::open(config, provider, clock)?;
    app.manage(AppState {
        host: Arc::new(host),
        conversation: ConversationScope {
            agent_did,
            conversation_id: ConversationId::from(Uuid::from_u128(
                0x5f3a_0000_0000_0000_0000_0000_0000_0001,
            )),
        },
        translator: Translator::default(),
        active: Mutex::new(None),
    });
    Ok(())
}

/// M2 本地占位模型适配器：回显最后一条用户消息，不访问网络。
struct DevProvider;

#[async_trait::async_trait]
impl ModelProvider for DevProvider {
    async fn generate(
        &self,
        _context: &ModelContext,
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelProviderError> {
        let text = request
            .messages
            .iter()
            .rev()
            .find(|message| message.role == ModelRole::User)
            .map(|message| message.text.clone())
            .unwrap_or_default();
        Ok(ModelResponse {
            text: format!("Development provider reply: {text}"),
            tool_calls: Vec::new(),
            stop_reason: ModelStopReason::EndTurn,
        })
    }

    fn supports_tool_calls(&self) -> bool {
        true
    }
}

/// 开发审批端口：用本地 fake verifier 自动批准，仅用于本机联调。
struct DevApprover {
    clock: Arc<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync>,
}

struct DevVerifier;

#[async_trait::async_trait]
impl ApprovalVerifier for DevVerifier {
    async fn verify(
        &self,
        challenge: &ApprovalChallenge<'_>,
        evidence: &[u8],
    ) -> Result<Uuid, VerificationFailure> {
        if challenge.signing_bytes().ok().as_deref() != Some(evidence) {
            return Err(VerificationFailure::InvalidEvidence);
        }
        Ok(Uuid::now_v7())
    }
}

#[async_trait::async_trait]
impl ActionApprover for DevApprover {
    async fn verify(
        &self,
        action: &PreparedAction,
        evaluation: &PolicyEvaluation,
        lifetime: TimeDelta,
        _max_uses: u8,
    ) -> Result<VerifiedApproval, ApprovalError> {
        let clock = Arc::clone(&self.clock);
        let service = ApprovalService::new(DevVerifier, move || clock());
        let challenge = service.start(action, evaluation, lifetime)?;
        let evidence = challenge.signing_bytes()?;
        service
            .verify(challenge, action, evaluation, &evidence)
            .await
    }
}
