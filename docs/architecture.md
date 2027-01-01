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

The workspace crates share the root manifest; `src-tauri` is a standalone desktop host outside that workspace. Shared dependency declarations in the root manifest make versions available to crates. Actual dependency edges come from their individual manifests. [Workspace manifest](../Cargo.toml)

| Module | Responsibility and permitted dependencies |
| --- | --- |
| `crates/core` (`agent-core`) | Owns domain identities, task invariants, desktop policy, and ports needed by the application. Policy uses the SDK's portable manifest and capability types. Core keeps platform and transport types in adapters. |
| `crates/app` (`agent-app`) | Owns use cases, context assembly, and workflow coordination, including session/turn admission and cancellation plus project overview/create/update/duplicate/merge normalization and default-project resolution. Takes core ports as dependencies and calls them without constructing concrete adapters. |
| `crates/infra` (`agent-infra`) | Implements storage, provider, runtime, communication, transactional grant, and trusted outbound credential ports. Converts errors and data at the boundary and depends inward on core. |
| `crates/host` (`agent-host`) | Local host composition root: wires the application loop, stores, audit, grants, policy, and the injected provider. Domain methods are organized into modules (`projects`, `question_service`, `memory`, `trip_service`, `skill_service`, `workspace_service`, `terminal_service`, `mcp_service`) with `lib.rs` retaining open/close, turn composition, authorization/transport, and module exports. Tauri depends on it; platform UI and IPC stay outside. |
| `plugin-sdk/rust-sdk` (`agent-plugin-sdk`) | Owns host and plugin exchange contracts, including manifest schema and compatibility rules. Keeps application internals and platform libraries outside the SDK. |
| `crates/plugins/*` | Houses individual plugin implementations. Use the SDK where the host and plugin exchange data. The `memory-sqlite` scaffold currently depends on core. `llm-deepseek` has no internal dependencies. |
| `src-tauri` | Defines thin IPC handlers under `src/commands/` split by domain (`turns`, `projects`, `settings`, `workspace`, `terminal`, `memory`, `skills`, `mcp`, `dispatch`) with shared DTO/view conversion in `commands/views.rs` and error mapping in `commands/errors.rs`. Depends on `agent-host` and delegates business decisions to application/domain services. |

## Planned desktop request path

