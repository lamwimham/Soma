<p align="center">
  <picture>
    <source srcset="assets/logo.webp" type="image/webp">
    <img src="assets/logo.png" width="176" alt="Soma mascot">
  </picture>
</p>

<h1 align="center">Soma</h1>

<p align="center">
  <strong>A local-first personal agent that lives on your devices, keeps its memory there,<br>
  and asks before it acts.</strong>
</p>

<p align="center">
  <img alt="Status: pre-alpha" src="https://img.shields.io/badge/status-pre--alpha-C98B74?style=flat-square">
  <img alt="Milestone: Desktop MVP (M0–M3)" src="https://img.shields.io/badge/milestone-Desktop%20MVP-23262E?style=flat-square">
  <img alt="Rust 1.89+" src="https://img.shields.io/badge/rust-1.89%2B-23262E?style=flat-square&logo=rust&logoColor=white">
  <img alt="Platforms: macOS, Windows" src="https://img.shields.io/badge/platform-macOS%20%C2%B7%20Windows-23262E?style=flat-square">
  <img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-23262E?style=flat-square">
</p>

## What Soma is

Soma is an early-stage, local-first Personal Agent. One agent works across desktop, mobile, and edge devices while its owner controls its identity, memory, and sensitive actions. The agent keeps its state on the device it runs on, degrades to a usable local workflow when a provider is unreachable, and routes every external effect through policy, approval, and a scoped grant.

## Product attributes

| Attribute | Value |
| --- | --- |
| Product | Soma — a local-first personal agent |
| Category | On-device AI agent with a persistent identity and local memory |
| Form factor | Native desktop application; mobile and edge nodes follow |
| Launch platforms | macOS 14+ on Apple silicon (local MVP); Windows 11 x64 is post-MVP |
| Core runtime | Rust 1.89+; one portable domain and application core behind platform clients |
| Local data | SQLite store for conversations, memory, and task state, with migrations and restart recovery |
| Model access | Provider-agnostic model port; DeepSeek adapter scaffold; user-supplied credentials kept out of prompts and logs |
| Memory | Agent-scoped long-term memory with explicit retention and a local retrieval path |
| Skills | First-class `SKILL.md` bundles, discovered from local roots and loaded lazily through a built-in `load_skill` tool |
| Tool calling | Schema-validated model tool calls through a bounded loop; workspace scripts run under Seatbelt in Workspace Write; every side effect audited per action |
| Extensibility | Wasm plugins and configured MCP capabilities; native plugins limited to reviewed code |
| Security model | Desktop permission modes (Read Only, Workspace Write, Full Access) with action policy, automatic app-signed approval evidence, single-use scoped grants, credential proxy, and local audit |
| Identity | Separate identities for the owner, the agent (DID), and each device |
| Sync | End-to-end encrypted CRDT across devices (planned, M4) |
| Interface language | English first; catalog-backed localization with locale fallback |
| Status | Pre-alpha — local macOS MVP complete (M0–M3); windowed acceptance recorded; Windows, notarization, and MCP connection editing are post-MVP ([alignment](docs/milestone-alignment.md)) |
| License | Apache-2.0 |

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
| `src-tauri` | Desktop IPC, access controls, platform integration, and the Tauri shell; the static UI lives in `ui/`. Its manifest is outside the root Cargo workspace. |

The planned host evaluates policy, verifies approval, enforces scoped grants, isolates credentials, limits execution, and records audit events. A plugin manifest declares requested capabilities. The host authorizes their use. Mobile builds will use Wasm and MCP without native dynamic loading.

## Project status

