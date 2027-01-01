use std::num::NonZeroU64;

use agent_plugin_sdk::manifest::{PluginCapability, PluginManifest, PluginRuntime};
use serde::{Deserialize, Serialize};

use super::{
    valid_reference, ActionBinding, ActionDestination, ActionFacts, ActionId, ActionPlugin,
    DataScope, HttpsEndpoint, PolicyDecision, PolicyReason, PreparedAction,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    L1,
    L2,
    L3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubjectTrust {
    Verified,
    Unverified,
}

/// 宿主验证制品并从同一制品获得清单。清单声明本身不能授权。
pub struct VerifiedPlugin<'a> {
    pub artifact: &'a ActionPlugin,
    pub manifest: &'a PluginManifest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PolicyConstraints {
    pub max_data_scope: DataScope,
    pub plugin_capability: Option<PluginCapability>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PolicyEvaluation {
    binding: ActionBinding,
    decision: PolicyDecision,
    reason: PolicyReason,
    risk: Option<RiskLevel>,
    policy_revision: Option<NonZeroU64>,
    constraints: Option<PolicyConstraints>,
}

impl PolicyEvaluation {
    pub fn binding(&self) -> &ActionBinding {
        &self.binding
    }

    pub fn decision(&self) -> PolicyDecision {
        self.decision
    }

    pub fn reason(&self) -> PolicyReason {
        self.reason
    }

    pub fn risk(&self) -> Option<RiskLevel> {
        self.risk
    }

    pub fn policy_revision(&self) -> Option<NonZeroU64> {
        self.policy_revision
    }

    pub fn constraints(&self) -> Option<&PolicyConstraints> {
        self.constraints.as_ref()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyDocument {
    schema_version: u8,
    revision: NonZeroU64,
    #[serde(default)]
    deny_actions: Vec<ActionId>,
    rules: Vec<RuleDocument>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleDocument {
    action_id: ActionId,
    destination: Option<String>,
    resource: Option<String>,
    max_data_scope: DataScope,
    plugin: Option<PluginDocument>,
    risk_floor: Option<RiskLevel>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PluginDocument {
    identity: String,
    artifact_sha256: String,
}

struct Rule {
    action_id: ActionId,
    destination: ActionDestination,
    resource: Option<String>,
    max_data_scope: DataScope,
    plugin: Option<ActionPlugin>,
    risk_floor: Option<RiskLevel>,
}

enum ActionClass {
    Local,
    Script,
    Hook,
    Model,
    WasmRead,
    WasmOutbound,
    Mcp,
    UserOperated,
}

impl ActionClass {
    fn for_id(action_id: &ActionId) -> Option<Self> {
        Some(match action_id.as_str() {
            "conversation.open"
            | "conversation.list"
            | "conversation.save"
            | "memory.read"
            | "memory.write"
            | "trip.read"
            | "trip.write"
            | "session.read"
            | "skill.load"
            | "workspace.write"
            | "workspace.list"
            | "workspace.list_scripts"
            | "workspace.read"
            | "workspace.glob"
            | "workspace.grep"
            | "question.ask" => Self::Local,
            "workspace.script" | "terminal.open" | "terminal.input" | "terminal.close" => {
                Self::Script
            }
            "hook.run" => Self::Hook,
            "model.invoke" => Self::Model,
            "wasm.memory_read" => Self::WasmRead,
            "wasm.network_outbound" => Self::WasmOutbound,
            "mcp.invoke" | "mcp.read" => Self::Mcp,
            "credential.add"
            | "credential.replace"
            | "payment.transfer"
            | "agreement.sign"
            | "secret.disclose"
            | "process.spawn"
            | "records.delete_critical" => Self::UserOperated,
            _ => return None,
        })
    }

    fn risk(&self) -> RiskLevel {
        match self {
            Self::Local | Self::WasmRead => RiskLevel::L1,
            Self::Script | Self::Hook | Self::Model | Self::WasmOutbound | Self::Mcp => {
                RiskLevel::L2
            }
            Self::UserOperated => RiskLevel::L3,
        }
    }

    fn accepts_destination(&self, destination: &ActionDestination) -> bool {
        matches!(
            (self, destination),
            (Self::Local | Self::Script | Self::WasmRead, ActionDestination::Local)
                // hook.run 的 command 处理器走本地，http 处理器绑定声明的 HTTPS 端点。
                | (Self::Hook, ActionDestination::Local | ActionDestination::Https(_))
                | (Self::Model | Self::WasmOutbound, ActionDestination::Https(_))
                // stdio MCP servers run locally; HTTP MCP servers stay bound to their HTTPS endpoint.
                | (Self::Mcp, ActionDestination::Https(_) | ActionDestination::Local)
        )
    }

    fn plugin_capability(&self) -> Option<PluginCapability> {
        match self {
            Self::WasmRead => Some(PluginCapability::MemoryRead),
            Self::WasmOutbound => Some(PluginCapability::NetworkOutbound),
            _ => None,
        }
    }
}

impl TryFrom<RuleDocument> for Rule {
    type Error = ();

    fn try_from(document: RuleDocument) -> Result<Self, Self::Error> {
        let class = ActionClass::for_id(&document.action_id).ok_or(())?;
        let destination = match document.destination.as_deref() {
            Some(endpoint) => {
                ActionDestination::Https(HttpsEndpoint::try_from(endpoint).map_err(|_| ())?)
            }
            None => ActionDestination::Local,
        };
        if !class.accepts_destination(&destination)
            || class.plugin_capability().is_some() != document.plugin.is_some()
            || document
                .resource
                .as_deref()
                .is_some_and(|resource| !valid_reference(resource))
            || matches!(class, ActionClass::Mcp) && document.resource.is_none()
        {
            return Err(());
        }
        let plugin = document
            .plugin
            .map(|plugin| ActionPlugin::new(plugin.identity, &plugin.artifact_sha256))
            .transpose()
            .map_err(|_| ())?;
        Ok(Self {
            action_id: document.action_id,
            destination,
            resource: document.resource,
            max_data_scope: document.max_data_scope,
            plugin,
            risk_floor: document.risk_floor,
        })
    }
}

struct LoadedPolicy {
    revision: NonZeroU64,
    deny_actions: Vec<ActionId>,
    rules: Vec<Rule>,
}

impl LoadedPolicy {
    fn from_json(json: &str) -> Result<Self, ()> {
        let document: PolicyDocument = serde_json::from_str(json).map_err(|_| ())?;
        if document.schema_version != 1
            || document
                .deny_actions
                .iter()
                .any(|id| ActionClass::for_id(id).is_none())
        {
            return Err(());
        }
        let rules = document
            .rules
            .into_iter()
            .map(Rule::try_from)
            .collect::<Result<_, _>>()?;
        Ok(Self {
            revision: document.revision,
            deny_actions: document.deny_actions,
            rules,
        })
    }

    fn constraints(
        &self,
        facts: &ActionFacts,
        capability: Option<PluginCapability>,
        risk: RiskLevel,
    ) -> Result<(RiskLevel, PolicyConstraints), PolicyReason> {
        let mut reason = PolicyReason::ActionNotAllowed;
        let mut matched_risk = risk;
        let mut data_limit: Option<DataScope> = None;
        for rule in self
            .rules
            .iter()
            .filter(|rule| rule.action_id == facts.action_id)
        {
            if rule
                .resource
                .as_deref()
                .is_some_and(|resource| resource != facts.target.resource.reference())
            {
                continue;
            }
            if rule.destination != facts.target.destination {
                if reason == PolicyReason::ActionNotAllowed {
                    reason = PolicyReason::DestinationNotAllowed;
                }
                continue;
            }
            if rule.plugin != facts.target.plugin {
                reason = PolicyReason::PluginNotAllowed;
                continue;
            }
            // 先合并同一目标的规则，再检查数据范围，避免宽泛规则绕过较窄的限制。
            matched_risk = matched_risk.max(rule.risk_floor.unwrap_or(risk));
            data_limit = Some(
                data_limit.map_or(rule.max_data_scope, |limit| limit.min(rule.max_data_scope)),
            );
        }
        let limit = data_limit.ok_or(reason)?;
        if facts.target.data_scope > limit {
            return Err(PolicyReason::DataScopeNotAllowed);
        }
        Ok((
            matched_risk,
            PolicyConstraints {
                max_data_scope: limit,
                plugin_capability: capability,
            },
        ))
    }
}

pub struct LocalPolicy(Result<LoadedPolicy, PolicyReason>);

impl LocalPolicy {
    pub fn load(document: Option<&str>) -> Self {
        Self(
            document
                .ok_or(PolicyReason::PolicyUnavailable)
                .and_then(|json| {
                    LoadedPolicy::from_json(json).map_err(|()| PolicyReason::InvalidPolicy)
                }),
        )
    }

    pub fn revision(&self) -> Option<NonZeroU64> {
        self.0.as_ref().ok().map(|policy| policy.revision)
    }

    pub fn evaluate(
        &self,
        action: &PreparedAction,
        trust: SubjectTrust,
        plugin: Option<VerifiedPlugin<'_>>,
    ) -> PolicyEvaluation {
        let facts = action.facts();
        let class = ActionClass::for_id(&facts.action_id);
        let mut evaluation = PolicyEvaluation {
            binding: action.binding().clone(),
            decision: PolicyDecision::Deny,
            reason: PolicyReason::UnknownAction,
            risk: class.as_ref().map(ActionClass::risk),
            policy_revision: self.revision(),
            constraints: None,
        };
        match self.evaluate_constraints(facts, trust, plugin, class) {
            Ok((risk, constraints)) => {
                evaluation.risk = Some(risk);
                (evaluation.decision, evaluation.reason) = match risk {
                    RiskLevel::L1 => (PolicyDecision::Allow, PolicyReason::AllowedByPolicy),
                    RiskLevel::L2 => (
                        PolicyDecision::RequireApproval,
                        PolicyReason::ApprovalRequiredByPolicy,
                    ),
                    RiskLevel::L3 => (PolicyDecision::Deny, PolicyReason::UserOperationRequired),
                };
                if risk != RiskLevel::L3 {
                    evaluation.constraints = Some(constraints);
                }
            }
            Err(reason) => evaluation.reason = reason,
        }
        evaluation
    }

    fn evaluate_constraints(
        &self,
        facts: &ActionFacts,
        trust: SubjectTrust,
        plugin: Option<VerifiedPlugin<'_>>,
        class: Option<ActionClass>,
    ) -> Result<(RiskLevel, PolicyConstraints), PolicyReason> {
        let policy = self.0.as_ref().map_err(|reason| *reason)?;
        let class = class.ok_or(PolicyReason::UnknownAction)?;
        let risk = class.risk();
        if risk == RiskLevel::L3 {
            return Err(PolicyReason::UserOperationRequired);
        }
        if policy.deny_actions.contains(&facts.action_id) {
            return Err(PolicyReason::ExplicitDeny);
        }
        if facts.policy_revision != policy.revision {
            return Err(PolicyReason::PolicyRevisionMismatch);
        }
        if trust != SubjectTrust::Verified {
            return Err(PolicyReason::UntrustedSubject);
        }
        if facts.context.agent_did != facts.target.resource.agent_did {
            return Err(PolicyReason::CrossAgentResource);
        }
        if !class.accepts_destination(&facts.target.destination) {
            return Err(PolicyReason::DestinationNotAllowed);
        }
        let capability = class.plugin_capability();
        match (&capability, &facts.target.plugin, plugin) {
            (None, None, None) => (),
            (Some(required), Some(expected), Some(verified))
                if expected == verified.artifact
                    && expected.identity() == verified.manifest.id
                    && matches!(verified.manifest.runtime, PluginRuntime::Wasm { .. })
                    && verified.manifest.capabilities.contains(required) => {}
            _ => return Err(PolicyReason::PluginNotAllowed),
        }
        policy.constraints(facts, capability, risk)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PolicyBuildError {
    #[error("desktop policy composition is invalid")]
    Invalid,
}

/// 运行时桌面策略基线版本；任何基线内容变更都必须递增，组合新规则时由 builder 继续递增。
pub const DESKTOP_POLICY_BASE_REVISION: u64 = 13;
/// 开发回显 provider 的默认目的地，供策略基线使用。
pub const DESKTOP_DEV_MODEL_DESTINATION: &str = "https://provider.example/chat";

const DESKTOP_BASE_ACTIONS: &[&str] = &[
    "conversation.open",
    "conversation.list",
    "conversation.save",
    "memory.read",
    "memory.write",
    "trip.read",
    "trip.write",
    "session.read",
    "skill.load",
    "workspace.write",
    "workspace.list",
    "workspace.read",
    "workspace.glob",
    "workspace.grep",
    "workspace.list_scripts",
    "question.ask",
    "workspace.script",
    "terminal.open",
    "terminal.input",
    "terminal.close",
    "hook.run",
];

/// MCP 服务器追加到策略时只暴露最小信息，避免策略层依赖具体配置适配器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpPolicyRule {
    pub server_id: String,
    pub endpoint: Option<String>,
}

/// 从 `ActionClass` 目录生成桌面策略，并对模型目的地/MCP 规则等组合变化递增 revision。
#[derive(Debug, Clone)]
pub struct DesktopPolicyBuilder {
    rules: Vec<serde_json::Value>,
    revision: u64,
}

impl DesktopPolicyBuilder {
    pub fn base() -> Self {
        let mut rules = Vec::new();
        for action_id in DESKTOP_BASE_ACTIONS {
            // 固定基线必须与 ActionClass 目录一致；新增动作未登记时尽早暴露而不是静默漏配。
            assert!(
                ActionClass::for_id(
                    &ActionId::try_from((*action_id).to_owned()).expect("action id")
                )
                .is_some(),
                "desktop baseline action is missing from ActionClass: {action_id}"
            );
            rules.push(serde_json::json!({
                "action_id": action_id,
                "max_data_scope": "agent_private",
            }));
        }
        rules.push(serde_json::json!({
            "action_id": "model.invoke",
            "destination": DESKTOP_DEV_MODEL_DESTINATION,
            "max_data_scope": "agent_private",
        }));
        Self {
            rules,
            revision: DESKTOP_POLICY_BASE_REVISION,
        }
    }

    pub fn with_model_destination(
        mut self,
        destination: &HttpsEndpoint,
    ) -> Result<Self, PolicyBuildError> {
        let mut changed = false;
        let mut found = false;
        for rule in &mut self.rules {
            if rule.get("action_id").and_then(serde_json::Value::as_str) == Some("model.invoke") {
                found = true;
                if rule.get("destination").and_then(serde_json::Value::as_str)
                    != Some(destination.as_str())
                {
                    rule["destination"] =
                        serde_json::Value::String(destination.as_str().to_owned());
                    changed = true;
                }
            }
        }
        if !found {
            self.rules.push(serde_json::json!({
                "action_id": "model.invoke",
                "destination": destination.as_str(),
                "max_data_scope": "agent_private",
            }));
            changed = true;
        }
        if changed {
            self.revision = self
                .revision
                .checked_add(1)
                .ok_or(PolicyBuildError::Invalid)?;
        }
        Ok(self)
    }

    pub fn with_mcp_servers(mut self, servers: &[McpPolicyRule]) -> Result<Self, PolicyBuildError> {
        let mut changed = false;
        for server in servers {
            for rule in mcp_rules_for(server)? {
                if !self.rules.iter().any(|existing| existing == &rule) {
                    self.rules.push(rule);
                    changed = true;
                }
            }
        }
        if changed {
            self.revision = self
                .revision
                .checked_add(1)
                .ok_or(PolicyBuildError::Invalid)?;
        }
        Ok(self)
    }

    pub fn into_json(self) -> Result<String, PolicyBuildError> {
        let document = serde_json::json!({
            "schema_version": 1,
            "revision": self.revision,
            "rules": self.rules,
        });
        let encoded = serde_json::to_string(&document).map_err(|_| PolicyBuildError::Invalid)?;
        LoadedPolicy::from_json(&encoded).map_err(|_| PolicyBuildError::Invalid)?;
        Ok(encoded)
    }
}

fn mcp_rules_for(server: &McpPolicyRule) -> Result<Vec<serde_json::Value>, PolicyBuildError> {
    let resource = format!("mcp/{}", server.server_id);
    if server.server_id.trim().is_empty() || !valid_reference(&resource) {
        return Err(PolicyBuildError::Invalid);
    }
    let destination = match server.endpoint.as_deref() {
        Some(endpoint) => Some(
            HttpsEndpoint::try_from(endpoint)
                .map_err(|_| PolicyBuildError::Invalid)?
                .as_str()
                .to_owned(),
        ),
        None => None,
    };
    let mut rules = Vec::with_capacity(2);
    for action_id in ["mcp.invoke", "mcp.read"] {
        let mut rule = serde_json::json!({
            "action_id": action_id,
            "resource": resource,
            "max_data_scope": "agent_private",
        });
        if let Some(destination) = &destination {
            rule["destination"] = serde_json::Value::String(destination.clone());
        }
        rules.push(rule);
    }
    Ok(rules)
}

/// 为现有策略文档追加 MCP 最小规则；内容变化时递增 revision 并重新验证策略。
pub fn add_mcp_policy_rules(
    document: &str,
    servers: &[McpPolicyRule],
) -> Result<String, PolicyBuildError> {
    let mut value: serde_json::Value =
        serde_json::from_str(document).map_err(|_| PolicyBuildError::Invalid)?;
    let revision = value
        .get("revision")
        .and_then(serde_json::Value::as_u64)
        .filter(|revision| *revision > 0)
        .ok_or(PolicyBuildError::Invalid)?;
    let rules = value
        .get_mut("rules")
        .and_then(serde_json::Value::as_array_mut)
        .ok_or(PolicyBuildError::Invalid)?;
    let mut changed = false;
    for server in servers {
        for rule in mcp_rules_for(server)? {
            if !rules.iter().any(|existing| existing == &rule) {
                rules.push(rule);
                changed = true;
            }
        }
    }
    if changed {
        let next = revision.checked_add(1).ok_or(PolicyBuildError::Invalid)?;
        value["revision"] = serde_json::Value::from(next);
    }
    let encoded = serde_json::to_string(&value).map_err(|_| PolicyBuildError::Invalid)?;
    LoadedPolicy::from_json(&encoded).map_err(|_| PolicyBuildError::Invalid)?;
    Ok(encoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_policy_builder_tracks_content_revision() {
        let destination = HttpsEndpoint::try_from("https://api.example.test/chat").unwrap();
        let base = DesktopPolicyBuilder::base().into_json().unwrap();
        let base_policy = LocalPolicy::load(Some(&base));
        assert_eq!(
            base_policy.revision().unwrap().get(),
            DESKTOP_POLICY_BASE_REVISION
        );
        let configured = DesktopPolicyBuilder::base()
            .with_model_destination(&destination)
            .unwrap()
            .with_mcp_servers(&[McpPolicyRule {
                server_id: "remote".to_owned(),
                endpoint: Some("https://mcp.example/rpc".to_owned()),
            }])
            .unwrap()
            .into_json()
            .unwrap();
        let configured_policy = LocalPolicy::load(Some(&configured));
        assert_eq!(
            configured_policy.revision().unwrap().get(),
            DESKTOP_POLICY_BASE_REVISION + 2
        );
        let repeated = add_mcp_policy_rules(
            &configured,
            &[McpPolicyRule {
                server_id: "remote".to_owned(),
                endpoint: Some("https://mcp.example/rpc".to_owned()),
            }],
        )
        .unwrap();
        let repeated_policy = LocalPolicy::load(Some(&repeated));
        assert_eq!(
            repeated_policy.revision().unwrap().get(),
            DESKTOP_POLICY_BASE_REVISION + 2
        );
        assert!(add_mcp_policy_rules(
            &configured,
            &[McpPolicyRule {
                server_id: " ".to_owned(),
                endpoint: None
            }]
        )
        .is_err());
    }
}
