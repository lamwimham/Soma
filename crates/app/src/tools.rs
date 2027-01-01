//! 内置只读工具的注册、参数校验、执行与输出预算。
//!
//! 工具定义随每次请求发送，不是持久注册表。参数使用手工校验以保持与 JSON schema
//! 完全一致的行为，并避免把未知字段悄悄传给处理器。

use std::any::Any;
use std::fmt;
use std::sync::Arc;

use agent_core::conversation::{ConversationScope, ToolOutcome};
use agent_core::identity::{AgentDid, TaskId};
use agent_core::memory::{
    redact_memory_content, MemoryEmbedder, MemoryId, MemoryItem, MemoryKind, MemoryMatch,
    MemoryProvenance, MemoryQuery, MemoryScopeKind, MemorySensitivity, MemoryStore,
    MemoryStoreError,
};
use agent_core::model::ModelToolDefinition;
use agent_core::security::ActionId;
use agent_core::skill::{SkillId, SkillMetadata, SkillScope};
use agent_core::trip::{TripStore, TripStoreError};
use chrono::{DateTime, Utc};
use serde_json::{json, Map, Value};
use thiserror::Error;
use uuid::Uuid;

use crate::agent::AgentLoopConfig;
use crate::memory::{MemoryDraft, MemoryRetrievalService, MemoryService, MEMORY_QUERY_MAX_BYTES};
use crate::skill::{SkillLoadError, SkillSource};
use crate::trip::{TripService, TripServiceError};

pub(crate) const MEMORY_SEARCH: &str = "memory_search";
pub(crate) const MEMORY_PROPOSE: &str = "memory_propose";
pub(crate) const MEMORY_WRITE: &str = "memory_write";
pub(crate) const MEMORY_GET: &str = "memory_get";
pub(crate) const LOAD_SKILL: &str = "load_skill";

pub const UNKNOWN_TOOL: &str = "unknown_tool";
pub const INVALID_ARGUMENTS: &str = "invalid_arguments";
/// 同一执行内连续相同工具+参数的重复调用超出重试预算或成功后再次调用会被拦截，不再派发。
pub const DUPLICATE_TOOL_CALL: &str = "duplicate_tool_call";
// 重复调用 ID 的批次无法持久化（执行内唯一），循环会在提交前安全停止；该码保留在稳定
// 词汇表中供宿主日志与后续执行时间线使用。
#[allow(dead_code)]
pub(crate) const DUPLICATE_CALL_ID: &str = "duplicate_call_id";
pub const TOOL_CALL_LIMIT: &str = "tool_call_limit";
pub const PERMISSION_DENIED: &str = "permission_denied";
pub const AUTHORIZATION_UNAVAILABLE: &str = "authorization_unavailable";
pub const TIMEOUT: &str = "timeout";
/// 已派发但结果未确认的外部副作用；不得自动重试，需显式核对。
pub const UNKNOWN_OUTCOME: &str = "unknown_outcome";
/// 派发日志不可用：副作用调用未开始执行，可安全重试。
pub const JOURNAL_UNAVAILABLE: &str = "journal_unavailable";
pub const CANCELLED: &str = "cancelled";
pub const NOT_EXECUTED: &str = "not_executed";
pub const OUTPUT_TOO_LARGE: &str = "output_too_large";
/// `PreToolUse` 拦截器拒绝工具调用时的稳定错误码；其他 hook 拒绝码也按同一词汇表透传。
pub const HOOK_DENIED: &str = "hook_denied";
pub const WORKSPACE_UNAVAILABLE: &str = "workspace_unavailable";
/// 回合固定的项目归属或工作区在工具执行前发生变化时的稳定错误码。
pub const WORKSPACE_CHANGED: &str = "workspace_changed";
/// 工作区读取工具的目标不存在、不是 UTF-8 文本或超过读取上限时的稳定错误码。
pub const FILE_NOT_FOUND: &str = "file_not_found";
pub const FILE_NOT_TEXT: &str = "file_not_text";
pub const FILE_TOO_LARGE: &str = "file_too_large";
/// 脚本文件必须位于工作区 `scripts/` 目录内；`write_file` 与 `run_script` 共用该稳定错误码。
pub const SCRIPT_OUTSIDE_SCRIPTS_DIR: &str = "script_outside_scripts_dir";
pub const TOOL_FAILED: &str = "tool_failed";
pub const SKILL_NOT_FOUND: &str = "skill_not_found";
pub const SKILL_AMBIGUOUS: &str = "skill_ambiguous";
pub const SKILL_CHANGED: &str = "skill_changed";
pub const SKILL_TOO_LARGE: &str = "skill_too_large";
pub const SKILL_INVALID: &str = "skill_invalid";
/// 行程工具与 trip 作用域记忆引用的行程不存在或不属于当前 Agent。
pub const TRIP_NOT_FOUND: &str = "trip_not_found";
/// 行程子记录（行程项/预订/任务/旅客/事件）ID 在目标行程内不存在。
pub const TRIP_RECORD_NOT_FOUND: &str = "trip_record_not_found";
/// 已归档行程是只读的，拒绝子记录、事件与记忆写入。
pub const TRIP_ARCHIVED: &str = "trip_archived";
/// 会话回忆引用不存在或不属于当前 Agent。
pub const SESSION_ENTRY_NOT_FOUND: &str = "session_entry_not_found";
/// memory_get 引用的记忆不存在、不属于当前 Agent 或不是 active。
pub const MEMORY_NOT_FOUND: &str = "memory_not_found";

const MAX_SKILL_ID_BYTES: usize = 128;
const MAX_MEMORY_CONTENT_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BuiltinTool {
    MemorySearch,
    MemoryPropose,
    MemoryWrite,
    MemoryGet,
    LoadSkill,
}

/// 注册表错误只暴露稳定原因，不携带 schema 或参数内容。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ToolRegistryError {
    #[error("tool name is invalid")]
    InvalidName,
    #[error("tool resource is invalid")]
    InvalidResource,
    #[error("tool input schema is invalid")]
    InvalidSchema,
    #[error("tool name is already registered")]
    DuplicateName,
}

/// 工具效果分类：只读工具可自动重试/超时；有副作用的工具在结果未知时不得重试。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolEffect {
    ReadOnly,
    SideEffecting,
}

/// 记忆工具的作用域目标：默认全局；trip 作用域必须携带行程 UUID。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryScopeTarget {
    pub kind: MemoryScopeKind,
    pub id: Option<String>,
}

#[derive(Clone)]
struct LocalPayload(Arc<dyn Any + Send + Sync>);

impl fmt::Debug for LocalPayload {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("LocalPayload")
    }
}

impl PartialEq for LocalPayload {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for LocalPayload {}

/// 宿主本地工具的 typed 调用载荷：`prepare` 解析一次，`execute` 直接取回强类型参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalInvocation {
    name: &'static str,
    payload: LocalPayload,
}

