# Soma Development Guide

## Scope and architecture

- This guide applies throughout the repository. The architecture and ERD are design references for the intended system. Check the current code, configuration, and tests before treating a design choice as implemented. Record confirmed design changes in the maintained English documentation. [Architecture design (Chinese)](docs/新一代Personal_Agent架构设计方案.docx) · [Data model and ERD (Chinese)](docs/Personal_Agent数据模型与实体关系图.docx)
- The repository contains Rust scaffolding. The root `Cargo.toml` manages workspace membership and shared dependency versions. `src-tauri` is outside the root workspace and several crates still have placeholder sources.
- Before modifying a module, understand its responsibility, callers, dependency direction, and tests. When responsibilities overlap or logic is duplicated, describe how to improve the structure alongside the feature or fix.

## Maintenance language and internationalization

- Use English as the source language for maintained documentation, issue and pull request tracking, release notes, new code comments, and examples. Use English identifiers for public interfaces. Summarize decisions and action items in English when discussion starts in another language. Translations may supplement the English source. Name the source revision so maintainers can see when a translation needs an update.
- Start the product with English and use it as the fallback language. As UI and CLI surfaces are built, route application-authored user-facing strings, including errors, approval prompts, and accessibility labels, through a message catalog at the presentation boundary. Use stable keys and named arguments. Keep sentence structure and plural rules inside the catalog.
- Pass stable error codes and structured data over SDK, IPC, and storage boundaries. Keep action identities and signed approval inputs independent of locale. Localized labels can explain an action. Recipients, amounts, targets, and other facts shown for approval must come from the same structured request that will execute.
- Resolve locale from the user's explicit preference, then the platform locale, then English (`en`). Use BCP 47 locale tags. Format dates, times, numbers, and currencies at the presentation boundary. Store timestamps in UTC and retain currency codes and numeric amounts as structured data.
- Preserve the language of user content and model responses. Include message coverage, missing-key fallback, placeholder validation, and a pseudo-localized or second-locale smoke test when the first catalog-backed flow ships. Select additional supported locales through the [development roadmap](docs/development-roadmap.md).

## Design principles

- **Local first.** Keep core state and basic capabilities available locally. Define how workflows degrade when cloud relays or remote models are unavailable.
- **Eventual consistency.** Use CRDTs or another offline-merge model for state that must synchronize across devices. Keep ordinary local relational data in its appropriate store.
- **Event driven and energy efficient.** Wake workflows from messages, webhooks, timers, or state changes. Assign work to sentinel, resident, and burst nodes according to their capabilities. Limit what lightweight nodes load.
- **Zero trust and least privilege.** Treat devices, plugins, and remote services as trust boundaries. Declare, authorize, and enforce each capability in the host at runtime.
- **Separate intent from execution.** Design task state to be saved and recovered across devices. Use explicit interfaces for scheduling, execution nodes, and external side effects.

## Module boundaries and dependencies

```text
Tauri and other clients -> agent-app -> agent-core <- agent-infra
Plugin implementations -> agent-plugin-sdk <- plugin host
```

| Module | Responsibility |
| --- | --- |
| `crates/core` (`agent-core`) | Domain models, invariants, value types, and stable ports. Keep concrete database, network, Tauri, and Wasmtime dependencies in adapters. |
| `crates/app` (`agent-app`) | Application use cases and workflow orchestration. Use core interfaces to access services. |
| `crates/infra` (`agent-infra`) | Technical adapters for core ports, including persistence, runtimes, and external communications. Map infrastructure errors into results callers can handle. |
| `plugin-sdk/rust-sdk` | Manifest, runtime descriptions, and stable host–plugin contracts. Consider older manifests and plugins when changing contracts. |
| `crates/plugins/*` | Independent plugins that use SDK contracts and host-mediated resource access. Each plugin owns its internal state. |
| `src-tauri` | Desktop and mobile IPC, access controls, and platform bridges. Tauri commands validate inputs and call application use cases. Isolate the desktop native loader from the mobile Wasm/MCP bridge, which excludes native `dlopen`. |

Check dependency direction before adding dependencies. Keep storage, transport, and runtime substitutions at the port and adapter boundary. Centralize shared business logic when it appears twice. At three uses, assess whether a broader component would simplify callers. Introduce a factory, strategy, observer, or decorator when it isolates change or reduces coupling. Document and test the contract.

## Plugins, permissions, and credentials

- A manifest declares what the plugin may request. For every sensitive operation, the host checks policy, user grants, and the relevant Tauri access controls. Default to denying undeclared outbound access and provide required access through host-controlled interfaces.
- The SDK groups `MemoryRead` and `MemoryWrite` under L1, `LlmInvoke` and `NetworkOutbound` under L2, and `FilesystemReadWrite` and `ProcessSpawn` under L3. Update serialization compatibility, policy, host enforcement, and tests when adding a capability.
- L1 covers read-only and low-risk local actions that policy may allow and log automatically. L2 outbound or modifying actions present a plan and require explicit approval before execution under an expiring grant. L3 actions require the user to act on a trusted device.
- Pass opaque references or substitute tokens through workflows and plugins. Keep actual credentials in protected storage. Use them only for approved requests through the credential proxy. Exclude secrets from prompts, ordinary logs, manifests, plugin outputs, and audit records.
- Apply policy and audit checks to plugin calls. Append audit events with the approving subject, decision level, target plugin, result, and time as applicable. Preserve evidence according to the agreed retention rules.

## Data and synchronization

- The ERD uses `AgentIdentity.agent_did` as the cross-domain identity key and distinguishes the person (`User`), the agent, and its devices. Enforce `agent_did` at the data access boundary for agent-scoped records.
- The ERD describes 30 entities across six domains. Implement the entities a feature needs and keep keys, constraints, deletion policies, and domain invariants consistent.
- Prefer UUIDv7 for new UUIDs and retain DIDs as strings. Use SQLite for local storage and WAL when recovery requires it. Use references or dedicated storage for large bodies, ciphertext, and vectors.
- Model synchronized documents and device replicas separately. Test offline updates, reconnect merges, and conflict policy. Preserve audit, credential, and transaction traceability when choosing deletion behavior.
- Use `agent_did` as the leading column in common agent-scoped indexes. Add time-based indexes for conversations, devices, or accounts according to actual queries. Update serialization, storage adapters, indexes, compatibility handling, and tests with schema changes.
- Treat jurisdiction as an input to settlement routing. Configure channels and rules from confirmed product and compliance requirements.

## Development and verification

1. Read the affected crates, manifests, access rules, callers, and tests. Establish how the current implementation relates to the intended design.
2. For complex changes, describe the impact, dependency flow, interfaces, configuration, and compatibility. Keep abstractions proportional to their benefit.
3. Cover new contracts and boundary conditions in focused tests. Verify equivalent behavior across adapters and check compatibility with old data, retries, and concurrent operations.
4. For Rust changes, run `cargo fmt --all -- --check`, `cargo check --workspace --locked`, `cargo clippy --workspace --locked -- -D warnings`, and `cargo test --workspace --locked`. Validate Tauri configuration and affected target platforms separately.
5. Keep shared dependencies in the root `Cargo.toml` and inherit them via `workspace = true`. The root manifest declares Rust 1.81. Verify the minimum against the lockfile and CI before promising support.
6. Keep changes focused and preserve behavior callers depend on. Add interfaces when the current work needs them and preserve concurrent user edits.
