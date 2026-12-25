//! 上下文管理：统一组装 system prompt、对话历史与工具清单，并按确定性预算裁剪。
//!
//! 上下文只决定模型看到什么，不承担授权。工具调用是否允许仍由宿主策略、审批和审计决定。

use agent_core::conversation::{
    ConversationMessage, ConversationScope, ConversationStore, ConversationStoreError, MessageBody,
};
use agent_core::model::{
    ModelMessage, ModelRequest, ModelRole, ModelToolCall, ModelToolDefinition,
};
use agent_core::skill::{SkillMetadata, SkillScope};
use thiserror::Error;

use crate::skill::SkillSource;
use crate::tools::ToolRegistry;

/// 上下文预算。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextConfig {
    pub max_request_bytes: usize,
    pub max_history_messages: u32,
}

/// 一次模型请求的上下文组装结果。
#[derive(Debug)]
pub struct ContextPlan {
    pub request: ModelRequest,
    pub dropped_segments: u32,
}

#[derive(Debug, Error)]
pub enum ContextError {
    #[error(transparent)]
    Store(#[from] ConversationStoreError),
    #[error("context cannot fit the configured byte budget")]
    ContextBudget,
}

/// 每轮模型请求的上下文管理器。
///
/// 生命周期只覆盖一次 turn 内的若干模型轮次；它只读取历史，不写入存储。
pub struct ContextManager<'a> {
    store: &'a dyn ConversationStore,
    skills: &'a dyn SkillSource,
    tools: &'a ToolRegistry,
    config: ContextConfig,
    instructions: &'a str,
}

impl<'a> ContextManager<'a> {
    pub fn new(
        store: &'a dyn ConversationStore,
        skills: &'a dyn SkillSource,
        tools: &'a ToolRegistry,
        config: ContextConfig,
        instructions: &'a str,
    ) -> Self {
        Self {
            store,
            skills,
            tools,
            config,
            instructions,
        }
    }

    /// 读取作用域内最近历史并组装一次模型请求。
    pub async fn plan(
        &self,
        scope: &ConversationScope,
        input_message_id: i64,
        tools_disabled: bool,
    ) -> Result<ContextPlan, ContextError> {
        let mut history = self
            .store
            .history(scope, None, self.config.max_history_messages)
            .await?;
        // 输入消息可能早于历史分页；按 ID 精确定位并前置，保证请求包含本轮用户输入。
        if !history
            .iter()
            .any(|message| message.message_id == input_message_id)
        {
            if let Some(input) = self
                .store
                .history(scope, Some(input_message_id.saturating_add(1)), 1)
                .await?
                .into_iter()
                .next()
            {
                if input.message_id == input_message_id {
                    history.insert(0, input);
                }
            }
        }
        let tools = if tools_disabled {
            Vec::new()
        } else {
            self.tools.definitions()
        };
        build_plan(
            &history,
            input_message_id,
            self.instructions,
            self.skills.summaries(),
            tools,
            self.config.max_request_bytes,
        )
    }
}

struct Group {
    message_id: i64,
    messages: Vec<ModelMessage>,
}

fn build_plan(
    history: &[ConversationMessage],
    input_message_id: i64,
    instructions: &str,
    skills: &[SkillMetadata],
    tools: Vec<ModelToolDefinition>,
    max_bytes: usize,
) -> Result<ContextPlan, ContextError> {
    let mut groups = history
        .iter()
        .map(|message| Group {
            message_id: message.message_id,
            messages: expand_message(message),
        })
        .collect::<Vec<_>>();
    let capability_block = capability_block(&tools);
    let skill_block = skill_summary_block(skills);
    let mut include_skills = true;
    let mut dropped = 0u32;

    loop {
        let request = assemble_request(
            instructions,
            &capability_block,
            include_skills.then_some(skill_block.as_str()),
            &groups,
            &tools,
        );
        let size = serde_json::to_vec(&request)
            .map_err(|_| ContextError::ContextBudget)?
            .len();
        if size <= max_bytes {
            tracing::debug!(
                request_bytes = size,
                dropped_segments = dropped,
                "assembled model request within budget"
            );
            return Ok(ContextPlan {
                request,
                dropped_segments: dropped,
            });
        }
        // 先去掉技能摘要，再按从旧到新的顺序丢弃非保护历史组。
        if include_skills && !skill_block.is_empty() {
            include_skills = false;
            continue;
        }
        let Some(index) = removable_group_index(&groups, input_message_id) else {
            return Err(ContextError::ContextBudget);
        };
        groups.remove(index);
        dropped = dropped.saturating_add(1);
    }
}

fn removable_group_index(groups: &[Group], input_message_id: i64) -> Option<usize> {
    let last = groups.len().checked_sub(1)?;
    (0..groups.len()).find(|index| *index != last && groups[*index].message_id != input_message_id)
}