impl LocalInvocation {
    pub fn new<T: Any + Send + Sync>(name: &'static str, payload: T) -> Self {
        Self {
            name,
            payload: LocalPayload(Arc::new(payload)),
        }
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn payload<T: Any + Send + Sync>(&self) -> Option<&T> {
        self.payload.0.downcast_ref::<T>()
    }
}

/// 从本地 invocation 取回指定工具、指定类型的载荷；名称或类型不匹配时返回 None。
pub fn local_payload<'a, T: Any + Send + Sync>(
    invocation: &'a Invocation,
    name: &str,
) -> Option<&'a T> {
    match invocation {
        Invocation::Local(local) if local.name() == name => local.payload::<T>(),
        _ => None,
    }
}

/// 工具可执行的输入；内置/本地工具在 `prepare` 阶段完成强类型解析，外部执行器沿用 JSON。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invocation {
    MemorySearch {
        query: String,
        limit: usize,
        scope: Option<MemoryScopeTarget>,
        kind: Option<MemoryKind>,
    },
    MemoryPropose {
        kind: MemoryKind,
        content: String,
        scope: MemoryScopeTarget,
        sensitivity: MemorySensitivity,
    },
    MemoryWrite {
        kind: MemoryKind,
        content: String,
        scope: MemoryScopeTarget,
        sensitivity: MemorySensitivity,
    },
    MemoryGet {
        memory_id: MemoryId,
    },
    LoadSkill {
        id: SkillId,
        scope: Option<SkillScope>,
    },
    /// 宿主本地工具：载荷在 `prepare` 阶段已解析并校验，执行时无需再次解析 JSON。
    Local(LocalInvocation),
    /// 外部执行器校验后的调用；参数保持 JSON，由执行器按自己的 schema 解释。
    External {
        name: String,
        arguments: Value,
    },
}

/// 已知工具名的注册执行器。校验与执行分离，循环在两个阶段之间完成授权。
#[async_trait::async_trait]
pub trait ToolExecutor: Send + Sync {
    fn waits_for_user_input(&self, _outcome: &ToolOutcome) -> bool {
        false
    }

    fn prepare(
        &self,
        arguments: &Value,
        config: &AgentLoopConfig,
    ) -> Result<Invocation, &'static str>;

    async fn execute(
        &self,
        context: &ToolContext<'_>,
        invocation: &Invocation,
        skill: Option<&SkillMetadata>,
    ) -> ToolOutcome;
}

struct BuiltinExecutor {
    tool: BuiltinTool,
}

#[async_trait::async_trait]
impl ToolExecutor for BuiltinExecutor {
    fn prepare(
        &self,
        arguments: &Value,
        config: &AgentLoopConfig,
    ) -> Result<Invocation, &'static str> {
        parse_arguments(self.tool, arguments, config)
    }

    async fn execute(
        &self,
        context: &ToolContext<'_>,
        invocation: &Invocation,
        skill: Option<&SkillMetadata>,
    ) -> ToolOutcome {
        execute(context, invocation, skill).await
    }
}

#[derive(Clone)]
pub(crate) struct RegisteredTool {
    definition: ModelToolDefinition,
    action: ActionId,
    resource: String,
    effect: ToolEffect,
    executor: Arc<dyn ToolExecutor>,
}

impl RegisteredTool {
    pub(crate) fn definition(&self) -> &ModelToolDefinition {
        &self.definition
    }

    pub(crate) fn action(&self) -> &ActionId {
        &self.action
    }

    pub(crate) fn resource(&self) -> &str {
        &self.resource
    }

    pub(crate) fn waits_for_user_input(&self, outcome: &ToolOutcome) -> bool {
        self.executor.waits_for_user_input(outcome)
    }

    pub(crate) fn effect(&self) -> ToolEffect {
        self.effect
    }

    pub(crate) fn prepare(
        &self,
        arguments: &Value,
        config: &AgentLoopConfig,
    ) -> Result<Invocation, &'static str> {
        self.executor.prepare(arguments, config)
    }

    pub(crate) async fn execute(
        &self,
        context: &ToolContext<'_>,
        invocation: &Invocation,
        skill: Option<&SkillMetadata>,
    ) -> ToolOutcome {
        self.executor.execute(context, invocation, skill).await
    }
}

/// 模型可用工具的单一目录。定义顺序是模型可见契约的一部分。
#[derive(Clone)]
pub struct ToolRegistry {
    entries: Vec<RegisteredTool>,
}

impl ToolRegistry {
    /// 内置目录：先记忆检索、候选与写入，后 `load_skill`。
    pub fn builtin(config: &AgentLoopConfig) -> Self {
        let mut registry = Self {
            entries: Vec::new(),
        };
        let memory_write_action =
            ActionId::try_from("memory.write".to_owned()).expect("stable action id");
        registry
            .register(
                memory_definition(config),
                ActionId::try_from("memory.read".to_owned()).expect("stable action id"),
                "memory/query".to_owned(),
                ToolEffect::ReadOnly,
                Arc::new(BuiltinExecutor {
                    tool: BuiltinTool::MemorySearch,
                }),
            )
            .expect("built-in memory_search is valid");
        registry
            .register(
                memory_propose_definition(),
                memory_write_action.clone(),
                "memory/entries".to_owned(),
                ToolEffect::SideEffecting,
                Arc::new(BuiltinExecutor {
                    tool: BuiltinTool::MemoryPropose,
                }),
            )
            .expect("built-in memory_propose is valid");
        registry
            .register(
                memory_write_definition(),
                memory_write_action,
                "memory/entries".to_owned(),
                ToolEffect::SideEffecting,
                Arc::new(BuiltinExecutor {
                    tool: BuiltinTool::MemoryWrite,
                }),
            )
            .expect("built-in memory_write is valid");
        registry
            .register(
                memory_get_definition(),
                ActionId::try_from("memory.read".to_owned()).expect("stable action id"),
                "memory/entry".to_owned(),
                ToolEffect::ReadOnly,
                Arc::new(BuiltinExecutor {
                    tool: BuiltinTool::MemoryGet,
                }),
            )
            .expect("built-in memory_get is valid");
        registry
            .register(
                load_skill_definition(),
                ActionId::try_from("skill.load".to_owned()).expect("stable action id"),
                "skill/catalog".to_owned(),
                ToolEffect::ReadOnly,
                Arc::new(BuiltinExecutor {
                    tool: BuiltinTool::LoadSkill,
                }),
            )
            .expect("built-in load_skill is valid");
        registry
    }

    pub fn register(
        &mut self,
        definition: ModelToolDefinition,
        action: ActionId,
        resource: String,
        effect: ToolEffect,
        executor: Arc<dyn ToolExecutor>,
    ) -> Result<(), ToolRegistryError> {
        validate_name(&definition.name)?;
        validate_schema(&definition.input_schema)?;
        if resource.trim().is_empty() {
            return Err(ToolRegistryError::InvalidResource);
        }
        if self
            .entries
            .iter()
            .any(|entry| entry.definition.name == definition.name)
        {
            return Err(ToolRegistryError::DuplicateName);
        }
        self.entries.push(RegisteredTool {
            definition,
            action,
            resource,
            effect,
            executor,
        });
        Ok(())
    }

