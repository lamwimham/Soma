use agent_core::credentials::{
    CredentialError, CredentialProxy, CredentialReference, CredentialResponse,
};
use agent_core::security::grants::{GrantId, GrantStore};
use agent_core::security::policy::PolicyEvaluation;
use agent_core::security::PreparedAction;

/// 应用层只协调授权请求，不接收、读取或返回凭证材料。
pub async fn execute_credentialed_action(
    proxy: &dyn CredentialProxy,
    grants: &dyn GrantStore,
    grant: GrantId,
    action: &PreparedAction,
    policy: &PolicyEvaluation,
    credential: &CredentialReference,
) -> Result<CredentialResponse, CredentialError> {
    proxy
        .execute_authorized(grants, grant, action, policy, credential)
        .await
}
