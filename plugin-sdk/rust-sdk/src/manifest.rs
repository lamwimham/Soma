use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 插件清单顶层结构
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    /// 旧版清单省略此字段时沿用 v1 语义。重新序列化时始终写出版本。
    #[serde(default)]
    pub schema_version: ManifestSchemaVersion,
    /// 插件唯一标识符 (推荐格式: author/plugin-name)
    pub id: String,
    /// 语义化版本号
    pub version: String,
    /// 插件显示名称
    pub name: String,
    /// 插件描述
    #[serde(default)]
    pub description: Option<String>,
    /// 运行时后端配置
    pub runtime: PluginRuntime,
    /// 声明插件可申请的能力。宿主在执行前仍需检查策略和授权。
    #[serde(default)]
    pub capabilities: Vec<PluginCapability>,
    /// 依赖的其他插件或宿主能力
    #[serde(default)]
    pub dependencies: HashMap<String, String>,
    /// 可选的 hook 声明文件（相对插件目录的文件路径，内容为与 settings.json 相同的 `hooks` 结构）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hooks: Option<String>,
}

/// 清单格式与插件发布版本独立演进。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(try_from = "u32", into = "u32")]
#[non_exhaustive]
pub enum ManifestSchemaVersion {
    #[default]
    V1,
}

impl TryFrom<u32> for ManifestSchemaVersion {
    type Error = String;

    fn try_from(version: u32) -> Result<Self, Self::Error> {
        match version {
            1 => Ok(Self::V1),
            _ => Err(format!(
                "unsupported plugin manifest schema version {version}"
            )),
        }
    }
}

impl From<ManifestSchemaVersion> for u32 {
    fn from(version: ManifestSchemaVersion) -> Self {
        match version {
            ManifestSchemaVersion::V1 => 1,
        }
    }
}

/// 插件运行时后端枚举
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PluginRuntime {
    /// Rust 原生动态库 (libloading)
    Native {
        /// ABI 兼容版本号
        abi_version: u32,
        /// 动态库相对路径
        entry_path: String,
    },
    /// Wasm 沙箱 (Wasmtime + WASIp2)
    Wasm {
        /// Wasm 模块相对路径
        module_path: String,
        /// WASI 入口函数名
        #[serde(default = "default_wasm_entry")]
        entry_func: String,
    },
    /// MCP 远程服务
    Mcp {
        /// MCP Server 传输协议 (stdio/sse/streamable-http)
        transport: String,
        /// 连接端点或命令
        endpoint: String,
    },
}

fn default_wasm_entry() -> String {
    "_start".to_string()
}

/// 声明式权限能力 (L1-L3 分级)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum PluginCapability {
    // L1: 基础安全能力
    MemoryRead,
    MemoryWrite,

    // L2: 外部交互能力
    LlmInvoke,
    NetworkOutbound,
    /// 在生命周期事件上声明对应 hook；处理器种类另需 `process_spawn`（command）或
    /// `network_outbound`（http）。
    HookUserPromptSubmit,
    HookPreToolUse,
    HookPostToolUse,
    HookStop,

    // L3: 高危系统能力
    FilesystemReadWrite,
    ProcessSpawn,
}
