//! 用户 hook 配置：读取、校验、合并三层 settings，并以内容哈希对项目共享文件做信任门控。
//!
//! 来源按优先级从低到高：用户数据目录 `settings.json`、项目 `.soma/settings.json`、
//! 项目本地 `.soma/settings.local.json`。项目层文件只有在用户确认信任其当前内容哈希后才会
//! 产出可运行 hook；文件任何改动都会使既有信任失效。配置问题只产生诊断并跳过受影响的层或
//! 条目，不会让宿主崩溃。

use std::collections::HashSet;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use agent_core::audit::AuditHookHandlerKind;
use agent_core::hook::HookPoint;
use agent_core::security::HttpsEndpoint;
use agent_plugin_sdk::manifest::{PluginCapability, PluginManifest};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// 单个设置文件允许的最大字节数；超过时整层跳过并给出诊断。
pub const MAX_HOOK_CONFIG_FILE_BYTES: usize = 128 * 1024;
/// 每个事件合并后允许的最大条目数。
pub const MAX_HOOKS_PER_EVENT: usize = 32;
/// 单个 hook 允许的最大参数个数。
pub const MAX_HOOK_ARGS: usize = 64;
/// 缺省超时（毫秒）。
pub const DEFAULT_HOOK_TIMEOUT_MS: u64 = 30_000;
/// 超时上限（毫秒）；更大的值按上限截断。
pub const MAX_HOOK_TIMEOUT_MS: u64 = 120_000;

const MAX_HOOK_NAME_BYTES: usize = 64;
const MAX_HOOK_MATCHER_BYTES: usize = 128;
const MAX_COMMAND_BYTES: usize = 4096;
const MAX_ARG_BYTES: usize = 4096;
const USER_SETTINGS_FILE: &str = "settings.json";
const PROJECT_DIRECTORY: &str = ".soma";
const PROJECT_SETTINGS_FILE: &str = "settings.json";
const LOCAL_SETTINGS_FILE: &str = "settings.local.json";
const TRUST_STORE_FILE: &str = "hook_trust.json";

/// 配置问题的稳定诊断码。
pub const HOOK_CONFIG_UNREADABLE: &str = "hook_config_unreadable";
pub const HOOK_CONFIG_INVALID: &str = "hook_config_invalid";
pub const HOOK_CONFIG_TOO_LARGE: &str = "hook_config_too_large";
pub const HOOK_UNTRUSTED: &str = "hook_untrusted";
/// 插件 hooks 文件中的条目未被清单能力覆盖时使用的稳定跳过码。
pub const HOOK_UNDECLARED: &str = "hook_undeclared";

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum HookConfigError {
    #[error("project hook settings were not found")]
    MissingProjectSettings,
    #[error("project hook settings could not be read")]
    Unreadable,
    #[error("hook trust store is invalid")]
    InvalidTrustStore,
    #[error("hook trust store could not be saved")]
    SaveFailed,
}

/// 配置来源层；`User` 与 `Local` 属于用户自己的文件，不经过项目信任门。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookLayer {
    User,
    Project,
    Local,
    Plugin,
}

/// Phase 2 支持的 hook 事件；与核心 `HookPoint` 一一对应。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HookEvent {
    UserPromptSubmit,
    PreToolUse,
    PostToolUse,
    Stop,
}

impl HookEvent {
    pub const ALL: [HookEvent; 4] = [
        Self::UserPromptSubmit,
        Self::PreToolUse,
        Self::PostToolUse,
        Self::Stop,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserPromptSubmit => "UserPromptSubmit",
            Self::PreToolUse => "PreToolUse",
            Self::PostToolUse => "PostToolUse",
            Self::Stop => "Stop",
        }
    }

    pub fn hook_point(self) -> HookPoint {
        match self {
            Self::UserPromptSubmit => HookPoint::UserPromptSubmit,
            Self::PreToolUse => HookPoint::PreToolUse,
            Self::PostToolUse => HookPoint::PostToolUse,
            Self::Stop => HookPoint::Stop,
        }
    }

    fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|event| event.as_str() == name)
    }

    pub(crate) fn index(self) -> usize {
        match self {
            Self::UserPromptSubmit => 0,
            Self::PreToolUse => 1,
            Self::PostToolUse => 2,
            Self::Stop => 3,
        }
    }
}

/// 支持的处理器种类；未知处理器类型在解析阶段即被拒绝。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum HookHandler {
    Command {
        command: String,
        #[serde(default)]
        args: Vec<String>,
    },
    /// 向声明的 HTTPS 端点 POST 投影后的事件 JSON；端点必须为绝对 HTTPS URL。
    Http { endpoint: String },
}

impl HookHandler {
    pub(crate) fn kind(&self) -> AuditHookHandlerKind {
        match self {
            Self::Command { .. } => AuditHookHandlerKind::Command,
            Self::Http { .. } => AuditHookHandlerKind::Http,
        }
    }
}

/// 一条已校验并通过信任门的可运行 hook 配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserHookConfig {
    pub event: HookEvent,
    pub layer: HookLayer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matcher: Option<String>,
    pub handler: HookHandler,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookDiagnostic {
    pub layer: HookLayer,
    pub code: &'static str,
    pub message: String,
}

/// 因信任门未注册的 hook 条目；宿主据此写入 `Skipped` 审计记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedHook {
    pub event: HookEvent,
    pub layer: HookLayer,
    pub name: Option<String>,
    pub code: &'static str,
    pub handler: AuditHookHandlerKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookLoadOutcome {
    pub hooks: Vec<UserHookConfig>,
    pub diagnostics: Vec<HookDiagnostic>,
    pub skipped: Vec<SkippedHook>,
}

/// 信任记录：项目设置文件的规范路径 + 其内容 SHA-256。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookTrustEntry {
    pub path: PathBuf,
    pub sha256: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct HookTrustStore {
    #[serde(default)]
    trusted: Vec<HookTrustEntry>,
}

