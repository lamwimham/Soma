use agent_core::security::{ActionFacts, ActionPreparationError, ActionProposal, PreparedAction};
use serde_json::Value;

/// 宿主先确定可信路由并校验操作参数，再把同一份参数交给审批和执行。
pub fn prepare_action(
    proposal: ActionProposal,
    trusted_facts: ActionFacts,
    validated_parameters: Value,
) -> Result<PreparedAction, ActionPreparationError> {
    if proposal.action_id != trusted_facts.action_id {
        return Err(ActionPreparationError::RouteMismatch);
    }

    PreparedAction::new(trusted_facts, validated_parameters)
}
