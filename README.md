# Soma

Soma is an early-stage, local-first Personal Agent. The goal is for one agent to work across desktop, mobile, and edge devices while its owner controls its identity, memory, and sensitive actions.

## Design goals

- **Local first.** Keep core workflows and personal data on the user's device wherever possible.
- **Event driven.** Wake tasks in response to events and schedules.
- **Portable Rust core.** Share domain and application logic across platform-specific interfaces.
- **Eventual consistency.** Use CRDTs for state that needs offline editing and cross-device synchronization.
- **Least privilege.** Authorize sensitive actions, plugin capabilities, and credential use at runtime.
- **User-owned identity.** Give the human owner, agent, and devices distinct identities.

## Architecture

```text
Tauri and other clients -> agent-app -> agent-core <- agent-infra
Plugin implementations -> agent-plugin-sdk <- plugin host
```

| Module | Responsibility |
| --- | --- |
| `crates/core` | Domain types, invariants, and stable ports. |
| `crates/app` | Application use cases and workflow orchestration. |
| `crates/infra` | Persistence, model providers, runtimes, and external I/O adapters. |
| `plugin-sdk/rust-sdk` | Plugin manifests and host–plugin contracts. |
| `crates/plugins/*` | Independently packaged capabilities such as memory storage and model providers. |
| `src-tauri` | Planned desktop and mobile IPC, access controls, and platform integration. Its manifest is outside the root Cargo workspace. |

The planned host evaluates policy, verifies approval, enforces scoped grants, isolates credentials, limits execution, and records audit events. A plugin manifest declares requested capabilities. The host authorizes their use. Mobile builds will use Wasm and MCP without native dynamic loading.

## Project status

The repository contains a Rust workspace, a draft plugin manifest, and Tauri scaffolding. Passkeys, DID/VC, CRDT sync, sandboxed plugins, credential proxying, audit-chain verification, failover, and DePIN settlement are planned capabilities. The runnable desktop application is part of M2.

## Roadmap

| Milestone | Outcome |
| --- | --- |
| M0 Foundations and contracts | Confirm release scope, module contracts, and the CI baseline. |
| M1 Security kernel | Define action policy, approval, scoped grants, credential protection, and local audit. |
| M2 Local desktop workflow | Deliver a Tauri workflow with SQLite memory, a model provider, and English UI copy backed by a message catalog. |
| M3 Controlled tools | Run Wasm and MCP tools through host-enforced permissions. Ship the desktop MVP after M0–M3 meet their exit criteria. |
| M4 Identity and sync | Pair devices and synchronize encrypted state using CRDTs. |
| M5 Resilience and edge nodes | Resume eligible tasks using heartbeats, snapshots, and failover policy. |
| M6 Plugin ecosystem | Verify plugin artifacts and support discovery, installation, updates, and revocation. |
| M7 Distributed compute | Route and settle workloads within authorization, cost, and jurisdiction constraints. |

Follow the delivery plan and acceptance criteria in the [desktop MVP scope](docs/desktop-mvp.md), [development roadmap](docs/development-roadmap.md), [tracking issue #1](https://github.com/lamwimham/Soma/issues/1), and [GitHub milestones](https://github.com/lamwimham/Soma/milestones).

The English [workspace architecture](docs/architecture.md) records current dependencies and planned host wiring. Original references are in Chinese. [Architecture design](docs/新一代Personal_Agent架构设计方案.docx) · [Data model and ERD](docs/Personal_Agent数据模型与实体关系图.docx) · [Security module plan](docs/security-module-plan.md)

## Getting started

Use stable Rust and Cargo for normal development. The workspace supports Rust 1.89 or newer with the current lockfile. Verify the minimum with `cargo +1.89.0 check --workspace --locked`.

```sh
cargo fmt --all -- --check
cargo check --workspace --locked
cargo test --workspace --locked
cargo clippy --workspace --locked -- -D warnings
```

GitHub Actions runs these checks on stable Rust and checks the locked build again on the minimum toolchain. The workflow covers the six crates in the root workspace. Tauri application setup and platform builds are scheduled for M2. [Rust workspace workflow](.github/workflows/rust-workspace.yml)

## Contributing and language

English is the working language for maintained documentation, issue tracking, pull requests, and release notes. Write essential code comments in Simplified Chinese. For discussions that start in another language, record decisions and action items in English. Translations can link back to the English source and record which revision they cover.

The desktop MVP starts with English. M2 establishes message catalogs and locale fallback so later releases can add languages without changing domain rules or protocol identifiers. The first additional locale and release scope will be selected after the foundation is in place.

Read the maintenance and internationalization conventions in [AGENTS.md](AGENTS.md).