fn assemble_request(
    instructions: &str,
    capability_block: &str,
    skill_block: Option<&str>,
    groups: &[Group],
    tools: &[ModelToolDefinition],
) -> ModelRequest {
    let system = system_prompt(instructions, capability_block, skill_block);
    let mut messages = Vec::new();
    if !system.is_empty() {
        messages.push(text_message(ModelRole::System, system));
    }
    for group in groups {
        messages.extend(group.messages.iter().cloned());
    }
    ModelRequest {
        messages,
        tools: tools.to_vec(),
    }
}

/// system prompt 按固定顺序拼接：宿主 instructions、当前工具清单、Skill 摘要。
///
/// 工具清单从本轮实际发送的 `ModelRequest.tools` 派生，避免模型仅凭历史对话判断自身能力。
/// 这里只列名称和描述；完整 schema 仍以 `tools` 字段为准。
fn system_prompt(instructions: &str, capability_block: &str, skill_block: Option<&str>) -> String {
    let mut sections = Vec::new();
    if !instructions.trim().is_empty() {
        sections.push(instructions);
    }
    if !capability_block.is_empty() {
        sections.push(capability_block);
    }
    if let Some(block) = skill_block.filter(|block| !block.is_empty()) {
        sections.push(block);
    }
    sections.join("\n\n")
}

/// 当前可用工具清单。Skill 摘要可被预算裁掉，但权威工具清单不随历史裁剪消失。
fn capability_block(tools: &[ModelToolDefinition]) -> String {
    if tools.is_empty() {
        return String::new();
    }
    let mut block = String::from("Available tools for this turn:\n");
    for tool in tools {
        block.push_str(&format!("- {}: {}\n", tool.name, tool.description.trim()));
    }
    block.push_str(
        "This tool list is authoritative for this turn; do not claim capabilities outside it.",
    );
    block
}

