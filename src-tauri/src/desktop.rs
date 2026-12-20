//! 桌面组合根：配置本地目录、开发策略、开发模型适配器与开发审批端口。

use std::sync::{Arc, Mutex};

use agent_app::agent::Cancellation;
use agent_app::catalog::Translator;
use agent_app::security::ApprovalService;
use agent_app::skill::SkillRoot;
use agent_core::conversation::ConversationScope;
use agent_core::identity::{AgentDid, ConversationId, DeviceId, UserId};
use agent_core::model::{
    ModelContext, ModelProvider, ModelProviderError, ModelRequest, ModelResponse, ModelRole,
    ModelStopReason,
};
use agent_core::security::approval::{
    ApprovalChallenge, ApprovalError, ApprovalVerifier, VerificationFailure, VerifiedApproval,
};
use agent_core::security::policy::PolicyEvaluation;
use agent_core::security::{HttpsEndpoint, PreparedAction};
use agent_core::skill::SkillScope;
use agent_host::{ActionApprover, DesktopHost, HostConfig};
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
    let clock: Arc<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync> =
        Arc::new(|| Some(Utc::now()));
    let clock_for_approver = Arc::clone(&clock);
    let config = HostConfig {
        agent_did: agent_did.clone(),
        owner: UserId::from(Uuid::from_u128(1)),
        device_id: DeviceId::from(Uuid::from_u128(2)),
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
        policy_document: Some(DEV_POLICY.to_owned()),
        model_destination: HttpsEndpoint::try_from(DEV_PROVIDER_DESTINATION)?,
        instructions: "You are Soma, a local-first personal agent. Be concise and cite what you use.".to_owned(),
        loop_config: Default::default(),
        approver: Arc::new(DevApprover {
            clock: clock_for_approver,
        }),
    };
    let host = DesktopHost::open(config, Arc::new(DevProvider), clock)?;
    eprintln!(
        "Soma desktop is using the development provider and auto-approving approver. \
         Configure real adapters before release."
    );
    app.manage(AppState {
        host: Arc::new(host),
        conversation: ConversationScope {
            agent_did,
            conversation_id: ConversationId::from(Uuid::from_u128(0x5f3a_0000_0000_0000_0000_0000_0000_0001)),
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
