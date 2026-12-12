# Workspace architecture

Soma keeps domain rules in Rust and connects platform and service adapters at the host boundary. The table describes the current Cargo workspace and the responsibilities that guide M0 through the desktop MVP. [Development roadmap](development-roadmap.md) · [Desktop scope](desktop-mvp.md)

## Current crate dependencies

An arrow points from a crate to an internal crate it directly depends on.

```mermaid
flowchart LR
    App[agent-app] --> Core[agent-core]
    Infra[agent-infra] --> Core
    Memory[memory-sqlite] --> Core
    DeepSeek[llm-deepseek]
    Core --> SDK[agent-plugin-sdk]
```

All six crates belong to the root workspace. `src-tauri` is a platform scaffold outside that workspace. Shared dependency declarations in the root manifest make versions available to crates. Actual dependency edges come from their individual manifests. [Workspace manifest](../Cargo.toml)

| Module | Responsibility and permitted dependencies |
| --- | --- |
| `crates/core` (`agent-core`) | Owns domain identities, task invariants, desktop policy, and ports needed by the application. Policy uses the SDK's portable manifest and capability types. Core keeps platform and transport types in adapters. |
| `crates/app` (`agent-app`) | Owns use cases and workflow coordination. Takes core ports as dependencies and calls them without constructing concrete adapters. |
| `crates/infra` (`agent-infra`) | Implements storage, provider, runtime, communication, transactional grant, and trusted outbound credential ports. Converts errors and data at the boundary and depends inward on core. |
| `plugin-sdk/rust-sdk` (`agent-plugin-sdk`) | Owns host and plugin exchange contracts, including manifest schema and compatibility rules. Keeps application internals and platform libraries outside the SDK. |
| `crates/plugins/*` | Houses individual plugin implementations. Use the SDK where the host and plugin exchange data. The `memory-sqlite` scaffold currently depends on core. `llm-deepseek` has no internal dependencies. |
| `src-tauri` | Will define IPC and platform adapters and assemble application services with concrete infrastructure. Keeps business decisions in application and domain code. |

## Planned desktop request path

```mermaid
flowchart LR
    UI[Desktop UI] --> IPC[Tauri IPC and ACL]
    IPC --> App[Application use case]
    App --> Memory[Scoped memory port]
    Memory --> Adapter[Injected infrastructure adapter]
    App --> Skills[Built-in Skill catalog]
    Skills --> Builtin[load_skill capability]
    Builtin --> App
    App --> Provider[Model provider]
    Provider --> App
    App --> Registry[Tool registry]
    Registry --> App
    App --> Policy[Host policy and scoped grant]
    Policy --> Port[Core port]
    Port --> Host[Controlled tool host]
    Adapter --> Storage[Local SQLite and search]
    Host --> ToolAdapter[Wasm and MCP adapters]
    SDK[Plugin SDK contract] -.-> Host
```

The Tauri command validates the request and calls the application use case. M1 introduces host-side policy and grant checks at the sensitive action boundary. M2 supplies local memory and Skills through built-in application capabilities and runs their bounded model tool loop. M3 adds external Wasm and MCP tools to the same dispatcher and authorization gateway. A Skill contributes instructions and safe references, not executable authority. MCP supplies configured external capabilities, not Skill or plugin identity. The SDK specifies what code plugins declare. Authorization comes from the host. [Desktop security decisions](desktop-security.md) · [Agent capability boundaries](agent-capabilities.md) · [Security module plan](security-module-plan.md)

## ERD ownership

| ERD concept | Domain and application boundary | Adapter responsibility |
| --- | --- | --- |
| `User`, `AgentIdentity`, `Device` | Core represents the distinct owner, agent DID, and executing device references. Application use cases use the trusted identity context when evaluating a task. | Load identity records, enforce agent scope in persistence, and later adapt device credentials and sync. |
| `Task`, `SubTask`, `Execution`, `ToolCall` | Core owns task identities and permitted transitions. The application coordinates execution, grants, and outcomes through ports. M0 defines the contract needed by the desktop flow. | Persist records and translate provider or tool outcomes. Checkpoints and failover are introduced in M5. |

The original architecture and ERD remain the references for entity relationships and long-term scope. [Architecture design](新一代Personal_Agent架构设计方案.docx) · [Data model and ERD](Personal_Agent数据模型与实体关系图.docx)
