use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 插件清单顶层结构
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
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
    /// 声明式权限能力 (对应 Marketplace L1-L3 审核策略)
    #[serde(default)]
    pub capabilities: Vec<PluginCapability>,
    /// 依赖的其他插件或宿主能力
    #[serde(default)]
    pub dependencies: HashMap<String, String>,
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
    
    // L3: 高危系统能力
    FilesystemReadWrite,
    ProcessSpawn,
}