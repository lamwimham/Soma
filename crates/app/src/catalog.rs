//! 桌面呈现层的消息目录、语言选择与伪本地化。
//!
//! 应用对外只传稳定错误码与结构化数据；文案在展示边界按 key + 命名参数渲染。首选语言
//! 按用户显式偏好、平台语言、英语回退；缺少 key 时回退英语，再退回 key 本身，绝不
//! 拼接未翻译的句子。伪本地化用于验证覆盖面与占位符完整性，不作为发布语言。

use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

pub const FALLBACK_LOCALE: &str = "en";
const MAX_SUBTAGS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CatalogError {
    #[error("locale is not a valid BCP 47 tag")]
    InvalidLocale,
    #[error("message template is malformed")]
    MalformedTemplate,
    #[error("message template is missing a required argument")]
    MissingArgument,
    #[error("message key is not defined in the fallback catalog")]
    UnknownKey,
}

/// 只校验结构与安全性；不解析区域、文字系统或语言协商细节。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Locale(String);

impl Locale {
    pub fn parse(value: &str) -> Result<Self, CatalogError> {
        let mut parts = value.split('-');
        let language = parts.next().ok_or(CatalogError::InvalidLocale)?;
        if !(2..=3).contains(&language.len())
            || !language.bytes().all(|byte| byte.is_ascii_lowercase())
        {
            return Err(CatalogError::InvalidLocale);
        }
        let mut subtags = 0;
        for part in parts {
            if part.is_empty()
                || part.len() > 8
                || !part.bytes().all(|byte| byte.is_ascii_alphanumeric())
            {
                return Err(CatalogError::InvalidLocale);
            }
            subtags += 1;
            if subtags > MAX_SUBTAGS {
                return Err(CatalogError::InvalidLocale);
            }
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 显式用户偏好优先，其次是平台语言，最后是英语。
pub fn resolve_locale(explicit: Option<&Locale>, platform: Option<&Locale>) -> Locale {
    explicit
        .or(platform)
        .cloned()
        .unwrap_or_else(|| Locale(FALLBACK_LOCALE.to_owned()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TemplatePart {
    Literal(String),
    Placeholder(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageTemplate {
    parts: Vec<TemplatePart>,
}

impl MessageTemplate {
    pub fn parse(template: &str) -> Result<Self, CatalogError> {
        let mut parts = Vec::new();
        let mut rest = template;
        while let Some(open) = rest.find('{') {
            let literal = &rest[..open];
            if !literal.is_empty() {
                parts.push(TemplatePart::Literal(literal.to_owned()));
            }
            let after_open = &rest[open + 1..];
            let close = after_open
                .find('}')
                .ok_or(CatalogError::MalformedTemplate)?;
            let name = &after_open[..close];
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
            {
                return Err(CatalogError::MalformedTemplate);
            }
            parts.push(TemplatePart::Placeholder(name.to_owned()));
            rest = &after_open[close + 1..];
        }
        if rest.contains('}') {
            return Err(CatalogError::MalformedTemplate);
        }
        if !rest.is_empty() {
            parts.push(TemplatePart::Literal(rest.to_owned()));
        }
        if parts.is_empty() {
            return Err(CatalogError::MalformedTemplate);
        }
        Ok(Self { parts })
    }

    pub fn placeholders(&self) -> BTreeSet<&str> {
        self.parts
            .iter()
            .filter_map(|part| match part {
                TemplatePart::Placeholder(name) => Some(name.as_str()),
                TemplatePart::Literal(_) => None,
            })
            .collect()
    }

    pub fn render(&self, arguments: &[(&str, &str)]) -> Result<String, CatalogError> {
        let provided: BTreeMap<&str, &str> = arguments.iter().copied().collect();
        let mut rendered = String::new();
        for part in &self.parts {
            match part {
                TemplatePart::Literal(text) => rendered.push_str(text),
                TemplatePart::Placeholder(name) => {
                    let value = provided
                        .get(name.as_str())
                        .ok_or(CatalogError::MissingArgument)?;
                    rendered.push_str(value);
                }
            }
        }
        Ok(rendered)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalog {
    locale: Locale,
    messages: BTreeMap<&'static str, MessageTemplate>,
}

impl Catalog {
    pub fn locale(&self) -> &Locale {
        &self.locale
    }

    pub fn template(&self, key: &str) -> Option<&MessageTemplate> {
        self.messages.get(key)
    }

    pub fn keys(&self) -> impl Iterator<Item = &&'static str> {
        self.messages.keys()
    }

    /// 英语是维护源语言，也是缺失 key 的回退目录。
    pub fn english() -> Self {
        let mut messages = BTreeMap::new();
        for (key, template) in ENGLISH_MESSAGES {
            messages.insert(
                *key,
                MessageTemplate::parse(template).expect("valid catalog"),
            );
        }
        Self {
            locale: Locale(FALLBACK_LOCALE.to_owned()),
            messages,
        }
    }

    /// 伪本地化：保留占位符，只给文字加标记，用于验证覆盖面和渲染。
    pub fn pseudo_localized() -> Self {
        let mut messages = BTreeMap::new();
        for (key, template) in ENGLISH_MESSAGES {
            let pseudo = format!("⟦{template}⟧");
            messages.insert(
                *key,
                MessageTemplate::parse(&pseudo).expect("valid catalog"),
            );
        }
        Self {
            locale: Locale::parse("en-XA").expect("valid pseudo locale"),
            messages,
        }
    }
}

/// 展示边界使用的翻译器：激活语言缺失时回退英语，再回退 key。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Translator {
    active: Catalog,
    fallback: Catalog,
}

impl Default for Translator {
    fn default() -> Self {
        Self::new(Catalog::english())
    }
}

impl Translator {
    pub fn new(active: Catalog) -> Self {
        Self {
            active,
            fallback: Catalog::english(),
        }
    }

    pub fn for_preference(explicit: Option<&Locale>, platform: Option<&Locale>) -> Self {
        let locale = resolve_locale(explicit, platform);
        if locale.as_str() == FALLBACK_LOCALE {
            Self::default()
        } else {
            // 当前只发布英语；非英语偏好先按英语目录运行，后续语言以独立目录接入。
            let mut catalog = Catalog::english();
            catalog.locale = locale;
            Self::new(catalog)
        }
    }

    pub fn active_locale(&self) -> &Locale {
        self.active.locale()
    }

    /// 渲染失败时返回稳定 key 或缺失参数提示，绝不返回未翻译的内部文本。
    pub fn translate(&self, key: &str, arguments: &[(&str, &str)]) -> String {
        self.translate_strict(key, arguments)
            .unwrap_or_else(|error| match error {
                CatalogError::MissingArgument => format!("{key}.missing_argument"),
                CatalogError::MalformedTemplate => format!("{key}.malformed"),
                CatalogError::UnknownKey | CatalogError::InvalidLocale => key.to_owned(),
            })
    }

    pub fn translate_strict(
        &self,
        key: &str,
        arguments: &[(&str, &str)],
    ) -> Result<String, CatalogError> {
        if let Some(template) = self.active.template(key) {
            return template.render(arguments);
        }
        if let Some(template) = self.fallback.template(key) {
            return template.render(arguments);
        }
        Err(CatalogError::UnknownKey)
    }
}

const ENGLISH_MESSAGES: &[(&str, &str)] = &[
    ("app.title", "Soma"),
    (
        "app.offline_notice",
        "The model provider is unavailable. Your input was saved for retry.",
    ),
    ("action.send", "Send"),
    ("action.retry", "Retry"),
    ("action.cancel", "Cancel"),
    ("action.approve", "Approve"),
    ("approval.prompt", "Approve this action?"),
    ("action.reject", "Reject"),
    ("action.inspect", "Inspect"),
    ("action.delete", "Delete"),
    ("conversation.empty", "Start a conversation."),
    (
        "conversation.restore_failed",
        "The saved conversation could not be restored.",
    ),
    ("conversation.restarted", "Conversation restored."),
    ("timeline.model_response", "Model response"),
    ("tool.memory_matches", "{count} memory matches"),
    ("tool.skill_loaded", "Skill loaded: {id}"),
    ("tool.result", "Tool completed."),
    ("tool.error", "Tool failed: {code}"),
    ("timeline.tool_call", "Tool call: {tool}"),
    ("timeline.tool_result", "Tool result: {outcome}"),
    ("timeline.status.cancelled", "Cancelled"),
    ("timeline.status.timed_out", "Timed out"),
    ("timeline.status.failed", "Failed"),
    ("timeline.status.completed", "Completed"),
    (
        "error.provider_unavailable",
        "The model provider is unavailable.",
    ),
    (
        "error.credential_unavailable",
        "The model credential is unavailable.",
    ),
    ("error.storage_unavailable", "Local storage is unavailable."),
    ("error.policy_denied", "The action was denied by policy."),
    (
        "error.approval_required",
        "This action requires your approval.",
    ),
    ("error.approval_rejected", "You rejected this action."),
    (
        "error.approval_expired",
        "The approval expired. Please approve again.",
    ),
    (
        "error.changed_scope",
        "The action changed and must be approved again.",
    ),
    (
        "error.stale_policy",
        "The policy changed. Please try again.",
    ),
    ("error.timeout", "The operation timed out."),
    ("error.cancelled", "The operation was cancelled."),
    (
        "error.unknown_outcome",
        "The result is unknown. Check before retrying.",
    ),
    (
        "error.audit_unavailable",
        "Audit storage is unavailable. The action was not performed.",
    ),
    ("memory.saved", "Memory item saved."),
    ("memory.deleted", "Memory item deleted."),
    ("memory.inspect_empty", "No retained memory matches."),
    ("memory.scope", "Agent-scoped memory"),
    ("skill.loaded", "Skill loaded: {id}"),
    ("skill.not_found", "No matching Skill was found."),
    (
        "skill.duplicate",
        "More than one Skill matches. Choose a scope.",
    ),
    (
        "skill.changed",
        "The Skill changed since it was discovered.",
    ),
    (
        "skill.invalid_path",
        "The Skill path is outside its source directory.",
    ),
    ("error.generic", "Something went wrong."),
    ("error.model_denied", "The model request was denied."),
    (
        "error.execution_in_progress",
        "Another response is still running.",
    ),
    ("error.round_limit", "The model reached its round limit."),
    (
        "error.context_budget",
        "The conversation is too long to send.",
    ),
    ("error.response_limit", "The model response was too large."),
    ("error.empty_reply", "The model returned an empty reply."),
    ("error.invalid_input", "The input is not valid."),
    ("status.ready", "Ready"),
    ("status.thinking", "Working..."),
    ("ui.timeline_empty", "No messages yet."),
    ("ui.memory_placeholder", "Search retained memory"),
    ("ui.memory_capture_placeholder", "Save a memory item"),
    ("ui.skill_empty", "No skills discovered."),
    ("ui.memory_empty", "No retained memory matches."),
    (
        "ui.memory_saved_hint",
        "Memory saved. It is scoped to this agent.",
    ),
    ("ui.retry_hint", "Retry the last failed turn."),
    ("a11y.send", "Send message"),
    ("a11y.timeline", "Activity timeline"),
    ("a11y.memory_list", "Retained memory list"),
    ("a11y.skill_list", "Available skills"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_locale_from_preference_then_platform_then_english() {
        let explicit = Locale::parse("fr-CA").unwrap();
        let platform = Locale::parse("de-DE").unwrap();
        assert_eq!(resolve_locale(Some(&explicit), Some(&platform)), explicit);
        assert_eq!(resolve_locale(None, Some(&platform)), platform);
        assert_eq!(resolve_locale(None, None).as_str(), FALLBACK_LOCALE);
        assert!(Locale::parse("").is_err());
        assert!(Locale::parse("e").is_err());
        assert!(Locale::parse("EN-us").is_err());
        assert!(Locale::parse("en-").is_err());
        assert!(Locale::parse("en-a-b-c-d-e").is_err());
        assert!(Locale::parse("en-XA").is_ok());
    }

    #[test]
    fn renders_named_arguments_and_rejects_missing_ones() {
        let template = MessageTemplate::parse("Tool call: {tool} ({count})").unwrap();
        assert_eq!(
            template
                .render(&[("tool", "memory_search"), ("count", "1")])
                .unwrap(),
            "Tool call: memory_search (1)"
        );
        assert_eq!(
            template.render(&[("tool", "memory_search")]),
            Err(CatalogError::MissingArgument)
        );
        assert_eq!(
            MessageTemplate::parse("broken {tool"),
            Err(CatalogError::MalformedTemplate)
        );
        assert_eq!(
            MessageTemplate::parse("broken tool}"),
            Err(CatalogError::MalformedTemplate)
        );
        assert_eq!(
            MessageTemplate::parse("bad {Tool}"),
            Err(CatalogError::MalformedTemplate)
        );
    }

    #[test]
    fn falls_back_to_english_then_to_the_key() {
        let mut catalog = Catalog::english();
        catalog.messages.remove("memory.saved");
        let translator = Translator::new(catalog);
        assert_eq!(
            translator.translate("memory.saved", &[]),
            "Memory item saved."
        );
        assert_eq!(
            translator.translate("does.not.exist", &[]),
            "does.not.exist"
        );
        assert_eq!(
            translator.translate_strict("does.not.exist", &[]),
            Err(CatalogError::UnknownKey)
        );
    }

    #[test]
    fn pseudo_locale_covers_every_key_and_preserves_placeholders() {
        let english = Catalog::english();
        let pseudo = Catalog::pseudo_localized();
        assert_eq!(
            english.keys().collect::<Vec<_>>(),
            pseudo.keys().collect::<Vec<_>>()
        );
        for key in english.keys() {
            let english_template = english.template(key).unwrap();
            let pseudo_template = pseudo.template(key).unwrap();
            assert_eq!(
                english_template.placeholders(),
                pseudo_template.placeholders(),
                "{key}"
            );
            if english_template.placeholders().is_empty() {
                let english_message = english_template.render(&[]).unwrap();
                let pseudo_message = pseudo_template.render(&[]).unwrap();
                assert_ne!(english_message, pseudo_message, "{key}");
                assert!(pseudo_message.starts_with('⟦'), "{key}");
            } else {
                assert!(pseudo_template.render(&[]).is_err(), "{key}");
            }
        }
        assert_eq!(pseudo.locale().as_str(), "en-XA");
        assert_ne!(
            pseudo.template("app.title").unwrap().placeholders(),
            BTreeSet::from(["x"])
        );
    }

    #[test]
    fn unsupported_locale_keeps_english_messages_with_requested_tag() {
        let platform = Locale::parse("de-DE").unwrap();
        let translator = Translator::for_preference(None, Some(&platform));
        assert_eq!(translator.active_locale().as_str(), "de-DE");
        assert_eq!(translator.translate("app.title", &[]), "Soma");
    }

    #[test]
    fn every_catalog_key_renders_or_reports_its_missing_arguments() {
        let translator = Translator::default();
        let catalog = Catalog::english();
        for key in catalog.keys() {
            let placeholders = catalog.template(key).unwrap().placeholders();
            let arguments = placeholders
                .iter()
                .map(|name| (*name, "example"))
                .collect::<Vec<_>>();
            let rendered = translator.translate(key, &arguments);
            assert!(!rendered.is_empty(), "{key}");
            assert!(!rendered.starts_with("error."), "{key}");
        }
    }
}