#[derive(Debug, Deserialize)]
struct RawSettingsFile {
    #[serde(default)]
    hooks: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHookEntry {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    matcher: Option<String>,
    handler: HookHandler,
    #[serde(default)]
    timeout_ms: Option<u64>,
}

pub fn user_settings_path(data_directory: &Path) -> PathBuf {
    data_directory.join(USER_SETTINGS_FILE)
}

pub fn project_settings_path(project_directory: &Path) -> PathBuf {
    project_directory
        .join(PROJECT_DIRECTORY)
        .join(PROJECT_SETTINGS_FILE)
}

pub fn local_settings_path(project_directory: &Path) -> PathBuf {
    project_directory
        .join(PROJECT_DIRECTORY)
        .join(LOCAL_SETTINGS_FILE)
}

/// 读取三层配置并返回可运行 hook 与诊断；永不失败（读取/解析问题都进入诊断）。
pub fn load_user_hooks(data_directory: &Path, project_directory: Option<&Path>) -> HookLoadOutcome {
    let mut outcome = HookLoadOutcome::default();
    let mut layers = vec![(HookLayer::User, user_settings_path(data_directory))];
    if let Some(project) = project_directory {
        layers.push((HookLayer::Project, project_settings_path(project)));
        layers.push((HookLayer::Local, local_settings_path(project)));
    }
    let mut merged: [Vec<UserHookConfig>; 4] = std::array::from_fn(|_| Vec::new());

    for (layer, path) in layers {
        let body = match read_bounded(&path, MAX_HOOK_CONFIG_FILE_BYTES) {
            Ok(Some(body)) => body,
            Ok(None) => continue,
            Err(ReadError::TooLarge) => {
                outcome.diagnostics.push(HookDiagnostic {
                    layer,
                    code: HOOK_CONFIG_TOO_LARGE,
                    message: format!(
                        "{layer:?} hook settings exceed {MAX_HOOK_CONFIG_FILE_BYTES} bytes"
                    ),
                });
                continue;
            }
            Err(ReadError::Unreadable) => {
                outcome.diagnostics.push(HookDiagnostic {
                    layer,
                    code: HOOK_CONFIG_UNREADABLE,
                    message: format!("{layer:?} hook settings could not be read"),
                });
                continue;
            }
        };
        let settings: RawSettingsFile = match serde_json::from_slice(&body) {
            Ok(settings) => settings,
            Err(_) => {
                outcome.diagnostics.push(HookDiagnostic {
                    layer,
                    code: HOOK_CONFIG_INVALID,
                    message: format!("{layer:?} hook settings are not a valid JSON settings file"),
                });
                continue;
            }
        };
        let Some(raw_hooks) = settings.hooks else {
            continue;
        };
        if layer == HookLayer::Project && !is_project_settings_trusted(data_directory, &path, &body)
        {
            report_untrusted_entries(&raw_hooks, &mut outcome.diagnostics, &mut outcome.skipped);
            continue;
        }
        merge_layer(layer, &raw_hooks, &mut merged, &mut outcome.diagnostics);
    }

    for slot in merged {
        outcome.hooks.extend(slot);
    }
    outcome
}

/// 读取插件清单声明的 hooks 文件并按清单能力过滤；未声明的条目不注册，进入 skipped。
pub fn load_plugin_hooks(plugin_directory: &Path, manifest: &PluginManifest) -> HookLoadOutcome {
    let mut outcome = HookLoadOutcome::default();
    let Some(reference) = manifest.hooks.as_deref() else {
        return outcome;
    };
    let path = match resolve_plugin_hooks_path(plugin_directory, reference) {
        Ok(path) => path,
        Err(PluginHookPath::Escapes) => {
            outcome.diagnostics.push(invalid_diagnostic(
                HookLayer::Plugin,
                format!("plugin hook file {reference:?} must stay inside the plugin directory"),
            ));
            return outcome;
        }
        Err(PluginHookPath::Missing) => {
            outcome.diagnostics.push(HookDiagnostic {
                layer: HookLayer::Plugin,
                code: HOOK_CONFIG_UNREADABLE,
                message: format!("plugin hook file {reference:?} could not be read"),
            });
            return outcome;
        }
    };
    let body = match read_bounded(&path, MAX_HOOK_CONFIG_FILE_BYTES) {
        Ok(Some(body)) => body,
        Ok(None) => return outcome,
        Err(ReadError::TooLarge) => {
            outcome.diagnostics.push(HookDiagnostic {
                layer: HookLayer::Plugin,
                code: HOOK_CONFIG_TOO_LARGE,
                message: format!("plugin hook file exceeds {MAX_HOOK_CONFIG_FILE_BYTES} bytes"),
            });
            return outcome;
        }
        Err(ReadError::Unreadable) => {
            outcome.diagnostics.push(HookDiagnostic {
                layer: HookLayer::Plugin,
                code: HOOK_CONFIG_UNREADABLE,
                message: "plugin hook file could not be read".to_owned(),
            });
            return outcome;
        }
    };
    let settings: RawSettingsFile = match serde_json::from_slice(&body) {
        Ok(settings) => settings,
        Err(_) => {
            outcome.diagnostics.push(invalid_diagnostic(
                HookLayer::Plugin,
                "plugin hook file is not a valid JSON settings file".to_owned(),
            ));
            return outcome;
        }
    };
    let Some(raw_hooks) = settings.hooks else {
        return outcome;
    };
    let mut merged: [Vec<UserHookConfig>; 4] = std::array::from_fn(|_| Vec::new());
    merge_entries(
        HookLayer::Plugin,
        &raw_hooks,
        Some(&manifest.capabilities),
        &mut merged,
        &mut outcome.diagnostics,
        &mut outcome.skipped,
    );
    for slot in merged {
        outcome.hooks.extend(slot);
    }
    outcome
}

enum PluginHookPath {
    Escapes,
    Missing,
}

fn resolve_plugin_hooks_path(
    plugin_directory: &Path,
    reference: &str,
) -> Result<PathBuf, PluginHookPath> {
    let relative = Path::new(reference);
    let lexical_inside = !reference.is_empty()
        && !relative.is_absolute()
        && relative
            .components()
            .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
        && relative
            .components()
            .any(|component| matches!(component, Component::Normal(_)));
    if !lexical_inside {
        return Err(PluginHookPath::Escapes);
    }
    let root = std::fs::canonicalize(plugin_directory).map_err(|_| PluginHookPath::Missing)?;
    let resolved = std::fs::canonicalize(plugin_directory.join(relative))
        .map_err(|_| PluginHookPath::Missing)?;
    if !resolved.starts_with(&root) {
        return Err(PluginHookPath::Escapes);
    }
    Ok(resolved)
}

fn event_capability(event: HookEvent) -> PluginCapability {
    match event {
        HookEvent::UserPromptSubmit => PluginCapability::HookUserPromptSubmit,
        HookEvent::PreToolUse => PluginCapability::HookPreToolUse,
        HookEvent::PostToolUse => PluginCapability::HookPostToolUse,
        HookEvent::Stop => PluginCapability::HookStop,
    }
}

/// 处理器种类由清单能力覆盖：命令处理器需要进程启动能力，http 处理器需要出站网络能力。
fn handler_capability(handler: &HookHandler) -> PluginCapability {
    match handler {
        HookHandler::Command { .. } => PluginCapability::ProcessSpawn,
        HookHandler::Http { .. } => PluginCapability::NetworkOutbound,
    }
}

/// 记录用户对项目设置文件当前内容的信任；内容一经改动，旧记录自动失效。
pub fn confirm_project_trust(
    data_directory: &Path,
    project_directory: &Path,
) -> Result<HookTrustEntry, HookConfigError> {
    let settings_path = project_settings_path(project_directory);
    let body = match std::fs::read(&settings_path) {
        Ok(body) => body,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(HookConfigError::MissingProjectSettings)
        }
        Err(_) => return Err(HookConfigError::Unreadable),
    };
    let mut store = read_trust_store_strict(data_directory)?;
    let entry = HookTrustEntry {
        path: canonical_settings_path(&settings_path),
        sha256: sha256_hex(&body),
    };
    if let Some(existing) = store
        .trusted
        .iter_mut()
        .find(|existing| existing.path == entry.path)
    {
        *existing = entry.clone();
    } else {
        store.trusted.push(entry.clone());
    }
    write_trust_store(data_directory, &store)?;
    Ok(entry)
}