    pub(crate) fn definitions(&self) -> Vec<ModelToolDefinition> {
        self.entries
            .iter()
            .map(|entry| entry.definition().clone())
            .collect()
    }

    pub(crate) fn find(&self, name: &str) -> Option<&RegisteredTool> {
        self.entries
            .iter()
            .find(|entry| entry.definition.name == name)
    }

    /// 目录移除入口：MCP 断连或工具被移除时由宿主调用（#38/#39）。
    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.definition.name != name);
        before != self.entries.len()
    }

    /// 替换同名工具的执行器，保留定义、动作、资源、效果与顺序；名称不存在时返回 false。
    pub fn replace_executor(&mut self, name: &str, executor: Arc<dyn ToolExecutor>) -> bool {
        match self
            .entries
            .iter_mut()
            .find(|entry| entry.definition.name == name)
        {
            Some(entry) => {
                entry.executor = executor;
                true
            }
            None => false,
        }
    }
}

/// 名称允许小写字母、数字、下划线，以及最多两段的 `namespace/tool`。
fn validate_name(name: &str) -> Result<(), ToolRegistryError> {
    if name.is_empty() || name.len() > 64 {
        return Err(ToolRegistryError::InvalidName);
    }
    let segments = name.split('/').collect::<Vec<_>>();
    // 最多三段：内置 `namespace/tool`，以及 server 作用域的 `mcp/<server>/<tool>`。
    if segments.len() > 3
        || segments.iter().any(|segment| {
            segment.is_empty()
                || !segment.bytes().all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || byte == b'_'
                        || byte == b'-'
                })
        })
    {
        return Err(ToolRegistryError::InvalidName);
    }
    Ok(())
}

fn validate_schema(schema: &Value) -> Result<(), ToolRegistryError> {
    let object = schema.as_object().ok_or(ToolRegistryError::InvalidSchema)?;
    if object.get("type").and_then(Value::as_str) != Some("object") {
        return Err(ToolRegistryError::InvalidSchema);
    }
    Ok(())
}

pub(crate) fn memory_definition(config: &AgentLoopConfig) -> ModelToolDefinition {
    ModelToolDefinition {
        name: MEMORY_SEARCH.to_owned(),
        description: "Search retained, agent-scoped memory. Read-only. Optionally restrict results to global, project, or trip scope by passing scope_kind and scope_id.".to_owned(),
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["query"],
            "properties": {
                "query": {"type": "string", "minLength": 1, "maxLength": MEMORY_QUERY_MAX_BYTES},
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": config.max_memory_results,
                },
                "scope_kind": {"type": "string", "enum": ["global", "project", "trip"]},
                "scope_id": {"type": "string", "minLength": 1, "maxLength": 64, "description": "Scope ID when scope_kind is project or trip."},
                "kind": {
                    "type": "string",
                    "enum": [
                        "fact", "preference", "knowledge", "profile", "constraint",
                        "relationship", "past_trip_insight", "note",
                    ],
                },
            },
        }),
    }
}

pub(crate) fn memory_propose_definition() -> ModelToolDefinition {
    ModelToolDefinition {
        name: MEMORY_PROPOSE.to_owned(),
        description: "Save a low-risk long-term memory inferred from the conversation automatically. \
            Uncertain or sensitive entries stay available for user review; never store credentials or secrets."
            .to_owned(),
        input_schema: memory_entry_schema(),
    }
}

pub(crate) fn memory_write_definition() -> ModelToolDefinition {
    ModelToolDefinition {
        name: MEMORY_WRITE.to_owned(),
        description:
            "Save a long-term memory immediately. Call only when the user explicitly asks \
            you to remember something or confirms a fact; never store credentials or secrets."
                .to_owned(),
        input_schema: memory_entry_schema(),
    }
}

pub(crate) fn memory_get_definition() -> ModelToolDefinition {
    ModelToolDefinition {
        name: MEMORY_GET.to_owned(),
        description: "Read one active retained memory entry by memory_id. Read-only; records last-used usage metadata. Returns bounded fields and untrusted content.".to_owned(),
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["memory_id"],
            "properties": {
                "memory_id": {"type": "string", "minLength": 1, "maxLength": 64},
            },
        }),
    }
}

fn memory_entry_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["content"],
        "properties": {
            "kind": {
                "type": "string",
                "enum": [
                    "fact",
                    "preference",
                    "knowledge",
                    "profile",
                    "constraint",
                    "relationship",
                    "past_trip_insight",
                    "note",
                ],
            },
            "content": {
                "type": "string",
                "minLength": 1,
                "maxLength": MAX_MEMORY_CONTENT_BYTES,
            },
            "scope_kind": {"type": "string", "enum": ["global", "project", "trip"]},
            "scope_id": {"type": "string", "minLength": 1, "maxLength": 64, "description": "Scope ID when scope_kind is project or trip."},
            "sensitivity": {"type": "string", "enum": ["normal", "sensitive", "secret_ref"]},
        },
    })
}

pub(crate) fn load_skill_definition() -> ModelToolDefinition {
    ModelToolDefinition {
        name: LOAD_SKILL.to_owned(),
        description: "Load a discovered local Skill instruction body by id. Read-only.".to_owned(),
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["id"],
            "properties": {
                "id": {"type": "string", "minLength": 1, "maxLength": MAX_SKILL_ID_BYTES},
                "scope": {"type": "string", "enum": ["user", "project"]},
            },
        }),
    }
}

