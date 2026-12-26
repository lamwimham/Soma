# Soma Development Guide

## Scope and architecture

- This guide applies throughout the repository. The architecture and ERD are design references for the intended system. Check the current code, configuration, and tests before treating a design choice as implemented. Record confirmed design changes in the maintained English documentation. [Architecture design (Chinese)](docs/新一代Personal_Agent架构设计方案.docx) · [Data model and ERD (Chinese)](docs/Personal_Agent数据模型与实体关系图.docx)
- The repository contains Rust scaffolding. The root `Cargo.toml` manages workspace membership and shared dependency versions. `src-tauri` is outside the root workspace and several crates still have placeholder sources.
- Before modifying a module, understand its responsibility, callers, dependency direction, and tests. When responsibilities overlap or logic is duplicated, describe how to improve the structure alongside the feature or fix.

## Maintenance language and internationalization

- Use English as the source language for maintained documentation, issue and pull request tracking, release notes, and examples. Use English identifiers for public interfaces. Summarize decisions and action items in English when discussion starts in another language. Translations may supplement the English source. Name the source revision so maintainers can see when a translation needs an update.
- Write essential code comments in Simplified Chinese. Explain domain invariants, compatibility behavior, and security or error-handling decisions where the code alone cannot make the reasoning clear. Keep comments concise and update them when the behavior changes.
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

For current Cargo edges, planned host wiring, and ERD ownership, see the [workspace architecture](docs/architecture.md).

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
- Desktop product decision (2026-12-24): a user-initiated model send is treated as consent for that request, so the desktop auto-approves `model.invoke` internally without an approval card or OS presence check. The app-bar **External tools** choice controls whether known external tool actions (`wasm.network_outbound`, `mcp.invoke`, `mcp.read`) require approval (`Ask first`, default) or are auto-approved (`Trust all`); other L2 actions remain interactive. The policy, grant, credential, and audit path stays in force; data localization/redaction is a separate follow-up ([data localization and redaction](docs/backlog/data-localization-and-redaction.md)).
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
4. After each completed feature, run an incremental test pass for the affected crate, module, or contract (for example, `cargo test -p <crate> --lib`, or the affected integration test). Do not run the full workspace suite after every feature.
5. Run the full validation once, before committing code changes to the repository: `cargo fmt --all -- --check`, `cargo check --workspace --locked`, `cargo clippy --workspace --locked -- -D warnings`, `cargo test --workspace --locked`, and `cargo +1.89.0 check --workspace --locked`. Validate Tauri configuration and affected target platforms separately.
6. Keep shared dependencies and the minimum Rust version in the root `Cargo.toml` and inherit them in every workspace package. Use stable for incremental checks; recheck the minimum Rust version as part of the full commit validation when dependencies change.
7. Keep changes focused and preserve behavior callers depend on. Add interfaces when the current work needs them and preserve concurrent user edits.

## Pull request workflow

1. **Start from `main`.** For planned work, use the existing issue and check its acceptance criteria and blockers. Create a short-lived branch from the latest `main`, such as `feat/7-model-provider-port` or `docs/pr-workflow`. Submit changes to `main` through pull requests.
2. **Keep the diff focused.** Give each PR one reviewable purpose. Include the tests and documentation needed for the change. Record compatibility and migration implications when changing public contracts or stored data. Keep credentials and private data out of diffs, fixtures, and PR evidence.
3. **Open the PR in English.** Use a short action-oriented title. In the description, link the issue, explain the change and affected modules, and report the verification commands and results. Include risks, migration or rollback notes, and platform evidence when relevant. Use `Closes #N` only when the PR fulfills the issue's acceptance criteria. Use a plain reference for partial work. Open a draft while the work is incomplete.
4. **Review the current diff.** A maintainer checks the issue criteria, relevant tests, and compatibility before merge. Obtain one independent approval when a second maintainer is available. When a sole maintainer authors the PR, record the review and verification in the PR. Call out changes to authorization, credentials, plugin permissions, public interfaces, and persisted data so the review covers their impact. Resolve review conversations and rerun affected checks after material changes, including updates from `main` that affect the PR.
5. **Verify before merging.** The PR must be ready, mergeable, and free of unresolved blocking feedback. All required GitHub checks must pass. The full validation suite runs when code is committed/pushed and in CI; during development, use incremental tests for each completed feature. While the workspace workflow is being set up in [Issue #5](https://github.com/lamwimham/Soma/issues/5), run the relevant checks locally and record their results on the PR. Rust changes use the checks in [Development and verification](#development-and-verification) as part of the commit/push validation. For documentation-only changes, check the diff and affected links. A failed applicable check blocks merging.
6. **Squash merge on GitHub.** A maintainer merges the reviewed PR using its title as the squash commit subject. Retain relevant issue references and delete the feature branch after merge. Update linked issues to reflect what shipped. If a merged change needs to be undone, submit a revert PR.

## Target GitHub settings for `main`

- Configure branch protection or a ruleset to require pull requests and resolved review conversations. Block force pushes and branch deletion on `main`.
- Allow squash merges and disable merge commits and rebase merges. Require one approval once two eligible maintainers can review each other's changes.
- Add the workspace CI checks to branch protection after they are available and verified to report on every relevant PR. Keep the check names in GitHub aligned with the workflow. [CI baseline issue](https://github.com/lamwimham/Soma/issues/5)