```mermaid
flowchart LR
    UI[Desktop UI] --> IPC[Tauri IPC and ACL]
    IPC --> Composition[agent-host composition root]
    Composition --> App[Application use case]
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

The Tauri command validates the request and calls the application use case. M1 introduces host-side policy and grant checks at the sensitive action boundary. M2 supplies local memory and Skills through built-in application capabilities and runs their bounded model tool loop. M3 adds external Wasm and MCP tools to the same dispatcher and authorization gateway through the [tool registry](tool-registry.md). Host-side external effects share one guarded-effect pipeline in `crates/host/src/guard.rs`: `prepare_policy_action` builds action facts from a shared identity and current policy revision, and `EffectGuard` owns policy evaluation, decision/approval/grant audit, L2 approval, single-use grant issuance/consumption, and standardized execution-outcome audit across tools, model transport, `mcp.read`, terminals, and user hooks. A Skill contributes instructions and safe references, not executable authority. MCP supplies configured external capabilities, not Skill or plugin identity. The SDK specifies what code plugins declare. Authorization comes from the host. [Desktop security decisions](desktop-security.md) · [Agent capability boundaries](agent-capabilities.md) · [Security module plan](security-module-plan.md)

## Architecture boundary checks

`scripts/test-architecture.mjs` is part of the Rust workspace CI workflow. It uses `cargo metadata` to enforce the crate dependency direction (`agent-core` only depends on `agent-plugin-sdk`; `agent-app` and `agent-infra` depend only on core; `agent-host` composes app/core/infra/sdk), scans core/app sources for inward paths (`agent-infra::`, `agent-host::`), and guards the Session/Turn boundary: `src-tauri/src/commands.rs` must delegate active-turn lifecycle and target resolution to `agent-app::session::SessionService` instead of owning an active-turn map or guard. Update this check together with module-boundary refactors; it also verifies project commands delegate through `agent-app::project::ProjectService` and host domain modules retain their owning operations. See the architecture refactor milestone for staged work.

## ERD ownership

| ERD concept | Domain and application boundary | Adapter responsibility |
| --- | --- | --- |
| `User`, `AgentIdentity`, `Device` | Core represents the distinct owner, agent DID, and executing device references. Application use cases use the trusted identity context when evaluating a task. | Load identity records, enforce agent scope in persistence, and later adapt device credentials and sync. |
| `Conversation`, `Message` | Core owns the scoped history port. The application decides which committed messages and tool results enter the model context. | Store ordered user and assistant messages. Page history before joining tool calls and results. |
| `Task`, `Execution`, `ToolCall` | A task links accepted input to its executions. The application decides when to commit a step, end an execution, or retry. | Persist execution revisions, terminal outcomes, and ordered tool records. M2 links execution directly to task. Cross-device ownership and handoff are planned for M5. |

The original architecture and ERD remain the references for entity relationships and long-term scope. [Architecture design](新一代Personal_Agent架构设计方案.docx) · [Data model and ERD](Personal_Agent数据模型与实体关系图.docx)

## Project, Session, and AskQuestion baseline

The Phase 1 baseline for life-first projects is recorded in [project/session architecture](project-session-architecture.md). A Project is a durable initiative scoped by `agent_did + project_id`; a Session reuses the existing `agent_did + conversation_id` identity and may belong to one Project or remain in Inbox (`project_id = NULL`). Session execution scope is bound at Turn admission, not by UI focus; project switching must not rebuild the host. AskQuestion is a first-class interaction separate from external-action confirmation.

## Local conversation and execution storage

`ConversationStore` and `MemoryStore` are core ports. `SqliteAgentStore` implements both for the local runtime. The application supplies the trusted Agent and conversation scope. The host chooses a database path in local application data and uses a separate file for security grants.

- Initial admission commits the user message, task and running execution together. Identical submissions under one Agent and request ID return the existing execution including its current state. Reusing that ID for different input or a different conversation returns a conflict. Each conversation can have one running execution.
- The application supplies the expected execution revision on each commit. A tool step commits the assistant message, ordered call IDs, arguments and outcomes in one transaction. Completion commits the final reply and terminal state together. History pages include whole call and result groups.
- Cancellation is checked before dispatch and again after a tool returns: an in-flight call whose result arrived after cancellation is recorded as `cancelled`, and the remaining calls in the batch are recorded as `not_executed`. A call that may have reached its target without a confirmed result is never silently re-dispatched.
- Reopen preserves the last committed state including running executions. Once the application establishes that the previous runner has stopped, it can record an interruption using the expected revision. An explicit retry of the latest failed or interrupted execution uses a fresh request ID, retains the original message and task, and starts a new execution linked to the previous one. The application resumes using the committed history. If a caller stops waiting for a SQLite operation, it reads back the committed state before deciding whether to resubmit.
- The adapter initializes an empty database at schema version 15 (including persisted user questions, question batches, projects and Session ownership, the dispatch journal, compaction checkpoints, blocks, tool timing, memory FTS5 and embeddings, trips, memory sync state, and the durable memory maintenance queue) and migrates version 1–14 databases; it rejects an unrecognized schema. v5 adds `projects` and nullable `conversations.project_id`/`role` columns while preserving existing conversation IDs, messages, executions, and file references; legacy conversations migrate into a default Project per Agent. v6 adds `user_questions` for session-scoped AskQuestion lifecycle and once-only answer delivery. v7 records AskQuestion replies as sourced user messages in the same transaction as Turn admission. v8 adds `question_batches`; v9 adds the `memory_fts` FTS5 index and backfill; v10 adds the trip aggregate, child records, and append-only events; v11 adds `session_fts` over committed messages and checkpoints; v12 adds optional local embedding storage; v13 adds memory sync change logs, tombstones, the encrypted outbox, and per-device cursor state; v14 gates sync triggers behind explicit activation and adds the generated eligibility column; v15 adds idempotent, retryable long-term memory maintenance jobs keyed by Agent and checkpoint. Migration and multirecord writes run in transactions with foreign keys and WAL enabled. A single primary writer connection serializes migrations and writes, while a fixed pool of four `query_only` WAL reader connections serves async read-only store methods (and the synchronous startup project reads), so reads do not wait behind the writer mutex. Failed writes leave the previous state readable when storage is available. Storage failures expose a stable error without SQLite details. The application can surface that error and retry admission with the original request ID once storage is available.
- Compaction checkpoints are append-only rows that shadow an older message range; the raw message log stays intact. Context assembly reads the latest checkpoint plus the active tail, and the agent loop can summarize older history at a token threshold or after a provider context-overflow error. See [context compaction](context-compaction.md).

## Local audit storage

`audit_record` is a separate local SQLite database owned by `agent-infra`. `agent-core` defines
the typed event vocabulary, the versioned canonical record, and the append/query/verification
ports. Each record stores the event, its sequence, a SHA-256 hash over the domain-separated
canonical input, and the previous hash. The adapter allocates the next sequence and reads the
head in the same immediate transaction as the insert, rejects updates and deletes with
triggers, and verifies the whole chain when it opens the database. Queries are scoped to one
`agent_did`. A trusted checkpoint stored outside the database detects truncation or a rewritten
prefix; without one, full local rewrites remain undetectable. Callers must not dispatch an L2 or
L3 side effect after a failed append. Retention, removal, and export are tracked separately.

[Audit log contract](audit-log.md) · [M1 audit issue](https://github.com/lamwimham/Soma/issues/27)

[Local memory contract](memory-contract.md) · [M2 storage issue](https://github.com/lamwimham/Soma/issues/32)