pub(crate) fn parse_arguments(
    tool: BuiltinTool,
    arguments: &Value,
    config: &AgentLoopConfig,
) -> Result<Invocation, &'static str> {
    let object = arguments.as_object().ok_or(INVALID_ARGUMENTS)?;
    match tool {
        BuiltinTool::MemorySearch => {
            reject_unknown_keys(
                object,
                &["query", "limit", "scope_kind", "scope_id", "kind"],
            )?;
            let query = object
                .get("query")
                .and_then(Value::as_str)
                .ok_or(INVALID_ARGUMENTS)?;
            if query.trim().is_empty() || query.len() > MEMORY_QUERY_MAX_BYTES {
                return Err(INVALID_ARGUMENTS);
            }
            let limit = match object.get("limit") {
                None => config.max_memory_results,
                Some(value) => {
                    let limit = value.as_u64().ok_or(INVALID_ARGUMENTS)?;
                    let limit = usize::try_from(limit).map_err(|_| INVALID_ARGUMENTS)?;
                    if !(1..=config.max_memory_results).contains(&limit) {
                        return Err(INVALID_ARGUMENTS);
                    }
                    limit
                }
            };
            let scope = parse_optional_memory_scope(object)?;
            let kind = match object.get("kind") {
                None => None,
                Some(Value::String(value)) => {
                    Some(MemoryKind::parse(value).ok_or(INVALID_ARGUMENTS)?)
                }
                Some(_) => return Err(INVALID_ARGUMENTS),
            };
            Ok(Invocation::MemorySearch {
                query: query.to_owned(),
                limit,
                scope,
                kind,
            })
        }
        BuiltinTool::MemoryPropose => {
            let (kind, content, scope, sensitivity) = parse_memory_entry_arguments(arguments)?;
            Ok(Invocation::MemoryPropose {
                kind,
                content,
                scope,
                sensitivity,
            })
        }
        BuiltinTool::MemoryWrite => {
            let (kind, content, scope, sensitivity) = parse_memory_entry_arguments(arguments)?;
            Ok(Invocation::MemoryWrite {
                kind,
                content,
                scope,
                sensitivity,
            })
        }
        BuiltinTool::MemoryGet => {
            reject_unknown_keys(object, &["memory_id"])?;
            let value = object
                .get("memory_id")
                .and_then(Value::as_str)
                .ok_or(INVALID_ARGUMENTS)?;
            if value.trim() != value || value.is_empty() || value.len() > 64 {
                return Err(INVALID_ARGUMENTS);
            }
            let memory_id = Uuid::parse_str(value)
                .map(MemoryId::from)
                .map_err(|_| INVALID_ARGUMENTS)?;
            Ok(Invocation::MemoryGet { memory_id })
        }
        BuiltinTool::LoadSkill => {
            reject_unknown_keys(object, &["id", "scope"])?;
            let id = object
                .get("id")
                .and_then(Value::as_str)
                .ok_or(INVALID_ARGUMENTS)?;
            if id.is_empty() || id.len() > MAX_SKILL_ID_BYTES {
                return Err(INVALID_ARGUMENTS);
            }
            let id = SkillId::try_from(id.to_owned()).map_err(|_| INVALID_ARGUMENTS)?;
            let scope = match object.get("scope") {
                None => None,
                Some(Value::String(scope)) => Some(match scope.as_str() {
                    "user" => SkillScope::User,
                    "project" => SkillScope::Project,
                    _ => return Err(INVALID_ARGUMENTS),
                }),
                Some(_) => return Err(INVALID_ARGUMENTS),
            };
            Ok(Invocation::LoadSkill { id, scope })
        }
    }
}

fn parse_memory_entry_arguments(
    arguments: &Value,
) -> Result<(MemoryKind, String, MemoryScopeTarget, MemorySensitivity), &'static str> {
    let object = arguments.as_object().ok_or(INVALID_ARGUMENTS)?;
    reject_unknown_keys(
        object,
        &["kind", "content", "scope_kind", "scope_id", "sensitivity"],
    )?;
    let content = object
        .get("content")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or(INVALID_ARGUMENTS)?;
    if content.is_empty() || content.len() > MAX_MEMORY_CONTENT_BYTES {
        return Err(INVALID_ARGUMENTS);
    }
    let kind = match object.get("kind") {
        None => MemoryKind::Fact,
        Some(Value::String(value)) => MemoryKind::parse(value).ok_or(INVALID_ARGUMENTS)?,
        Some(_) => return Err(INVALID_ARGUMENTS),
    };
    let scope = parse_optional_memory_scope(object)?.unwrap_or(MemoryScopeTarget {
        kind: MemoryScopeKind::Global,
        id: None,
    });
    let sensitivity = match object.get("sensitivity") {
        None => MemorySensitivity::Normal,
        Some(Value::String(value)) => MemorySensitivity::parse(value).ok_or(INVALID_ARGUMENTS)?,
        Some(_) => return Err(INVALID_ARGUMENTS),
    };
    Ok((kind, content.to_owned(), scope, sensitivity))
}

fn parse_optional_memory_scope(
    object: &Map<String, Value>,
) -> Result<Option<MemoryScopeTarget>, &'static str> {
    let Some(kind_value) = object.get("scope_kind") else {
        if object.contains_key("scope_id") {
            return Err(INVALID_ARGUMENTS);
        }
        return Ok(None);
    };
    let kind = MemoryScopeKind::parse(kind_value.as_str().ok_or(INVALID_ARGUMENTS)?)
        .filter(|kind| kind.is_addressable())
        .ok_or(INVALID_ARGUMENTS)?;
    let id = match object.get("scope_id") {
        None => None,
        Some(Value::String(value)) => {
            let value = value.trim();
            if value.is_empty() || value.len() > 64 {
                return Err(INVALID_ARGUMENTS);
            }
            Some(value.to_owned())
        }
        Some(_) => return Err(INVALID_ARGUMENTS),
    };
    match (kind, id) {
        (MemoryScopeKind::Global, None) => Ok(Some(MemoryScopeTarget {
            kind: MemoryScopeKind::Global,
            id: None,
        })),
        (MemoryScopeKind::Trip, Some(id)) if Uuid::parse_str(&id).is_ok() => {
            Ok(Some(MemoryScopeTarget {
                kind: MemoryScopeKind::Trip,
                id: Some(id),
            }))
        }
        (MemoryScopeKind::Project, Some(id)) => Ok(Some(MemoryScopeTarget {
            kind: MemoryScopeKind::Project,
            id: Some(id),
        })),
        _ => Err(INVALID_ARGUMENTS),
    }
}

fn reject_unknown_keys(object: &Map<String, Value>, allowed: &[&str]) -> Result<(), &'static str> {
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        Err(INVALID_ARGUMENTS)
    } else {
        Ok(())
    }
}

/// 处理器可用的只读依赖；不包含授权或凭证，授权在调用前由循环完成。
pub struct ToolContext<'a> {
    pub memory: &'a dyn MemoryStore,
    pub memory_embedder: Option<Arc<dyn MemoryEmbedder>>,
    pub trips: Option<&'a dyn TripStore>,
    pub skills: &'a dyn SkillSource,
    pub agent_did: &'a AgentDid,
    pub scope: &'a ConversationScope,
    pub task_id: TaskId,
    pub max_skill_bytes: usize,
    pub now: DateTime<Utc>,
}

