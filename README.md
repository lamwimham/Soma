# Soma

Soma 是一个早期阶段的本地优先 Personal Agent 项目。目标是让同一个 Agent 跨桌面、移动设备和边缘节点工作，同时由用户掌控身份、记忆和敏感操作。

项目目前处于架构与脚手架阶段。设计文档描述目标能力，不表示这些能力已经实现。

## 设计目标

- **本地优先**：核心流程和个人数据尽可能留在用户设备上。
- **事件驱动**：由事件和计划任务唤醒工作，避免持续轮询。
- **可移植核心**：领域和应用逻辑使用 Rust 实现，外层适配各平台的 UI 与系统能力。
- **最终一致**：仅对确有多端和离线编辑需求的数据采用 CRDT 同步。
- **最小权限**：敏感动作、插件能力和凭证访问由宿主在运行期授权。
- **用户主权身份**：区分自然人、Agent 身份和实际执行操作的设备。

## 架构

```text
Tauri 与其他交互入口
          |
          v
       agent-app
          |
          v
       agent-core
          ^
          |
       agent-infra

插件实现 -> agent-plugin-sdk <- 受控插件宿主
```

| 模块 | 职责 |
| --- | --- |
| `crates/core` | 领域类型、不变量和稳定端口。 |
| `crates/app` | 应用用例与工作流编排。 |
| `crates/infra` | 持久化、模型服务适配、运行时适配和外部 I/O。 |
| `plugin-sdk/rust-sdk` | 插件清单及宿主与插件之间的契约。 |
| `crates/plugins/*` | 独立打包的能力，例如记忆存储和模型供应商。 |
| `src-tauri` | 桌面和移动端 IPC、ACL 与平台集成。目前尚未加入根 Cargo workspace。 |

安全能力贯穿所有层。策略判定、用户审批、范围受限的授权、凭证隔离、运行时限制和审计由宿主执行。插件清单声明所需能力，但不代表能力已获授权。移动端不得加载原生动态库。

## 当前状态

- Rust workspace 已包含 Core、App、Infra、插件和 SDK crate。
- 安全架构和产品路线图正在先于功能实现进行规划。
- 多个 Rust 源文件仍是空脚手架。当前尚无可供用户使用的完整 Agent 或 Tauri 应用。
- Passkey、DID/VC、CRDT 同步、插件沙箱、凭证代理、审计链执行、故障转移和 DePIN 结算均为设计目标，尚未交付。

## 开发路线

里程碑按架构依赖和验收条件排序，目前不承诺日历日期。外部副作用和第三方插件执行之前必须先建立安全门禁。

| 里程碑 | 结果 |
| --- | --- |
| M0 基础与契约 | 确认产品边界、模块契约、workspace 质量检查和 CI 基线。 |
| M1 安全内核 | 建立动作策略、审批、范围受限授权、凭证边界和本地审计。 |
| M2 本地桌面纵向切片 | 交付基于 Tauri、SQLite 记忆和模型供应商接口的本地完整流程。 |
| M3 受控工具 | 通过宿主执行能力和安全内核运行 Wasm 与 MCP 工具。 |
| M4 身份与同步 | 配对设备，并使用 CRDT 同步加密状态。 |
| M5 容灾与边缘节点 | 通过心跳、快照和明确的故障转移策略恢复符合条件的任务。 |
| M6 插件生态 | 验证插件制品，支持安全发现、安装、更新和撤销。 |
| M7 分布式算力 | 在安全、成本和产品门禁满足后加入司法管辖区感知的算力路由与结算。 |

完整交付物、依赖关系和退出标准见 [开发路线图](docs/development-roadmap.md)。跟踪入口见 [路线跟踪 Issue #1](https://github.com/lamwimham/Soma/issues/1) 和 [GitHub 里程碑](https://github.com/lamwimham/Soma/milestones)。

设计资料见 [架构方案](docs/新一代Personal_Agent架构设计方案.docx)、[数据模型与 ERD](docs/Personal_Agent数据模型与实体关系图.docx) 和 [安全模块策划](docs/security-module-plan.md)。

## 开始开发

### 环境要求

- Rust stable 和 Cargo。当前 `Cargo.lock` 中的依赖需要比根清单声明的 Rust 1.81 更高的版本，本地验证使用 Rust 1.94.1。最低支持版本将在 M0 通过 CI 确认。

### 检查 Rust workspace

```sh
cargo check --workspace --locked
cargo test --workspace --locked
cargo clippy --workspace --locked -- -D warnings
```

这些命令用于检查当前 Rust workspace 脚手架，不会启动应用。Tauri 配置与平台构建将在桌面里程碑中补齐。

## 参与开发

实现功能前，请先阅读 [AGENTS.md](AGENTS.md)、相关架构文档、模块代码和测试。领域规则留在内层，敏感动作统一经过宿主策略路径，并为新增契约和安全边界补充测试。

路线建议和实现工作可通过 [GitHub Issues](https://github.com/lamwimham/Soma/issues) 跟踪。
