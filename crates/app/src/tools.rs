//! 内置只读工具的注册、参数校验、执行与输出预算。
//!
//! 工具定义随每次请求发送，不是持久注册表。参数使用手工校验以保持与 JSON schema
//! 完全一致的行为，并避免把未知字段悄悄传给处理器。

use agent_core::conversation::ToolOutcome;
use agent_core::identity::AgentDid;
use agent_core::memory::{MemoryMatch, MemoryQuery, MemoryStore};
use agent_core::model::ModelToolDefinition;
use agent_core::skill::{SkillId, SkillMetadata, SkillScope};
use serde_json::{json, Map, Value};

use crate::agent::AgentLoopConfig;
use crate::skill::{SkillLoadError, SkillSource};

pub(crate) const MEMORY_SEARCH: &str = "memory_search";
pub(crate) const LOAD_SKILL: &str = "load_skill";

pub(crate) const UNKNOWN_TOOL: &str = "unknown_tool";
pub(crate) const INVALID_ARGUMENTS: &str = "invalid_arguments";
// 重复调用 ID 的批次无法持久化（执行内唯一），循环会在提交前安全停止；该码保留在稳定
// 词汇表中供宿主日志与后续执行时间线使用。
#[allow(dead_code)]
pub(crate) const DUPLICATE_CALL_ID: &str = "duplicate_call_id";
pub(crate) const TOOL_CALL_LIMIT: &str = "tool_call_limit";
pub(crate) const PERMISSION_DENIED: &str = "permission_denied";
pub(crate) const AUTHORIZATION_UNAVAILABLE: &str = "authorization_unavailable";
pub(crate) const TIMEOUT: &str = "timeout";
pub(crate) const CANCELLED: &str = "cancelled";
pub(crate) const NOT_EXECUTED: &str = "not_executed";
pub(crate) const OUTPUT_TOO_LARGE: &str = "output_too_large";
pub(crate) const TOOL_FAILED: &str = "tool_failed";
pub(crate) const SKILL_NOT_FOUND: &str = "skill_not_found";
pub(crate) const SKILL_AMBIGUOUS: &str = "skill_ambiguous";
pub(crate) const SKILL_CHANGED: &str = "skill_changed";
pub(crate) const SKILL_TOO_LARGE: &str = "skill_too_large";
pub(crate) const SKILL_INVALID: &str = "skill_invalid";

const MAX_QUERY_BYTES: usize = 512;
const MAX_SKILL_ID_BYTES: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BuiltinTool {
    MemorySearch,
    LoadSkill,
}

pub(crate) fn lookup(name: &str) -> Option<BuiltinTool> {
    match name {
        MEMORY_SEARCH => Some(BuiltinTool::MemorySearch),
        LOAD_SKILL => Some(BuiltinTool::LoadSkill),
        _ => None,
    }
}

/// 定义顺序是模型可见契约的一部分：先 `memory_search`，后 `load_skill`。
pub(crate) fn definitions(config: &AgentLoopConfig) -> Vec<ModelToolDefinition> {
    vec![
        ModelToolDefinition {
            name: MEMORY_SEARCH.to_owned(),
            description: "Search retained, agent-scoped memory. Read-only.".to_owned(),
            input_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["query"],
                "properties": {
                    "query": {"type": "string", "minLength": 1, "maxLength": MAX_QUERY_BYTES},
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": config.max_memory_results,
                    },
                },
            }),
        },
        ModelToolDefinition {
            name: LOAD_SKILL.to_owned(),
            description: "Load a discovered local Skill instruction body by id. Read-only."
                .to_owned(),
            input_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["id"],
                "properties": {
                    "id": {"type": "string", "minLength": 1, "maxLength": MAX_SKILL_ID_BYTES},
                    "scope": {"type": "string", "enum": ["user", "project"]},
                },
            }),
        },
    ]
}

/// 校验后的工具调用参数；处理器只接收已按 schema 校验的值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Invocation {
    MemorySearch {
        query: String,
        limit: usize,
    },
    LoadSkill {
        id: SkillId,
        scope: Option<SkillScope>,
    },
}