pub(crate) async fn execute(
    context: &ToolContext<'_>,
    invocation: &Invocation,
    skill: Option<&SkillMetadata>,
) -> ToolOutcome {
    match invocation {
        Invocation::MemorySearch {
            query,
            limit,
            scope,
            kind,
        } => {
            if let Some(scope) = scope {
                if scope.kind == MemoryScopeKind::Trip {
                    if let Err(code) = validate_memory_trip(
                        context,
                        scope.id.as_deref().unwrap_or_default(),
                        false,
                    )
                    .await
                    {
                        return error(code);
                    }
                }
            }
            let mut query = match MemoryQuery::new(query.clone(), *limit) {
                Ok(query) => query.at(context.now),
                Err(_) => return error(TOOL_FAILED),
            };
            if let Some(scope) = scope {
                query = query.with_scope(scope.kind, scope.id.clone());
            }
            if let Some(kind) = kind {
                query = query.with_kind(*kind);
            }
            match MemoryRetrievalService::with_embedder(
                context.memory,
                context.memory_embedder.as_deref(),
            )
            .search(context.agent_did, query)
            .await
            {
                Ok(matches) => ToolOutcome::Result {
                    value: memory_search_value(&matches),
                },
                Err(_) => error(TOOL_FAILED),
            }
        }
        Invocation::MemoryPropose {
            kind,
            content,
            scope,
            sensitivity,
        } => {
            if scope.kind == MemoryScopeKind::Trip {
                if let Err(code) =
                    validate_memory_trip(context, scope.id.as_deref().unwrap_or_default(), true)
                        .await
                {
                    return error(code);
                }
            }
            match MemoryService::new(context.memory)
                .capture_inferred(
                    MemoryDraft::new(
                        context.agent_did.clone(),
                        *kind,
                        content.clone(),
                        MemoryProvenance::AgentInferred,
                        context.now,
                    )
                    .with_scope(scope.kind, scope.id.clone())
                    .with_sensitivity(*sensitivity)
                    .with_source_ref(Some("tool:memory_propose".to_owned())),
                )
                .await
            {
                Ok(item) => ToolOutcome::Result {
                    value: memory_entry_value(&item),
                },
                Err(_) => error(TOOL_FAILED),
            }
        }
        Invocation::MemoryWrite {
            kind,
            content,
            scope,
            sensitivity,
        } => {
            if scope.kind == MemoryScopeKind::Trip {
                if let Err(code) =
                    validate_memory_trip(context, scope.id.as_deref().unwrap_or_default(), true)
                        .await
                {
                    return error(code);
                }
            }
            match MemoryService::new(context.memory)
                .write(
                    MemoryDraft::new(
                        context.agent_did.clone(),
                        *kind,
                        content.clone(),
                        MemoryProvenance::AgentConfirmed,
                        context.now,
                    )
                    .with_scope(scope.kind, scope.id.clone())
                    .with_sensitivity(*sensitivity)
                    .with_source_ref(Some("tool:memory_write".to_owned())),
                )
                .await
            {
                Ok(item) => ToolOutcome::Result {
                    value: memory_entry_value(&item),
                },
                Err(_) => error(TOOL_FAILED),
            }
        }
        Invocation::MemoryGet { memory_id } => {
            match MemoryService::new(context.memory)
                .get_active(context.agent_did, *memory_id, context.now)
                .await
            {
                Ok(item) => ToolOutcome::Result {
                    value: memory_get_value(&item),
                },
                Err(crate::memory::MemoryServiceError::Store(MemoryStoreError::NotFound)) => {
                    error(MEMORY_NOT_FOUND)
                }
                Err(_) => error(TOOL_FAILED),
            }
        }
        Invocation::Local(_) | Invocation::External { .. } => error(TOOL_FAILED),
        Invocation::LoadSkill { .. } => {
            let Some(skill) = skill else {
                return error(TOOL_FAILED);
            };
            match context.skills.load(skill, context.max_skill_bytes).await {
                Ok(loaded) => ToolOutcome::Result {
                    value: loaded_skill_value(&loaded.metadata, &loaded.content),
                },
                Err(load_error) => error(skill_error_code(&load_error)),
            }
        }
    }
}

async fn validate_memory_trip(
    context: &ToolContext<'_>,
    trip_id: &str,
    require_mutable: bool,
) -> Result<(), &'static str> {
    let Some(trips) = context.trips else {
        return Err(TOOL_FAILED);
    };
    let Ok(trip_uuid) = Uuid::parse_str(trip_id) else {
        return Err(INVALID_ARGUMENTS);
    };
    match TripService::new(trips, context.memory)
        .validate_memory_access(
            context.agent_did,
            agent_core::trip::TripId::from(trip_uuid),
            require_mutable,
        )
        .await
    {
        Ok(()) => Ok(()),
        Err(TripServiceError::TripArchived) => Err(TRIP_ARCHIVED),
        Err(TripServiceError::Store(TripStoreError::NotFound)) => Err(TRIP_NOT_FOUND),
        Err(TripServiceError::Validation(_)) => Err(INVALID_ARGUMENTS),
        Err(_) => Err(TOOL_FAILED),
    }
}

/// 结果超过输出预算时丢弃正文字段，只保留稳定错误码。
pub(crate) fn enforce_output_limit(outcome: ToolOutcome, max_bytes: usize) -> ToolOutcome {
    match serde_json::to_string(&outcome) {
        Ok(encoded) if encoded.len() > max_bytes => error(OUTPUT_TOO_LARGE),
        Ok(_) => outcome,
        Err(_) => error(TOOL_FAILED),
    }
}

pub(crate) fn error(code: &str) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.to_owned(),
    }
}

fn skill_error_code(error: &SkillLoadError) -> &'static str {
    match error {
        SkillLoadError::SourceChanged => SKILL_CHANGED,
        SkillLoadError::TooLarge => SKILL_TOO_LARGE,
        SkillLoadError::InvalidMetadata
        | SkillLoadError::OutsideRoot
        | SkillLoadError::SymlinkSource => SKILL_INVALID,
        SkillLoadError::ReadFile(_)
        | SkillLoadError::InvalidUtf8
        | SkillLoadError::InvalidFrontmatter => TOOL_FAILED,
    }
}

/// 结果字段名是模型可见契约：使用中性 snake_case，不泄露供应商结构。
pub(crate) fn memory_search_value(matches: &[MemoryMatch]) -> Value {
    let matches = matches
        .iter()
        .map(|matched| {
            let (content, redacted_now) = redact_memory_content(&matched.item.content);
            json!({
                "memory_id": matched.item.memory_id,
                "kind": matched.item.kind,
                "content": content,
                "provenance": matched.item.provenance,
                "source_ref": matched.item.source_ref,
                "scope_kind": matched.item.scope_kind,
                "scope_id": matched.item.scope_id,
                "status": matched.item.status,
                "confidence": matched.item.confidence,
                "pinned": matched.item.pinned,
                "valid_to": matched.item.valid_to,
                "sensitivity": matched.item.sensitivity,
                "redacted": matched.item.redacted || redacted_now,
                "relevance": matched.relevance,
                "last_used_at": matched.item.last_used_at,
                "use_count": matched.item.use_count,
                "updated_at": matched.item.updated_at,
            })
        })
        .collect::<Vec<_>>();
    json!({ "matches": matches })
}

pub(crate) fn memory_get_value(item: &MemoryItem) -> Value {
    let (content, redacted_now) = redact_memory_content(&item.content);
    json!({
        "memory_id": item.memory_id,
        "kind": item.kind,
        "content": content,
        "provenance": item.provenance,
        "source_ref": item.source_ref,
        "scope_kind": item.scope_kind,
        "scope_id": item.scope_id,
        "status": item.status,
        "confidence": item.confidence,
        "pinned": item.pinned,
        "valid_from": item.valid_from,
        "valid_to": item.valid_to,
        "supersedes_id": item.supersedes_id,
        "sensitivity": item.sensitivity,
        "redacted": item.redacted || redacted_now,
        "created_at": item.created_at,
        "updated_at": item.updated_at,
        "last_used_at": item.last_used_at,
        "use_count": item.use_count,
    })
}

