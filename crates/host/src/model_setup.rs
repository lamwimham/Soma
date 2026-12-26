//! 宿主模型组合根：解析开发/配置模型、凭据代理与策略文档，避免桌面层重复装配逻辑。
//!
//! 平台细节（本地凭据文件、系统确认弹窗、审批签名）仍留在 `src-tauri`；这里只接收凭据目录、
//! 密钥存储和出站传输的最小组件，并在宿主内完成引用派生、策略目的地替换与回落判定。

use std::sync::Arc;

use agent_core::credentials::{
    CredentialCatalog, CredentialProviderId, CredentialReference, CredentialScope, CredentialSecret,
};
use agent_core::identity::{AgentDid, UserId};
use agent_core::model::{
    ModelContext, ModelProvider, ModelProviderError, ModelRequest, ModelResponse, ModelRole,
    ModelStopReason,
};
use agent_core::security::{ActionId, HttpsEndpoint};
use agent_infra::credentials::{
    CredentialSecretStore, CredentialTransport, HostCredentialBoundary,
};
use chrono::{DateTime, TimeDelta, Utc};
use uuid::Uuid;

use crate::{HostError, ModelCredential};

pub const DEFAULT_INSTRUCTIONS: &str =
    "You are Soma, a local-first personal agent. Be concise and cite what you use.";

const DEV_POLICY: &str = include_str!("dev-policy.json");
const DEV_PROVIDER_DESTINATION: &str = "https://provider.example/chat";

/// 宿主可用的模型配置来源。桌面层只负责读取环境变量与构造平台适配器。
pub enum ModelSetup {
    /// 本地回显 provider + 开发策略；不访问网络。
    Development,
    /// 配置化模型：先在凭据目录登记稳定的不透明引用，再按需写入/检查密钥。
    Configured {
        provider_id: String,
        model_name: String,
        destination: HttpsEndpoint,
        api_key: Option<CredentialSecret>,
        catalog: Arc<dyn CredentialCatalog>,
        secrets: Arc<dyn CredentialSecretStore>,
        transport: Arc<dyn CredentialTransport>,
    },
}

/// 组合结果：直接填入 `HostConfig` 的模型/策略字段。
pub struct ModelAssembly {
    pub provider: Option<Arc<dyn ModelProvider>>,
    pub credential: Option<ModelCredential>,
    pub destination: HttpsEndpoint,
    pub policy_document: Option<String>,
    pub fell_back_to_development: bool,
}

impl ModelAssembly {
    fn development(fell_back_to_development: bool) -> Self {
        Self {
            provider: Some(Arc::new(DevelopmentProvider) as Arc<dyn ModelProvider>),
            credential: None,
            destination: HttpsEndpoint::try_from(DEV_PROVIDER_DESTINATION)
                .expect("stable development destination"),
            policy_document: Some(DEV_POLICY.to_owned()),
            fell_back_to_development,
        }
    }
}

/// 装配模型提供方、凭据代理与策略文档。
///
/// 配置化模型只有在密钥已可由平台存储解析（本次写入或此前已持久化）时才启用；否则显式回落
/// 到开发 provider，并通过 `fell_back_to_development` 让调用方记录告警。
pub fn assemble_model(
    setup: ModelSetup,
    owner: UserId,
    agent_did: &AgentDid,
    clock: Arc<dyn Fn() -> Option<DateTime<Utc>> + Send + Sync>,
) -> Result<ModelAssembly, HostError> {
    let ModelSetup::Configured {
        provider_id,
        model_name,
        destination,
        api_key,
        catalog,
        secrets,
        transport,
    } = setup
    else {
        return Ok(ModelAssembly::development(false));
    };
    let now = clock().ok_or(HostError::ClockUnavailable)?;
    let scope = CredentialScope::new(
        owner,
        agent_did.clone(),
        ActionId::try_from("model.invoke".to_owned()).map_err(|_| HostError::InvalidConfig)?,
        CredentialProviderId::try_from(provider_id.clone())
            .map_err(|_| HostError::InvalidConfig)?,
        destination.clone(),
        now - TimeDelta::minutes(1),
        now + TimeDelta::days(365),
    )
    .map_err(|_| HostError::InvalidConfig)?;
    // 稳定 ID：同一提供方与端点复用同一个本地凭据条目。
    let credential_id = Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("{provider_id}|{}", destination.as_str()).as_bytes(),
    );
    let reference = CredentialReference::from_parts(credential_id, scope);
    catalog
        .register(&reference)
        .map_err(|_| HostError::InvalidConfig)?;
    let provisioned = match &api_key {
        Some(secret) => {
            secrets
                .store_secret(&reference, secret)
                .map_err(|_| HostError::InvalidConfig)?;
            true
        }
        None => false,
    };
    if !(provisioned || secrets.load_secret(&reference).is_ok()) {
        return Ok(ModelAssembly::development(true));
    }
    let proxy = Arc::new(HostCredentialBoundary::new(
        catalog,
        secrets,
        transport,
        Arc::clone(&clock),
    ));
    Ok(ModelAssembly {
        provider: None,
        credential: Some(ModelCredential {
            reference,
            proxy,
            model_name,
        }),
        destination: destination.clone(),
        policy_document: Some(DEV_POLICY.replace(DEV_PROVIDER_DESTINATION, destination.as_str())),
        fell_back_to_development: false,
    })
}

/// 开发用回显 provider：回显最后一条用户消息，不访问网络。
struct DevelopmentProvider;

#[async_trait::async_trait]
impl ModelProvider for DevelopmentProvider {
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