/// 历史中的一轮展开为可校验的原子组：assistant 调用后紧跟配对结果。
fn expand_message(message: &ConversationMessage) -> Vec<ModelMessage> {
    match &message.body {
        MessageBody::User(text) => vec![text_message(ModelRole::User, text.clone())],
        MessageBody::Assistant { text, tool_calls } => {
            let mut messages = Vec::with_capacity(1 + tool_calls.len());
            messages.push(ModelMessage {
                role: ModelRole::Assistant,
                text: text.clone().unwrap_or_default(),
                tool_call_id: None,
                tool_calls: tool_calls
                    .iter()
                    .map(|call| ModelToolCall {
                        call_id: call.call_id.clone(),
                        name: call.name.clone(),
                        arguments: call.arguments.clone(),
                    })
                    .collect(),
            });
            for call in tool_calls {
                let text = serde_json::to_string(&call.outcome)
                    .unwrap_or_else(|_| String::from(r#"{"kind":"error","code":"tool_failed"}"#));
                messages.push(ModelMessage {
                    role: ModelRole::Tool,
                    text,
                    tool_call_id: Some(call.call_id.clone()),
                    tool_calls: Vec::new(),
                });
            }
            messages
        }
    }
}

fn text_message(role: ModelRole, text: String) -> ModelMessage {
    ModelMessage {
        role,
        text,
        tool_call_id: None,
        tool_calls: Vec::new(),
    }
}

fn skill_summary_block(skills: &[SkillMetadata]) -> String {
    if skills.is_empty() {
        return String::new();
    }
    let mut block = String::from("Available skills:\n");
    for skill in skills {
        let scope = match skill.scope {
            SkillScope::User => "user",
            SkillScope::Project => "project",
        };
        block.push_str(&format!(
            "- {} ({}): {}\n",
            skill.id.as_str(),
            scope,
            skill.description
        ));
    }
    block
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_core::conversation::{ConversationMessage, MessageBody, ToolCallRecord, ToolOutcome};
    use agent_core::identity::ExecutionId;
    use chrono::DateTime;
    use serde_json::json;
    use uuid::Uuid;

    use crate::agent::AgentLoopConfig;

    fn execution_id() -> ExecutionId {
        Uuid::from_u128(7).into()
    }

    fn message(message_id: i64, body: MessageBody) -> ConversationMessage {
        ConversationMessage {
            message_id,
            execution_id: execution_id(),
            body,
            created_at: DateTime::from_timestamp(1_800_000_000, 0).unwrap(),
        }
    }

    fn user(message_id: i64, text: &str) -> ConversationMessage {
        message(message_id, MessageBody::User(text.to_owned()))
    }

    fn call(call_id: &str, outcome: ToolOutcome) -> ToolCallRecord {
        ToolCallRecord {
            call_id: call_id.to_owned(),
            name: "memory_search".to_owned(),
            arguments: json!({"query": "tea"}),
            outcome,
        }
    }

    fn default_tools() -> Vec<ModelToolDefinition> {
        crate::tools::ToolRegistry::builtin(&AgentLoopConfig::default()).definitions()
    }

    #[test]
    fn governor_keeps_instructions_input_and_tools_when_history_is_dropped() {
        let text = "x".repeat(100);
        let history = vec![
            user(1, &text),
            user(2, &text),
            user(3, &text),
            user(4, &text),
        ];
        let instructions = "Be helpful.";
        let baseline = build_plan(&history, 1, instructions, &[], default_tools(), usize::MAX)
            .expect("unbounded plan");
        let baseline_size = serde_json::to_vec(&baseline.request).unwrap().len();

        let plan = build_plan(
            &history,
            1,
            instructions,
            &[],
            default_tools(),
            baseline_size - 250,
        )
        .expect("plan within budget");
        assert!(plan.dropped_segments >= 1);
        assert_eq!(plan.request.messages[0].role, ModelRole::System);
        assert!(plan.request.messages[0].text.contains(instructions));
        assert!(plan.request.messages[0].text.contains("memory_search"));
        assert!(plan
            .request
            .messages
            .iter()
            .any(|message| { message.role == ModelRole::User && message.text == text }));
        let user_messages = plan
            .request
            .messages
            .iter()
            .filter(|message| message.role == ModelRole::User)
            .count();
        // 输入消息与最后一组始终保留，被丢弃的只会是中间历史。
        assert_eq!(user_messages, 2);
        assert_eq!(plan.request.tools.len(), 2);
        assert!(serde_json::to_vec(&plan.request).unwrap().len() <= baseline_size - 250);
    }

    #[test]
    fn governor_fails_when_base_request_exceeds_budget() {
        let history = vec![user(1, "hi")];
        let result = build_plan(&history, 1, &"x".repeat(1_000), &[], default_tools(), 16);
        assert!(matches!(result, Err(ContextError::ContextBudget)));
    }

    #[test]
    fn governor_pairs_calls_with_results() {
        let first = call(
            "call_1",
            ToolOutcome::Result {
                value: json!({"matches": []}),
            },
        );
        let second = call(
            "call_2",
            ToolOutcome::Error {
                code: "timeout".to_owned(),
            },
        );
        let history = vec![message(
            1,
            MessageBody::Assistant {
                text: Some("Looking that up.".to_owned()),
                tool_calls: vec![first.clone(), second.clone()],
            },
        )];
        let plan = build_plan(&history, 1, "", &[], Vec::new(), usize::MAX).unwrap();
        assert_eq!(plan.request.messages.len(), 3);
        assert_eq!(plan.request.messages[0].role, ModelRole::Assistant);
        assert_eq!(plan.request.messages[0].tool_calls.len(), 2);
        assert_eq!(plan.request.messages[0].tool_calls[0].call_id, "call_1");
        for (index, expected) in [(1, &first), (2, &second)] {
            let tool_message = &plan.request.messages[index];
            assert_eq!(tool_message.role, ModelRole::Tool);
            assert_eq!(
                tool_message.tool_call_id.as_deref(),
                Some(expected.call_id.as_str())
            );
            assert_eq!(
                serde_json::from_str::<ToolOutcome>(&tool_message.text).unwrap(),
                expected.outcome
            );
        }
    }

    #[test]
    fn system_prompt_lists_tools_without_duplicating_schemas() {
        let tools = vec![ModelToolDefinition {
            name: "write_file".to_owned(),
            description: "Create or replace a UTF-8 text file inside the workspace.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {"path": {"type": "string"}}
            }),
        }];
        let history = vec![user(1, "hi")];
        let plan = build_plan(&history, 1, "Be helpful.", &[], tools, usize::MAX).unwrap();
        let system = &plan.request.messages[0].text;

        assert!(system.contains("Be helpful."));
        assert!(system.contains("Available tools for this turn:"));
        assert!(system
            .contains("- write_file: Create or replace a UTF-8 text file inside the workspace."));
        assert!(system.contains("This tool list is authoritative for this turn"));
        // 完整 schema 仍只在 tools 字段里，不重复塞进 system prompt。
        assert!(!system.contains("\"properties\""));
    }

    #[test]
    fn system_prompt_omits_capability_block_when_tools_are_unavailable() {
        let history = vec![user(1, "hi")];
        let plan = build_plan(&history, 1, "Be helpful.", &[], Vec::new(), usize::MAX).unwrap();
        let system = &plan.request.messages[0].text;
        assert_eq!(system, "Be helpful.");
        assert!(plan.request.tools.is_empty());
    }
}