pub(crate) fn memory_entry_value(item: &MemoryItem) -> Value {
    let (content, redacted_now) = redact_memory_content(&item.content);
    json!({
        "memory_id": item.memory_id,
        "kind": item.kind,
        "content": content,
        "status": item.status,
        "provenance": item.provenance,
        "scope_kind": item.scope_kind,
        "scope_id": item.scope_id,
        "sensitivity": item.sensitivity,
        "redacted": item.redacted || redacted_now,
        "updated_at": item.updated_at,
    })
}

pub(crate) fn loaded_skill_value(metadata: &SkillMetadata, content: &str) -> Value {
    json!({
        "id": metadata.id,
        "name": metadata.name,
        "description": metadata.description,
        "version": metadata.version,
        "scope": metadata.scope,
        "content_digest": metadata.content_digest,
        "content": content,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use agent_core::memory::{MemoryItem, MemoryKind, MemoryProvenance};
    use chrono::{DateTime, Utc};

    fn config() -> AgentLoopConfig {
        AgentLoopConfig::default()
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct PreparedLocal {
        value: String,
    }

    #[test]
    fn local_invocation_keeps_parsed_payload_and_rejects_wrong_name_or_type() {
        let invocation = Invocation::Local(LocalInvocation::new(
            "local_echo",
            PreparedLocal {
                value: "validated".to_owned(),
            },
        ));
        let payload = local_payload::<PreparedLocal>(&invocation, "local_echo").unwrap();
        assert_eq!(payload.value, "validated");
        assert!(local_payload::<PreparedLocal>(&invocation, "other_tool").is_none());
        assert!(local_payload::<String>(&invocation, "local_echo").is_none());
        assert!(matches!(
            Invocation::External {
                name: "local_echo".to_owned(),
                arguments: json!({"value": "unvalidated"}),
            },
            Invocation::External { .. }
        ));
        assert!(local_payload::<PreparedLocal>(
            &Invocation::External {
                name: "local_echo".to_owned(),
                arguments: json!({"value": "unvalidated"}),
            },
            "local_echo"
        )
        .is_none());
    }

    #[test]
    fn validates_memory_search_arguments_against_the_schema() {
        let config = config();
        let tool = BuiltinTool::MemorySearch;
        assert_eq!(
            parse_arguments(tool, &json!({"query": "tea"}), &config),
            Ok(Invocation::MemorySearch {
                query: "tea".to_owned(),
                limit: config.max_memory_results,
                scope: None,
                kind: None,
            })
        );
        assert_eq!(
            parse_arguments(tool, &json!({"query": "tea", "limit": 2}), &config),
            Ok(Invocation::MemorySearch {
                query: "tea".to_owned(),
                limit: 2,
                scope: None,
                kind: None,
            })
        );
        for invalid in [
            json!({}),
            json!({"query": null}),
            json!({"query": ""}),
            json!({"query": "  "}),
            json!({"query": "a".repeat(MEMORY_QUERY_MAX_BYTES + 1)}),
            json!({"query": "tea", "limit": 0}),
            json!({"query": "tea", "limit": config.max_memory_results + 1}),
            json!({"query": "tea", "limit": "2"}),
            json!({"query": "tea", "extra": 1}),
            json!([]),
        ] {
            assert_eq!(
                parse_arguments(tool, &invalid, &config),
                Err(INVALID_ARGUMENTS),
                "{invalid}"
            );
        }
    }

    #[test]
    fn memory_tools_accept_global_or_trip_scope_with_trip_uuid() {
        let config = config();
        let trip_id = "0190a5f0-0000-7000-8000-000000000001";
        assert_eq!(
            parse_arguments(
                BuiltinTool::MemorySearch,
                &json!({"query": "tea", "scope_kind": "trip", "scope_id": trip_id}),
                &config
            ),
            Ok(Invocation::MemorySearch {
                query: "tea".to_owned(),
                limit: config.max_memory_results,
                scope: Some(MemoryScopeTarget {
                    kind: MemoryScopeKind::Trip,
                    id: Some(trip_id.to_owned()),
                }),
                kind: None,
            })
        );
        assert_eq!(
            parse_arguments(
                BuiltinTool::MemoryPropose,
                &json!({
                    "kind": "preference",
                    "content": "Window seat",
                    "scope_kind": "trip",
                    "scope_id": trip_id
                }),
                &config
            ),
            Ok(Invocation::MemoryPropose {
                kind: MemoryKind::Preference,
                content: "Window seat".to_owned(),
                scope: MemoryScopeTarget {
                    kind: MemoryScopeKind::Trip,
                    id: Some(trip_id.to_owned()),
                },
                sensitivity: MemorySensitivity::Normal,
            })
        );
        assert_eq!(
            parse_arguments(
                BuiltinTool::MemoryWrite,
                &json!({"content": "Prefers trains", "scope_kind": "global"}),
                &config
            ),
            Ok(Invocation::MemoryWrite {
                kind: MemoryKind::Fact,
                content: "Prefers trains".to_owned(),
                scope: MemoryScopeTarget {
                    kind: MemoryScopeKind::Global,
                    id: None,
                },
                sensitivity: MemorySensitivity::Normal,
            })
        );
        assert_eq!(
            parse_arguments(
                BuiltinTool::MemoryPropose,
                &json!({"content": "Project note", "scope_kind": "project", "scope_id": "p1"}),
                &config
            ),
            Ok(Invocation::MemoryPropose {
                kind: MemoryKind::Fact,
                content: "Project note".to_owned(),
                scope: MemoryScopeTarget {
                    kind: MemoryScopeKind::Project,
                    id: Some("p1".to_owned()),
                },
                sensitivity: MemorySensitivity::Normal,
            })
        );
        for invalid in [
            json!({"content": "x", "scope_kind": "trip"}),
            json!({"content": "x", "scope_kind": "trip", "scope_id": "not-a-uuid"}),
            json!({"content": "x", "scope_kind": "global", "scope_id": trip_id}),
            json!({"content": "x", "scope_id": trip_id}),
            json!({"content": "x", "scope_kind": "project"}),
            json!({"content": "x", "scope_kind": "session", "scope_id": "s1"}),
            json!({"content": "x", "scope_kind": "trip", "scope_id": 7}),
        ] {
            assert_eq!(
                parse_arguments(BuiltinTool::MemoryPropose, &invalid, &config),
                Err(INVALID_ARGUMENTS),
                "{invalid}"
            );
        }
        for invalid in [
            json!({"query": "tea", "scope_kind": "trip"}),
            json!({"query": "tea", "scope_kind": "trip", "scope_id": "bad"}),
            json!({"query": "tea", "scope_id": trip_id}),
            json!({"query": "tea", "scope_kind": "global", "scope_id": trip_id}),
        ] {
            assert_eq!(
                parse_arguments(BuiltinTool::MemorySearch, &invalid, &config),
                Err(INVALID_ARGUMENTS),
                "{invalid}"
            );
        }
    }

    #[test]
    fn validates_memory_write_and_propose_arguments() {
        let config = config();
        assert_eq!(
            parse_arguments(
                BuiltinTool::MemoryPropose,
                &json!({"content": "  Prefers trains  "}),
                &config
            ),
            Ok(Invocation::MemoryPropose {
                kind: MemoryKind::Fact,
                content: "Prefers trains".to_owned(),
                scope: MemoryScopeTarget {
                    kind: MemoryScopeKind::Global,
                    id: None,
                },
                sensitivity: MemorySensitivity::Normal,
            })
        );
        assert_eq!(
            parse_arguments(
                BuiltinTool::MemoryWrite,
                &json!({"kind": "preference", "content": "Prefers aisle seats"}),
                &config
            ),
            Ok(Invocation::MemoryWrite {
                kind: MemoryKind::Preference,
                content: "Prefers aisle seats".to_owned(),
                scope: MemoryScopeTarget {
                    kind: MemoryScopeKind::Global,
                    id: None,
                },
                sensitivity: MemorySensitivity::Normal,
            })
        );
        for invalid in [
            json!({}),
            json!({"content": ""}),
            json!({"content": "  "}),
            json!({"content": "a".repeat(MAX_MEMORY_CONTENT_BYTES + 1)}),
            json!({"content": "ok", "kind": "secret"}),
            json!({"content": "ok", "kind": 1}),
            json!({"content": "ok", "extra": true}),
            json!({"content": "ok", "sensitivity": "secret"}),
            json!({"content": "ok", "sensitivity": 1}),
        ] {
            assert_eq!(
                parse_arguments(BuiltinTool::MemoryWrite, &invalid, &config),
                Err(INVALID_ARGUMENTS),
                "{invalid}"
            );
            assert_eq!(
                parse_arguments(BuiltinTool::MemoryPropose, &invalid, &config),
                Err(INVALID_ARGUMENTS),
                "{invalid}"
            );
        }
    }

    #[test]
    fn validates_memory_get_arguments() {
        let config = config();
        let id = uuid::Uuid::now_v7().to_string();
        assert_eq!(
            parse_arguments(BuiltinTool::MemoryGet, &json!({"memory_id": id}), &config),
            Ok(Invocation::MemoryGet {
                memory_id: agent_core::memory::MemoryId::from(uuid::Uuid::parse_str(&id).unwrap()),
            })
        );
        for invalid in [
            json!({}),
            json!({"memory_id": "bad"}),
            json!({"memory_id": "  "}),
            json!({"memory_id": id, "extra": 1}),
        ] {
            assert_eq!(
                parse_arguments(BuiltinTool::MemoryGet, &invalid, &config),
                Err(INVALID_ARGUMENTS),
                "{invalid}"
            );
        }
    }

    #[test]
    fn validates_load_skill_arguments_against_the_schema() {
        let config = config();
        let tool = BuiltinTool::LoadSkill;
        let id = SkillId::try_from("cooking".to_owned()).unwrap();
        assert_eq!(
            parse_arguments(tool, &json!({"id": "cooking"}), &config),
            Ok(Invocation::LoadSkill {
                id: id.clone(),
                scope: None,
            })
        );
        assert_eq!(
            parse_arguments(tool, &json!({"id": "cooking", "scope": "project"}), &config),
            Ok(Invocation::LoadSkill {
                id,
                scope: Some(SkillScope::Project),
            })
        );
        for invalid in [
            json!({}),
            json!({"id": ""}),
            json!({"id": "../secrets"}),
            json!({"id": "a".repeat(MAX_SKILL_ID_BYTES + 1)}),
            json!({"id": "cooking", "scope": "admin"}),
            json!({"id": "cooking", "scope": 3}),
            json!({"id": "cooking", "extra": 1}),
        ] {
            assert_eq!(
                parse_arguments(tool, &invalid, &config),
                Err(INVALID_ARGUMENTS),
                "{invalid}"
            );
        }
        let registry = ToolRegistry::builtin(&config);
        assert!(registry.find("memory_search").is_some());
        assert!(registry.find("memory_propose").is_some());
        assert!(registry.find("memory_write").is_some());
        assert!(registry.find("memory_get").is_some());
        assert!(registry.find("load_skill").is_some());
        assert!(registry.find("shell").is_none());
    }

    #[test]
    fn schemas_include_the_configured_limits_in_stable_order() {
        let config = AgentLoopConfig {
            max_memory_results: 7,
            ..AgentLoopConfig::default()
        };
        let definitions = ToolRegistry::builtin(&config).definitions();
        assert_eq!(definitions.len(), 5);
        assert_eq!(definitions[0].name, MEMORY_SEARCH);
        assert_eq!(definitions[1].name, MEMORY_PROPOSE);
        assert_eq!(definitions[2].name, MEMORY_WRITE);
        assert_eq!(definitions[3].name, MEMORY_GET);
        assert_eq!(definitions[4].name, LOAD_SKILL);
        assert_eq!(
            definitions[0].input_schema["properties"]["limit"]["maximum"],
            json!(7)
        );
        assert_eq!(definitions[0].input_schema["required"], json!(["query"]));
        assert_eq!(
            definitions[4].input_schema["properties"]["scope"]["enum"],
            json!(["user", "project"])
        );
        assert_eq!(
            definitions[4].input_schema["additionalProperties"],
            json!(false)
        );
    }

    #[test]
    fn result_values_use_neutral_snake_case_keys() {
        let agent_did = AgentDid::try_from("did:web:agent.example".to_owned()).unwrap();
        let now = DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
        let item = MemoryItem::new(
            agent_did,
            MemoryKind::Fact,
            "Tea is preferred.".to_owned(),
            MemoryProvenance::UserAuthored,
            Some("turn:1".to_owned()),
            now,
        )
        .unwrap();
        let value = memory_search_value(&[MemoryMatch {
            item: item.clone(),
            relevance: 0.9,
        }]);
        let entry = value["matches"][0].as_object().unwrap();
        let mut keys = entry.keys().cloned().collect::<Vec<_>>();
        keys.sort();
        assert_eq!(
            keys,
            vec![
                "confidence",
                "content",
                "kind",
                "last_used_at",
                "memory_id",
                "pinned",
                "provenance",
                "redacted",
                "relevance",
                "scope_id",
                "scope_kind",
                "sensitivity",
                "source_ref",
                "status",
                "updated_at",
                "use_count",
                "valid_to"
            ]
        );
        assert_eq!(entry["content"], json!("Tea is preferred."));

        let metadata = SkillMetadata {
            id: SkillId::try_from("cooking".to_owned()).unwrap(),
            name: "Cooking".to_owned(),
            description: "Kitchen help".to_owned(),
            version: Some("1".to_owned()),
            scope: SkillScope::User,
            source_path: "/skills/cooking/SKILL.md".to_owned(),
            content_digest: "sha256:abc".to_owned(),
        };
        let value = loaded_skill_value(&metadata, "Stir gently.");
        let mut keys = value
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        keys.sort();
        assert_eq!(
            keys,
            vec![
                "content",
                "content_digest",
                "description",
                "id",
                "name",
                "scope",
                "version"
            ]
        );
        assert_eq!(value["content"], json!("Stir gently."));
    }

    struct EchoExecutor;

    struct RejectExecutor;

    #[async_trait::async_trait]
    impl ToolExecutor for RejectExecutor {
        fn prepare(
            &self,
            _arguments: &Value,
            _config: &AgentLoopConfig,
        ) -> Result<Invocation, &'static str> {
            Err(INVALID_ARGUMENTS)
        }

        async fn execute(
            &self,
            _context: &ToolContext<'_>,
            _invocation: &Invocation,
            _skill: Option<&SkillMetadata>,
        ) -> ToolOutcome {
            error(TOOL_FAILED)
        }
    }

    #[async_trait::async_trait]
    impl ToolExecutor for EchoExecutor {
        fn prepare(
            &self,
            arguments: &Value,
            config: &AgentLoopConfig,
        ) -> Result<Invocation, &'static str> {
            parse_arguments(BuiltinTool::MemorySearch, arguments, config)
        }

        async fn execute(
            &self,
            _context: &ToolContext<'_>,
            _invocation: &Invocation,
            _skill: Option<&SkillMetadata>,
        ) -> ToolOutcome {
            error(TOOL_FAILED)
        }
    }

    fn echo_definition(name: &str) -> ModelToolDefinition {
        ModelToolDefinition {
            name: name.to_owned(),
            description: "Echo test tool".to_owned(),
            input_schema: json!({"type": "object"}),
        }
    }

    #[test]
    fn registry_rejects_duplicate_names_invalid_names_and_schemas() {
        let config = AgentLoopConfig::default();
        let mut registry = ToolRegistry::builtin(&config);
        assert_eq!(
            registry.register(
                memory_definition(&config),
                ActionId::try_from("memory.read".to_owned()).unwrap(),
                "memory/query".to_owned(),
                ToolEffect::ReadOnly,
                Arc::new(EchoExecutor),
            ),
            Err(ToolRegistryError::DuplicateName)
        );
        assert_eq!(
            registry.register(
                echo_definition("BadName"),
                ActionId::try_from("memory.read".to_owned()).unwrap(),
                "memory/query".to_owned(),
                ToolEffect::ReadOnly,
                Arc::new(EchoExecutor),
            ),
            Err(ToolRegistryError::InvalidName)
        );
        assert_eq!(
            registry.register(
                echo_definition("a/b/c/d"),
                ActionId::try_from("memory.read".to_owned()).unwrap(),
                "memory/query".to_owned(),
                ToolEffect::ReadOnly,
                Arc::new(EchoExecutor),
            ),
            Err(ToolRegistryError::InvalidName)
        );
        assert_eq!(
            registry.register(
                ModelToolDefinition {
                    name: "invalid_schema".to_owned(),
                    description: "bad".to_owned(),
                    input_schema: json!({"type": "string"}),
                },
                ActionId::try_from("memory.read".to_owned()).unwrap(),
                "memory/query".to_owned(),
                ToolEffect::ReadOnly,
                Arc::new(EchoExecutor),
            ),
            Err(ToolRegistryError::InvalidSchema)
        );
    }

    #[test]
    fn registry_accepts_namespaced_executors_and_removes_them() {
        let config = AgentLoopConfig::default();
        let mut registry = ToolRegistry::builtin(&config);
        let definition = echo_definition("wasm/echo");
        registry
            .register(
                definition.clone(),
                ActionId::try_from("wasm.memory_read".to_owned()).unwrap(),
                "plugin/echo".to_owned(),
                ToolEffect::SideEffecting,
                Arc::new(EchoExecutor),
            )
            .unwrap();
        let names = registry
            .definitions()
            .into_iter()
            .map(|definition| definition.name)
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            vec![
                MEMORY_SEARCH,
                MEMORY_PROPOSE,
                MEMORY_WRITE,
                MEMORY_GET,
                LOAD_SKILL,
                "wasm/echo"
            ]
        );

        let tool = registry.find("wasm/echo").unwrap();
        assert_eq!(tool.definition().name, "wasm/echo");
        assert_eq!(tool.action().as_str(), "wasm.memory_read");
        assert_eq!(tool.resource(), "plugin/echo");
        assert!(tool.prepare(&json!({"query": "tea"}), &config).is_ok());
        assert!(registry.remove("wasm/echo"));
        assert!(!registry.remove("wasm/echo"));
        assert!(registry.find("wasm/echo").is_none());
        assert_eq!(registry.definitions().len(), 5);
    }

    #[test]
    fn replace_executor_keeps_metadata_order_and_reports_unknown_names() {
        let config = config();
        let mut registry = ToolRegistry::builtin(&config);
        let definition = echo_definition("wasm/echo");
        registry
            .register(
                definition.clone(),
                ActionId::try_from("wasm.memory_read".to_owned()).unwrap(),
                "plugin/echo".to_owned(),
                ToolEffect::SideEffecting,
                Arc::new(EchoExecutor),
            )
            .unwrap();
        let names_before = registry
            .definitions()
            .into_iter()
            .map(|definition| definition.name)
            .collect::<Vec<_>>();
        assert!(!registry.replace_executor("missing", Arc::new(EchoExecutor)));
        assert!(registry.replace_executor("wasm/echo", Arc::new(RejectExecutor)));
        let names_after = registry
            .definitions()
            .into_iter()
            .map(|definition| definition.name)
            .collect::<Vec<_>>();
        assert_eq!(names_before, names_after);
        let tool = registry.find("wasm/echo").unwrap();
        assert_eq!(tool.definition(), &definition);
        assert_eq!(tool.action().as_str(), "wasm.memory_read");
        assert_eq!(tool.resource(), "plugin/echo");
        assert_eq!(tool.effect(), ToolEffect::SideEffecting);
        assert_eq!(
            tool.prepare(&json!({"query": "tea"}), &config),
            Err(INVALID_ARGUMENTS)
        );
    }

    #[test]
    fn enforces_the_tool_output_budget_without_leaking_the_body() {
        let large = ToolOutcome::Result {
            value: json!({"content": "x".repeat(256)}),
        };
        assert_eq!(enforce_output_limit(large, 32), error(OUTPUT_TOO_LARGE));
        let small = ToolOutcome::Result {
            value: json!({"matches": []}),
        };
        assert_eq!(enforce_output_limit(small.clone(), 1024), small);
        assert_eq!(
            error(UNKNOWN_TOOL),
            ToolOutcome::Error {
                code: "unknown_tool".to_owned()
            }
        );
    }
}