pub(crate) fn parse_arguments(
    tool: BuiltinTool,
    arguments: &Value,
    config: &AgentLoopConfig,
) -> Result<Invocation, &'static str> {
    let object = arguments.as_object().ok_or(INVALID_ARGUMENTS)?;
    match tool {
        BuiltinTool::MemorySearch => {
            reject_unknown_keys(object, &["query", "limit"])?;
            let query = object
                .get("query")
                .and_then(Value::as_str)
                .ok_or(INVALID_ARGUMENTS)?;
            if query.trim().is_empty() || query.len() > MAX_QUERY_BYTES {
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
            Ok(Invocation::MemorySearch {
                query: query.to_owned(),
                limit,
            })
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

fn reject_unknown_keys(object: &Map<String, Value>, allowed: &[&str]) -> Result<(), &'static str> {
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        Err(INVALID_ARGUMENTS)
    } else {
        Ok(())
    }
}

/// 处理器可用的只读依赖；不包含授权或凭证，授权在调用前由循环完成。
pub(crate) struct ToolContext<'a> {
    pub memory: &'a dyn MemoryStore,
    pub skills: &'a dyn SkillSource,
    pub agent_did: &'a AgentDid,
    pub max_skill_bytes: usize,
}

pub(crate) async fn execute(
    context: &ToolContext<'_>,
    invocation: &Invocation,
    skill: Option<&SkillMetadata>,
) -> ToolOutcome {
    match invocation {
        Invocation::MemorySearch { query, limit } => {
            let query = match MemoryQuery::new(query.clone(), *limit) {
                Ok(query) => query,
                Err(_) => return error(TOOL_FAILED),
            };
            match context.memory.search(context.agent_did, &query).await {
                Ok(matches) => ToolOutcome::Result {
                    value: memory_search_value(&matches),
                },
                Err(_) => error(TOOL_FAILED),
            }
        }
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
            json!({
                "memory_id": matched.item.memory_id,
                "kind": matched.item.kind,
                "content": matched.item.content,
                "provenance": matched.item.provenance,
                "source_ref": matched.item.source_ref,
                "updated_at": matched.item.updated_at,
            })
        })
        .collect::<Vec<_>>();
    json!({ "matches": matches })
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

    #[test]
    fn validates_memory_search_arguments_against_the_schema() {
        let config = config();
        let tool = BuiltinTool::MemorySearch;
        assert_eq!(
            parse_arguments(tool, &json!({"query": "tea"}), &config),
            Ok(Invocation::MemorySearch {
                query: "tea".to_owned(),
                limit: config.max_memory_results,
            })
        );
        assert_eq!(
            parse_arguments(tool, &json!({"query": "tea", "limit": 2}), &config),
            Ok(Invocation::MemorySearch {
                query: "tea".to_owned(),
                limit: 2,
            })
        );
        for invalid in [
            json!({}),
            json!({"query": null}),
            json!({"query": ""}),
            json!({"query": "  "}),
            json!({"query": "a".repeat(MAX_QUERY_BYTES + 1)}),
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
        assert_eq!(lookup("memory_search"), Some(BuiltinTool::MemorySearch));
        assert_eq!(lookup("load_skill"), Some(BuiltinTool::LoadSkill));
        assert!(lookup("shell").is_none());
    }

    #[test]
    fn schemas_include_the_configured_limits_in_stable_order() {
        let config = AgentLoopConfig {
            max_memory_results: 7,
            ..AgentLoopConfig::default()
        };
        let definitions = definitions(&config);
        assert_eq!(definitions.len(), 2);
        assert_eq!(definitions[0].name, MEMORY_SEARCH);
        assert_eq!(definitions[1].name, LOAD_SKILL);
        assert_eq!(
            definitions[0].input_schema["properties"]["limit"]["maximum"],
            json!(7)
        );
        assert_eq!(definitions[0].input_schema["required"], json!(["query"]));
        assert_eq!(
            definitions[1].input_schema["properties"]["scope"]["enum"],
            json!(["user", "project"])
        );
        assert_eq!(
            definitions[1].input_schema["additionalProperties"],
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
                "content",
                "kind",
                "memory_id",
                "provenance",
                "source_ref",
                "updated_at"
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
