//! 桌面组合根：配置本地目录、开发策略、模型适配器与审批模式。

use std::sync::{Arc, Mutex};

use agent_app::agent::Cancellation;
use agent_app::catalog::Translator;
use agent_app::skill::SkillRoot;
use agent_core::conversation::ConversationScope;
use agent_core::credentials::CredentialSecret;
use agent_core::identity::{AgentDid, ConversationId, DeviceId, UserId};
use agent_core::security::HttpsEndpoint;
use agent_core::skill::SkillScope;
use agent_host::{DesktopHost, HostConfig, ModelSetup};
use agent_infra::credentials::ReqwestCredentialTransport;

use crate::approval::{
    platform_confirmation, ApprovalMode, KeychainApprovalSigner, PlatformApprover,
};
use crate::credential_store::KeyringCredentialStore;
use chrono::{DateTime, Utc};
use tauri::Manager;
use uuid::Uuid;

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
    let owner = UserId::from(Uuid::from_u128(1));
    let device_id = DeviceId::from(Uuid::from_u128(2));

    // 配置化模型：宿主组合根负责引用派生、密钥登记与策略文档；这里只读环境变量并构造平台适配器。
    let endpoint_value = std::env::var("SOMA_MODEL_ENDPOINT")
        .ok()
        .filter(|value| !value.trim().is_empty());
    let api_key = std::env::var("SOMA_MODEL_API_KEY")
        .ok()
        .filter(|value| !value.trim().is_empty());
    let store = Arc::new(KeyringCredentialStore::new("com.soma.agent.model"));
    let model_setup = match endpoint_value {
        Some(endpoint) => {
            let destination = HttpsEndpoint::try_from(endpoint.as_str())?;
            let provider_id =
                std::env::var("SOMA_MODEL_PROVIDER").unwrap_or_else(|_| "deepseek".to_owned());
            let model_name =
                std::env::var("SOMA_MODEL_NAME").unwrap_or_else(|_| "deepseek-chat".to_owned());
            let api_key = match api_key {
                Some(api_key) => Some(CredentialSecret::new(api_key.into_bytes())?),
                None => None,
            };
            ModelSetup::Configured {
                provider_id,
                model_name,
                destination,
                api_key,
                catalog: Arc::clone(&store) as Arc<dyn agent_core::credentials::CredentialCatalog>,
                secrets: store as Arc<dyn agent_infra::credentials::CredentialSecretStore>,
                transport: Arc::new(ReqwestCredentialTransport::new()?),
            }
        }
        None => ModelSetup::Development,
    };
    let assembly = agent_host::assemble_model(model_setup, owner, &agent_did, Arc::clone(&clock))?;
    let provider = assembly.provider;
    let model_credential = assembly.credential;
    let model_destination = assembly.destination;
    let policy_document = assembly.policy_document;
    if assembly.fell_back_to_development {
        eprintln!(
            "SOMA_MODEL_ENDPOINT is set but no API key is available; \
                     set SOMA_MODEL_API_KEY once to provision the keyring; using the development provider."
        );
    } else if model_credential.is_some() {
        eprintln!(
            "Soma desktop is using the configured model provider at {} \
                     (credential in the system keyring).",
            model_destination.as_str()
        );
    } else {
        eprintln!(
            "Soma desktop is using the development echo provider; set \
                     SOMA_MODEL_ENDPOINT and SOMA_MODEL_API_KEY for a configured provider."
        );
    }
    let approval_mode = ApprovalMode::from_env().unwrap_or_else(|error| {
        eprintln!("{error}; falling back to prompt approval.");
        ApprovalMode::Prompt
    });
    if matches!(approval_mode, ApprovalMode::Auto) {
        eprintln!(
            "SOMA_APPROVAL_MODE=auto auto-approves L2 actions; development only, never ship it."
        );
    }
    let confirmation =
        platform_confirmation(Translator::default().translate("approval.prompt", &[]));
    let signer = Arc::new(KeychainApprovalSigner::open()?);
    let approver = Arc::new(PlatformApprover::new(
        approval_mode,
        confirmation,
        signer,
        Arc::clone(&clock),
    ));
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
        policy_document,
        model_destination,
        instructions: agent_host::DEFAULT_INSTRUCTIONS.to_owned(),
        loop_config: Default::default(),
        approver,
        model_credential,
        wasm_tools: Vec::new(),
        http_transport: Some(std::sync::Arc::new(
            agent_host::ReqwestHttpTransport::new()?,
        )),
        mcp: Default::default(),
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