/// 撤销对某个项目设置文件的信任记录。
pub fn revoke_project_trust(
    data_directory: &Path,
    project_directory: &Path,
) -> Result<(), HookConfigError> {
    let settings_path = project_settings_path(project_directory);
    let mut store = read_trust_store_strict(data_directory)?;
    let path = canonical_settings_path(&settings_path);
    let before = store.trusted.len();
    store.trusted.retain(|entry| entry.path != path);
    if store.trusted.len() != before {
        write_trust_store(data_directory, &store)?;
    }
    Ok(())
}

enum ReadError {
    TooLarge,
    Unreadable,
}

fn read_bounded(path: &Path, max_bytes: usize) -> Result<Option<Vec<u8>>, ReadError> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(ReadError::Unreadable),
    };
    let mut body = Vec::new();
    file.take(max_bytes as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|_| ReadError::Unreadable)?;
    if body.len() > max_bytes {
        Err(ReadError::TooLarge)
    } else {
        Ok(Some(body))
    }
}

fn is_project_settings_trusted(data_directory: &Path, settings_path: &Path, body: &[u8]) -> bool {
    let path = canonical_settings_path(settings_path);
    let hash = sha256_hex(body);
    read_trust_store(data_directory)
        .trusted
        .iter()
        .any(|entry| entry.path == path && entry.sha256 == hash)
}

fn report_untrusted_entries(
    raw_hooks: &serde_json::Map<String, serde_json::Value>,
    diagnostics: &mut Vec<HookDiagnostic>,
    skipped: &mut Vec<SkippedHook>,
) {
    for (key, value) in raw_hooks {
        let Some(event) = HookEvent::parse(key) else {
            continue;
        };
        let Some(entries) = value.as_array() else {
            continue;
        };
        for (index, entry) in entries.iter().enumerate() {
            let name = entry
                .get("name")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            let label = name
                .as_deref()
                .map(|name| format!(" {name:?}"))
                .unwrap_or_default();
            diagnostics.push(HookDiagnostic {
                layer: HookLayer::Project,
                code: HOOK_UNTRUSTED,
                message: format!(
                    "project hook{label} {}[{index}] is untrusted; confirm trust for this file content",
                    event.as_str()
                ),
            });
            skipped.push(SkippedHook {
                event,
                layer: HookLayer::Project,
                name,
                code: HOOK_UNTRUSTED,
                handler: raw_handler_kind(entry),
            });
        }
    }
}

fn merge_layer(
    layer: HookLayer,
    raw_hooks: &serde_json::Map<String, serde_json::Value>,
    merged: &mut [Vec<UserHookConfig>; 4],
    diagnostics: &mut Vec<HookDiagnostic>,
) {
    let mut skipped = Vec::new();
    merge_entries(layer, raw_hooks, None, merged, diagnostics, &mut skipped);
}