The repository contains the Rust workspace (`agent-core`, `agent-app`, `agent-infra`, `agent-host`), the plugin SDK and Wasm runtime, the MCP client/adapters, the host composition root, and the Tauri shell with its IPC commands. Headless integration tests cover the shared model/tool loop, local memory, on-demand Skills, automatic app-signed evidence, single-use grants, audit, Wasm tools, and MCP lifecycle/tools/resources/remote Skills. The desktop UI under `ui/` ships the B · Rooms Chat slice (conversation, first-run provider setup, streamed assistant text, automatic app-signed approval evidence, Results, Memory, Skills, and MCP drawers, Stop/Retry; [desktop UI direction](docs/desktop-ui-rooms.md)). The local macOS MVP acceptance is complete (see [desktop acceptance](docs/desktop-acceptance.md)); Windows x64, notarization, MCP connection configuration/credential references (#149), and sandboxed workspace script execution (#151, in progress) are post-MVP. The Voice room, deliverables, and router/worker sessions remain recorded post-MVP follow-ups. Passkeys, DID/VC, CRDT sync, device pairing, failover, plugin distribution, and DePIN settlement remain planned for M4–M7. See [milestone alignment](docs/milestone-alignment.md).

## Roadmap

| Milestone | Outcome |
| --- | --- |
| M0 Foundations and contracts | Confirm release scope, module contracts, and the CI baseline. |
| M1 Security kernel | Define action policy, approval, scoped grants, credential protection, and local audit. |
| M2 Local desktop agent | Deliver a Tauri conversation workflow with scoped local memory, first-class `SKILL.md` discovery/loading, a bounded tool loop for built-in memory and Skill actions, a model provider, and English UI copy backed by a message catalog. |
| M3 Controlled tools | Extend tool calling to Wasm and configured MCP capabilities through host-enforced permissions. Ship the desktop MVP after M0–M3 meet their exit criteria. |
| M4 Identity and sync | Pair devices and synchronize encrypted state using CRDTs. |
| M5 Resilience and edge nodes | Resume eligible tasks using heartbeats, snapshots, and failover policy. |
| M6 Plugin ecosystem | Verify plugin artifacts and support discovery, installation, updates, and revocation. |
| M7 Distributed compute | Route and settle workloads within authorization, cost, and jurisdiction constraints. |

Follow the delivery plan and acceptance criteria in the [desktop MVP scope](docs/desktop-mvp.md), [development roadmap](docs/development-roadmap.md), [tracking issue #1](https://github.com/lamwimham/Soma/issues/1), and [GitHub milestones](https://github.com/lamwimham/Soma/milestones).

The [Agent capability design](docs/agent-capabilities.md) distinguishes memory, Skills, tool calling, and MCP. The English [workspace architecture](docs/architecture.md) records current dependencies and planned host wiring. Original references are in Chinese. [Architecture design](docs/新一代Personal_Agent架构设计方案.docx) · [Data model and ERD](docs/Personal_Agent数据模型与实体关系图.docx) · [Security module plan](docs/security-module-plan.md)

## Getting started

Use stable Rust and Cargo for normal development. The workspace supports Rust 1.89 or newer with the current lockfile. Verify the minimum with `cargo +1.89.0 check --workspace --locked`.

```sh
cargo fmt --all -- --check
cargo check --workspace --locked
cargo test --workspace --locked
cargo clippy --workspace --locked -- -D warnings
```

GitHub Actions runs these checks on stable Rust and checks the locked build again on the minimum toolchain; the `Tauri desktop (macOS)` job checks the locked desktop host. The workflow covers the root workspace crates. A Windows x64 desktop job is post-MVP (#113). [Rust workspace workflow](.github/workflows/rust-workspace.yml)

## Brand assets

The mark ships as WebP at 768 px ([`assets/logo.webp`](assets/logo.webp), 19 KB) with a PNG fallback at 512 px ([`assets/logo.png`](assets/logo.png), 244 KB). The 1240 px master ([`assets/logo-source.webp`](assets/logo-source.webp), 61 KB) holds the cropped export. The character is a small bone-white body with a two-leaf sprout: a container for identity and memory, with no antenna and no device chrome.

## Contributing and language

English is the working language for maintained documentation, issue tracking, pull requests, and release notes. Write essential code comments in Simplified Chinese. For discussions that start in another language, record decisions and action items in English. Translations can link back to the English source and record which revision they cover.

The desktop MVP starts with English. M2 establishes message catalogs and locale fallback so later releases can add languages without changing domain rules or protocol identifiers. The first additional locale and release scope will be selected after the foundation is in place.

Read the maintenance and internationalization conventions in [AGENTS.md](AGENTS.md).