fn merge_entries(
    layer: HookLayer,
    raw_hooks: &serde_json::Map<String, serde_json::Value>,
    allowed: Option<&[PluginCapability]>,
    merged: &mut [Vec<UserHookConfig>; 4],
    diagnostics: &mut Vec<HookDiagnostic>,
    skipped: &mut Vec<SkippedHook>,
) {
    for (key, value) in raw_hooks {
        let Some(event) = HookEvent::parse(key) else {
            diagnostics.push(invalid_diagnostic(
                layer,
                format!("unknown hook event {key:?}"),
            ));
            continue;
        };
        let Some(entries) = value.as_array() else {
            diagnostics.push(invalid_diagnostic(
                layer,
                format!("hooks.{} must be an array", event.as_str()),
            ));
            continue;
        };
        let slot = &mut merged[event.index()];
        let mut layer_names = HashSet::new();
        for (index, value) in entries.iter().enumerate() {
            let raw: RawHookEntry = match serde_json::from_value(value.clone()) {
                Ok(raw) => raw,
                Err(_) => {
                    diagnostics.push(invalid_diagnostic(
                        layer,
                        format!("hook {}[{index}] is invalid", event.as_str()),
                    ));
                    continue;
                }
            };
            let Some(config) = validate_entry(layer, event, raw, index, diagnostics) else {
                continue;
            };
            if let Some(capabilities) = allowed {
                if !capabilities.contains(&event_capability(event))
                    || !capabilities.contains(&handler_capability(&config.handler))
                {
                    diagnostics.push(HookDiagnostic {
                        layer,
                        code: HOOK_UNDECLARED,
                        message: format!(
                            "hook {}[{index}] is not covered by the manifest capabilities",
                            event.as_str()
                        ),
                    });
                    skipped.push(SkippedHook {
                        event,
                        layer,
                        name: config.name.clone(),
                        code: HOOK_UNDECLARED,
                        handler: config.handler.kind(),
                    });
                    continue;
                }
            }
            if let Some(name) = &config.name {
                if !layer_names.insert(name.clone()) {
                    diagnostics.push(invalid_diagnostic(
                        layer,
                        format!("duplicate hook name {name:?} for {}", event.as_str()),
                    ));
                    continue;
                }
                if let Some(existing) = slot
                    .iter()
                    .position(|entry| entry.name.as_deref() == Some(name.as_str()))
                {
                    slot[existing] = config;
                    continue;
                }
            }
            if slot.len() >= MAX_HOOKS_PER_EVENT {
                diagnostics.push(invalid_diagnostic(
                    layer,
                    format!("too many hooks for {}", event.as_str()),
                ));
                continue;
            }
            slot.push(config);
        }
    }
}

fn validate_entry(
    layer: HookLayer,
    event: HookEvent,
    raw: RawHookEntry,
    index: usize,
    diagnostics: &mut Vec<HookDiagnostic>,
) -> Option<UserHookConfig> {
    let reject = |diagnostics: &mut Vec<HookDiagnostic>, reason: &str| {
        diagnostics.push(invalid_diagnostic(
            layer,
            format!("hook {}[{index}] {reason}", event.as_str()),
        ));
        None
    };
    let name = match raw.name {
        Some(name) => {
            let trimmed = name.trim();
            if trimmed.is_empty() || trimmed.len() > MAX_HOOK_NAME_BYTES {
                return reject(
                    diagnostics,
                    &format!("name must be 1..={MAX_HOOK_NAME_BYTES} bytes"),
                );
            }
            Some(trimmed.to_owned())
        }
        None => None,
    };
    let matcher = match raw.matcher {
        Some(matcher) => {
            if matcher.len() > MAX_HOOK_MATCHER_BYTES {
                return reject(
                    diagnostics,
                    &format!("matcher exceeds {MAX_HOOK_MATCHER_BYTES} bytes"),
                );
            }
            let trimmed = matcher.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        None => None,
    };
    let timeout_ms = match raw.timeout_ms {
        None => DEFAULT_HOOK_TIMEOUT_MS,
        Some(0) => return reject(diagnostics, "timeout_ms must be positive"),
        Some(value) => value.min(MAX_HOOK_TIMEOUT_MS),
    };
    let handler = match raw.handler {
        HookHandler::Command { command, args } => {
            let command = command.trim().to_owned();
            if command.is_empty() || command.len() > MAX_COMMAND_BYTES {
                return reject(
                    diagnostics,
                    &format!("command must be 1..={MAX_COMMAND_BYTES} bytes"),
                );
            }
            if args.len() > MAX_HOOK_ARGS {
                return reject(diagnostics, &format!("args exceed {MAX_HOOK_ARGS} entries"));
            }
            if args.iter().any(|arg| arg.len() > MAX_ARG_BYTES) {
                return reject(
                    diagnostics,
                    &format!("argument exceeds {MAX_ARG_BYTES} bytes"),
                );
            }
            HookHandler::Command { command, args }
        }
        HookHandler::Http { endpoint } => {
            let endpoint = endpoint.trim();
            if HttpsEndpoint::try_from(endpoint).is_err() {
                return reject(diagnostics, "http endpoint must be an absolute https URL");
            }
            HookHandler::Http {
                endpoint: endpoint.to_owned(),
            }
        }
    };
    Some(UserHookConfig {
        event,
        layer,
        name,
        matcher,
        handler,
        timeout_ms,
    })
}

/// 从未校验的原始条目读取处理器种类，仅用于跳过审计的 handler 字段。
fn raw_handler_kind(entry: &serde_json::Value) -> AuditHookHandlerKind {
    match entry
        .get("handler")
        .and_then(|handler| handler.get("type"))
        .and_then(serde_json::Value::as_str)
    {
        Some("http") => AuditHookHandlerKind::Http,
        _ => AuditHookHandlerKind::Command,
    }
}

fn invalid_diagnostic(layer: HookLayer, message: String) -> HookDiagnostic {
    HookDiagnostic {
        layer,
        code: HOOK_CONFIG_INVALID,
        message,
    }
}

fn read_trust_store(data_directory: &Path) -> HookTrustStore {
    let path = data_directory.join(TRUST_STORE_FILE);
    std::fs::read(&path)
        .ok()
        .and_then(|body| serde_json::from_slice::<HookTrustStore>(&body).ok())
        .unwrap_or_default()
}

fn read_trust_store_strict(data_directory: &Path) -> Result<HookTrustStore, HookConfigError> {
    let path = data_directory.join(TRUST_STORE_FILE);
    match std::fs::read(&path) {
        Ok(body) => serde_json::from_slice(&body).map_err(|_| HookConfigError::InvalidTrustStore),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(HookTrustStore::default()),
        Err(_) => Err(HookConfigError::InvalidTrustStore),
    }
}

fn write_trust_store(data_directory: &Path, store: &HookTrustStore) -> Result<(), HookConfigError> {
    std::fs::create_dir_all(data_directory).map_err(|_| HookConfigError::SaveFailed)?;
    let body = serde_json::to_vec_pretty(store).map_err(|_| HookConfigError::SaveFailed)?;
    let temporary = data_directory.join(format!(".hook-trust-{}.tmp", uuid::Uuid::now_v7()));
    std::fs::write(&temporary, body).map_err(|_| HookConfigError::SaveFailed)?;
    std::fs::rename(&temporary, data_directory.join(TRUST_STORE_FILE))
        .map_err(|_| HookConfigError::SaveFailed)
}

fn canonical_settings_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return canonical;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
        if let Ok(parent) = std::fs::canonicalize(parent) {
            return parent.join(name);
        }
    }
    path.to_path_buf()
}

fn sha256_hex(body: &[u8]) -> String {
    Sha256::digest(body)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "soma-hook-config-{label}-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_json(path: &Path, value: &Value) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
    }

    fn entry(name: Option<&str>, command: &str) -> Value {
        let mut value = json!({
            "handler": {"type": "command", "command": command, "args": ["--flag"]}
        });
        if let Some(name) = name {
            value["name"] = json!(name);
        }
        value
    }

    fn command_of(config: &UserHookConfig) -> &str {
        match &config.handler {
            HookHandler::Command { command, .. } => command,
            HookHandler::Http { .. } => panic!("expected a command hook"),
        }
    }

    #[test]
    fn merges_layers_with_named_replacement_and_unnamed_append() {
        let data = TempDir::new("data");
        let project = TempDir::new("project");
        write_json(
            &user_settings_path(data.path()),
            &json!({"hooks": {
                "PreToolUse": [entry(Some("lint"), "user-lint"), entry(None, "user-unnamed")],
                "Stop": [entry(None, "user-stop")],
            }}),
        );
        write_json(
            &project_settings_path(project.path()),
            &json!({"hooks": {
                "PreToolUse": [entry(Some("lint"), "project-lint"), entry(None, "project-unnamed")],
            }}),
        );
        write_json(
            &local_settings_path(project.path()),
            &json!({"hooks": {
                "PreToolUse": [entry(Some("lint"), "local-lint"), entry(None, "local-unnamed")],
            }}),
        );
        confirm_project_trust(data.path(), project.path()).unwrap();

        let outcome = load_user_hooks(data.path(), Some(project.path()));
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let commands: Vec<_> = outcome.hooks.iter().map(command_of).collect();
        assert_eq!(
            commands,
            [
                "local-lint",
                "user-unnamed",
                "project-unnamed",
                "local-unnamed",
                "user-stop"
            ]
        );
        let layers: Vec<_> = outcome.hooks.iter().map(|hook| hook.layer).collect();
        assert_eq!(
            layers,
            [
                HookLayer::Local,
                HookLayer::User,
                HookLayer::Project,
                HookLayer::Local,
                HookLayer::User
            ]
        );
        assert_eq!(outcome.hooks[0].name.as_deref(), Some("lint"));
        assert_eq!(outcome.hooks[0].event, HookEvent::PreToolUse);
        assert_eq!(outcome.hooks[4].event, HookEvent::Stop);
        assert_eq!(outcome.hooks[0].timeout_ms, DEFAULT_HOOK_TIMEOUT_MS);
        match &outcome.hooks[0].handler {
            HookHandler::Command { args, .. } => assert_eq!(args, &["--flag".to_owned()]),
            HookHandler::Http { .. } => panic!("expected a command hook"),
        }
    }

    #[test]
    fn invalid_json_disables_only_affected_layer() {
        let data = TempDir::new("data");
        let project = TempDir::new("project");
        std::fs::write(user_settings_path(data.path()), b"not json").unwrap();
        write_json(
            &project_settings_path(project.path()),
            &json!({"hooks": {"PreToolUse": [entry(None, "project-cmd")]}}),
        );
        write_json(
            &local_settings_path(project.path()),
            &json!({"hooks": {"Stop": [entry(None, "local-stop")]}}),
        );
        confirm_project_trust(data.path(), project.path()).unwrap();

        let outcome = load_user_hooks(data.path(), Some(project.path()));
        let commands: Vec<_> = outcome.hooks.iter().map(command_of).collect();
        assert_eq!(commands, ["project-cmd", "local-stop"]);
        assert_eq!(outcome.diagnostics.len(), 1);
        assert_eq!(outcome.diagnostics[0].layer, HookLayer::User);
        assert_eq!(outcome.diagnostics[0].code, HOOK_CONFIG_INVALID);
    }

    #[test]
    fn unknown_events_and_invalid_entries_are_skipped_with_diagnostics() {
        let data = TempDir::new("data");
        write_json(
            &user_settings_path(data.path()),
            &json!({"hooks": {
                "PreToolUse": [
                    entry(Some("ok"), "ok-cmd"),
                    {"handler": {"type": "http", "url": "https://example.com/hook"}},
                    {"handler": {"type": "command", "command": ""}},
                    {"handler": {"type": "command", "command": "zero"}, "timeout_ms": 0},
                    {"handler": {"type": "command", "command": 7}},
                ],
                "BogusEvent": [entry(None, "ignored")],
                "PostToolUse": [{"handler": {"type": "command", "command": "obs"}}],
                "Stop": {"not": "an array"},
            }}),
        );

        let outcome = load_user_hooks(data.path(), None);
        let commands: Vec<_> = outcome.hooks.iter().map(command_of).collect();
        assert_eq!(commands, ["ok-cmd", "obs"]);
        assert!(outcome
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code == HOOK_CONFIG_INVALID));
        assert_eq!(outcome.diagnostics.len(), 6);
        assert!(outcome
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("unknown hook event")));
        assert!(outcome
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("hooks.Stop must be an array")));
    }

    #[test]
    fn timeout_defaults_caps_and_custom_value() {
        let data = TempDir::new("data");
        write_json(
            &user_settings_path(data.path()),
            &json!({"hooks": {
                "PreToolUse": [
                    entry(None, "default"),
                    {"handler": {"type": "command", "command": "capped"}, "timeout_ms": 999_999},
                    {"handler": {"type": "command", "command": "custom"}, "timeout_ms": 2_500},
                ],
            }}),
        );

        let outcome = load_user_hooks(data.path(), None);
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let timeouts: Vec<_> = outcome.hooks.iter().map(|hook| hook.timeout_ms).collect();
        assert_eq!(
            timeouts,
            [DEFAULT_HOOK_TIMEOUT_MS, MAX_HOOK_TIMEOUT_MS, 2_500]
        );
    }

    #[test]
    fn oversized_file_is_skipped_with_diagnostic() {
        let data = TempDir::new("data");
        let prefix = br#"{"hooks":{"Stop":[]}}"#;
        let mut body = prefix.to_vec();
        body.resize(MAX_HOOK_CONFIG_FILE_BYTES + 1, b' ');
        std::fs::write(user_settings_path(data.path()), body).unwrap();

        let outcome = load_user_hooks(data.path(), None);
        assert!(outcome.hooks.is_empty());
        assert_eq!(outcome.diagnostics.len(), 1);
        assert_eq!(outcome.diagnostics[0].layer, HookLayer::User);
        assert_eq!(outcome.diagnostics[0].code, HOOK_CONFIG_TOO_LARGE);
    }

    #[test]
    fn project_hooks_require_trust_and_content_change_revokes_it() {
        let data = TempDir::new("data");
        let project = TempDir::new("project");
        let settings = project_settings_path(project.path());
        write_json(
            &settings,
            &json!({"hooks": {"PreToolUse": [entry(Some("guard"), "project-cmd")]}}),
        );

        let untrusted = load_user_hooks(data.path(), Some(project.path()));
        assert!(untrusted.hooks.is_empty());
        assert_eq!(untrusted.diagnostics.len(), 1);
        assert_eq!(untrusted.diagnostics[0].layer, HookLayer::Project);
        assert_eq!(untrusted.diagnostics[0].code, HOOK_UNTRUSTED);
        assert!(untrusted.diagnostics[0].message.contains("guard"));
        assert!(untrusted.diagnostics[0].message.contains("untrusted"));
        assert_eq!(
            untrusted.skipped,
            vec![SkippedHook {
                event: HookEvent::PreToolUse,
                layer: HookLayer::Project,
                name: Some("guard".to_owned()),
                code: HOOK_UNTRUSTED,
                handler: AuditHookHandlerKind::Command,
            }]
        );

        let first = confirm_project_trust(data.path(), project.path()).unwrap();
        assert_eq!(first.sha256.len(), 64);
        assert!(first.sha256.chars().all(|c| c.is_ascii_hexdigit()));
        let trusted = load_user_hooks(data.path(), Some(project.path()));
        assert!(trusted.diagnostics.is_empty(), "{:?}", trusted.diagnostics);
        let commands: Vec<_> = trusted.hooks.iter().map(command_of).collect();
        assert_eq!(commands, ["project-cmd"]);

        // 文件内容变化后旧哈希失效。
        write_json(
            &settings,
            &json!({"hooks": {"PreToolUse": [entry(Some("guard"), "project-cmd-v2")]}}),
        );
        let changed = load_user_hooks(data.path(), Some(project.path()));
        assert!(changed.hooks.is_empty());
        assert_eq!(changed.diagnostics.len(), 1);
        assert_eq!(changed.diagnostics[0].code, HOOK_UNTRUSTED);

        let second = confirm_project_trust(data.path(), project.path()).unwrap();
        assert_ne!(first.sha256, second.sha256);
        let retrusted = load_user_hooks(data.path(), Some(project.path()));
        let commands: Vec<_> = retrusted.hooks.iter().map(command_of).collect();
        assert_eq!(commands, ["project-cmd-v2"]);

        revoke_project_trust(data.path(), project.path()).unwrap();
        let revoked = load_user_hooks(data.path(), Some(project.path()));
        assert!(revoked.hooks.is_empty());
        assert_eq!(revoked.diagnostics[0].code, HOOK_UNTRUSTED);
    }

    #[test]
    fn confirm_missing_project_settings_is_an_error() {
        let data = TempDir::new("data");
        let project = TempDir::new("project");
        assert_eq!(
            confirm_project_trust(data.path(), project.path()),
            Err(HookConfigError::MissingProjectSettings)
        );
    }

    #[test]
    fn user_and_local_layers_are_unaffected_by_project_trust_gate() {
        let data = TempDir::new("data");
        let project = TempDir::new("project");
        write_json(
            &user_settings_path(data.path()),
            &json!({"hooks": {"UserPromptSubmit": [entry(None, "user-prompt")]}}),
        );
        write_json(
            &project_settings_path(project.path()),
            &json!({"hooks": {"PreToolUse": [entry(None, "project-tool")]}}),
        );
        write_json(
            &local_settings_path(project.path()),
            &json!({"hooks": {"Stop": [entry(None, "local-stop")]}}),
        );

        let outcome = load_user_hooks(data.path(), Some(project.path()));
        let commands: Vec<_> = outcome.hooks.iter().map(command_of).collect();
        assert_eq!(commands, ["user-prompt", "local-stop"]);
        assert_eq!(outcome.diagnostics.len(), 1);
        assert_eq!(outcome.diagnostics[0].layer, HookLayer::Project);
        assert_eq!(outcome.diagnostics[0].code, HOOK_UNTRUSTED);
        assert!(outcome
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.layer == HookLayer::Project));
    }

    #[test]
    fn duplicate_names_within_a_layer_and_entry_cap_are_reported() {
        let data = TempDir::new("data");
        write_json(
            &user_settings_path(data.path()),
            &json!({"hooks": {
                "PreToolUse": [
                    entry(Some("dup"), "first"),
                    entry(Some("dup"), "second"),
                    entry(None, "survivor"),
                ],
            }}),
        );
        let outcome = load_user_hooks(data.path(), None);
        let commands: Vec<_> = outcome.hooks.iter().map(command_of).collect();
        assert_eq!(commands, ["first", "survivor"]);
        assert_eq!(outcome.diagnostics.len(), 1);
        assert_eq!(outcome.diagnostics[0].code, HOOK_CONFIG_INVALID);
        assert!(outcome.diagnostics[0].message.contains("duplicate"));

        let capped_data = TempDir::new("data-cap");
        let entries: Vec<_> = (0..=MAX_HOOKS_PER_EVENT)
            .map(|index| entry(None, &format!("cmd-{index}")))
            .collect();
        write_json(
            &user_settings_path(capped_data.path()),
            &json!({"hooks": {"PostToolUse": entries}}),
        );
        let outcome = load_user_hooks(capped_data.path(), None);
        assert_eq!(outcome.hooks.len(), MAX_HOOKS_PER_EVENT);
        assert_eq!(outcome.hooks[0].timeout_ms, DEFAULT_HOOK_TIMEOUT_MS);
        assert_eq!(outcome.diagnostics.len(), 1);
        assert_eq!(outcome.diagnostics[0].code, HOOK_CONFIG_INVALID);
        assert!(outcome.diagnostics[0].message.contains("too many hooks"));
    }

    #[test]
    fn missing_files_are_silently_empty() {
        let data = TempDir::new("data-empty");
        let project = TempDir::new("project-empty");
        let outcome = load_user_hooks(data.path(), Some(project.path()));
        assert_eq!(outcome, HookLoadOutcome::default());
        let user_only = load_user_hooks(data.path(), None);
        assert_eq!(user_only, HookLoadOutcome::default());
    }

    fn plugin_manifest(capabilities: Vec<PluginCapability>, hooks: Option<&str>) -> PluginManifest {
        PluginManifest {
            schema_version: Default::default(),
            id: "soma/hooks".to_owned(),
            version: "0.1.0".to_owned(),
            name: "Hooks".to_owned(),
            description: None,
            runtime: agent_plugin_sdk::manifest::PluginRuntime::Native {
                abi_version: 1,
                entry_path: "lib/hooks".to_owned(),
            },
            capabilities,
            dependencies: Default::default(),
            hooks: hooks.map(str::to_owned),
        }
    }

    #[test]
    fn plugin_hooks_load_only_when_declared_and_covered() {
        let plugin = TempDir::new("plugin-ok");
        write_json(
            &plugin.path().join("hooks.json"),
            &json!({"hooks": {"PreToolUse": [entry(Some("plugin-guard"), "guard-bin")]}}),
        );
        let manifest = plugin_manifest(
            vec![
                PluginCapability::HookPreToolUse,
                PluginCapability::ProcessSpawn,
            ],
            Some("hooks.json"),
        );
        let outcome = load_plugin_hooks(plugin.path(), &manifest);
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        assert!(outcome.skipped.is_empty());
        assert_eq!(outcome.hooks.len(), 1);
        assert_eq!(outcome.hooks[0].layer, HookLayer::Plugin);
        assert_eq!(outcome.hooks[0].event, HookEvent::PreToolUse);
        assert_eq!(outcome.hooks[0].name.as_deref(), Some("plugin-guard"));

        // 旧清单没有 hooks 字段时保持恒等（零 hook）。
        let undeclared = load_plugin_hooks(plugin.path(), &plugin_manifest(Vec::new(), None));
        assert_eq!(undeclared, HookLoadOutcome::default());
    }

    #[test]
    fn plugin_hooks_need_event_and_handler_capabilities() {
        let plugin = TempDir::new("plugin-caps");
        write_json(
            &plugin.path().join("hooks.json"),
            &json!({"hooks": {
                "PreToolUse": [entry(Some("declared"), "cmd")],
                "PostToolUse": [entry(Some("undeclared-event"), "cmd")],
                "Stop": [entry(Some("stop-declared"), "cmd")],
            }}),
        );
        let declared = plugin_manifest(
            vec![
                PluginCapability::HookPreToolUse,
                PluginCapability::HookStop,
                PluginCapability::ProcessSpawn,
            ],
            Some("hooks.json"),
        );
        let outcome = load_plugin_hooks(plugin.path(), &declared);
        let mut names: Vec<_> = outcome
            .hooks
            .iter()
            .map(|hook| hook.name.as_deref().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["declared", "stop-declared"]);
        assert!(outcome
            .hooks
            .iter()
            .all(|hook| hook.layer == HookLayer::Plugin));
        assert_eq!(outcome.skipped.len(), 1);
        assert_eq!(outcome.skipped[0].event, HookEvent::PostToolUse);
        assert_eq!(outcome.skipped[0].name.as_deref(), Some("undeclared-event"));
        assert_eq!(outcome.skipped[0].code, HOOK_UNDECLARED);
        assert_eq!(outcome.diagnostics.len(), 1);
        assert_eq!(outcome.diagnostics[0].code, HOOK_UNDECLARED);
        assert_eq!(outcome.diagnostics[0].layer, HookLayer::Plugin);

        // 事件已声明但缺少 process_spawn 时命令处理器同样被拒绝。
        let no_process = plugin_manifest(
            vec![
                PluginCapability::HookPreToolUse,
                PluginCapability::HookPostToolUse,
                PluginCapability::HookStop,
            ],
            Some("hooks.json"),
        );
        let outcome = load_plugin_hooks(plugin.path(), &no_process);
        assert!(outcome.hooks.is_empty());
        assert_eq!(outcome.skipped.len(), 3);
        assert!(outcome
            .skipped
            .iter()
            .all(|skip| skip.code == HOOK_UNDECLARED));

        // 有 process_spawn 但未声明事件时同样拒绝。
        let no_event = plugin_manifest(vec![PluginCapability::ProcessSpawn], Some("hooks.json"));
        let outcome = load_plugin_hooks(plugin.path(), &no_event);
        assert!(outcome.hooks.is_empty());
        assert_eq!(outcome.skipped.len(), 3);
    }

    #[test]
    fn plugin_hook_file_must_stay_inside_the_plugin_directory() {
        let root = TempDir::new("plugin-paths");
        let plugin_dir = root.path().join("plugin");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        write_json(
            &root.path().join("outside.json"),
            &json!({"hooks": {"Stop": [entry(None, "outside")]}}),
        );
        std::fs::write(plugin_dir.join("hooks.json"), "not json").unwrap();

        for reference in ["../outside.json", "/etc/passwd", "sub/../hooks.json"] {
            let outcome = load_plugin_hooks(
                &plugin_dir,
                &plugin_manifest(vec![PluginCapability::HookStop], Some(reference)),
            );
            assert!(outcome.hooks.is_empty(), "{reference}");
            assert_eq!(outcome.diagnostics.len(), 1, "{reference}");
            assert_eq!(
                outcome.diagnostics[0].code, HOOK_CONFIG_INVALID,
                "{reference}"
            );
        }
        let missing = load_plugin_hooks(
            &plugin_dir,
            &plugin_manifest(vec![PluginCapability::HookStop], Some("missing.json")),
        );
        assert_eq!(missing.diagnostics[0].code, HOOK_CONFIG_UNREADABLE);
        let invalid = load_plugin_hooks(
            &plugin_dir,
            &plugin_manifest(vec![PluginCapability::HookStop], Some("hooks.json")),
        );
        assert_eq!(invalid.diagnostics[0].code, HOOK_CONFIG_INVALID);
    }

    #[test]
    fn http_hook_entries_require_https_endpoints() {
        let data = TempDir::new("http-endpoint");
        write_json(
            &user_settings_path(data.path()),
            &json!({"hooks": {"PreToolUse": [
                {"name": "secure", "handler": {"type": "http", "endpoint": " https://hooks.example/run "}},
                {"name": "insecure", "handler": {"type": "http", "endpoint": "http://hooks.example/run"}},
                {"name": "relative", "handler": {"type": "http", "endpoint": "/run"}},
            ]}}),
        );
        let outcome = load_user_hooks(data.path(), None);
        assert_eq!(outcome.hooks.len(), 1);
        assert_eq!(outcome.hooks[0].name.as_deref(), Some("secure"));
        assert_eq!(
            outcome.hooks[0].handler,
            HookHandler::Http {
                endpoint: "https://hooks.example/run".to_owned(),
            }
        );
        assert_eq!(outcome.diagnostics.len(), 2);
        assert!(outcome
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code == HOOK_CONFIG_INVALID));
    }

    #[test]
    fn plugin_http_hooks_need_network_outbound_capability() {
        let plugin = TempDir::new("plugin-http");
        write_json(
            &plugin.path().join("hooks.json"),
            &json!({"hooks": {"PreToolUse": [
                {"name": "remote", "handler": {"type": "http", "endpoint": "https://hooks.example/run"}}
            ]}}),
        );
        let process_only = plugin_manifest(
            vec![
                PluginCapability::HookPreToolUse,
                PluginCapability::ProcessSpawn,
            ],
            Some("hooks.json"),
        );
        let outcome = load_plugin_hooks(plugin.path(), &process_only);
        assert!(outcome.hooks.is_empty());
        assert_eq!(outcome.skipped.len(), 1);
        assert_eq!(outcome.skipped[0].code, HOOK_UNDECLARED);
        assert_eq!(outcome.skipped[0].handler, AuditHookHandlerKind::Http);

        let network = plugin_manifest(
            vec![
                PluginCapability::HookPreToolUse,
                PluginCapability::NetworkOutbound,
            ],
            Some("hooks.json"),
        );
        let outcome = load_plugin_hooks(plugin.path(), &network);
        assert_eq!(outcome.hooks.len(), 1);
        assert_eq!(
            outcome.hooks[0].handler,
            HookHandler::Http {
                endpoint: "https://hooks.example/run".to_owned(),
            }
        );
    }

    #[test]
    fn events_map_to_core_hook_points() {
        let expected = [
            ("UserPromptSubmit", HookPoint::UserPromptSubmit),
            ("PreToolUse", HookPoint::PreToolUse),
            ("PostToolUse", HookPoint::PostToolUse),
            ("Stop", HookPoint::Stop),
        ];
        for (name, point) in expected {
            let event = HookEvent::parse(name).expect("known event");
            assert_eq!(event.as_str(), name);
            assert_eq!(event.hook_point(), point);
        }
        assert!(HookEvent::parse("ContextAssemble").is_none());
        assert!(HookEvent::parse("pretooluse").is_none());
    }
}
