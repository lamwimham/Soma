# Soma Development Guide

## Scope and architecture

Soma is a local-first personal-agent workspace in Rust; `src-tauri` is a standalone Tauri host outside the root workspace. The architecture design and ERD describe intent, not guaranteed implementation: verify code, configuration, and tests before relying on a design choice, and record confirmed changes in the maintained English docs.

- [Architecture design (Chinese)](docs/新一代Personal_Agent架构设计方案.docx)
- [Data model and ERD (Chinese)](docs/Personal_Agent数据模型与实体关系图.docx)
- [Workspace architecture](docs/architecture.md)

Dependency direction:

```text
clients / src-tauri -> agent-host -> agent-app -> agent-core <- agent-infra
plugin implementations -> agent-plugin-sdk <- plugin host
```

- `agent-core`: domain models, invariants, and ports; keep concrete adapters out.
- `agent-app`: use cases, context assembly, and bounded orchestration through core ports.
- `agent-infra`: persistence, provider, runtime, communication, and credential adapters.
- `agent-host`: composition root for stores, audit, policy, grants, providers, and workspace tools.
- `src-tauri`: IPC, access controls, UI, and platform bridges; commands validate input and call application use cases. Keep desktop and mobile bridge assumptions separate.
- `plugin-sdk` and `crates/plugins`: stable host-plugin contracts with compatibility for older manifests/plugins, implemented by independent plugins using host-mediated resources.

Read the affected module, its callers, and its tests before editing; keep changes focused and preserve existing behavior and concurrent user edits.

## Maintenance language and internationalization

- Use English for maintained docs, issues, PRs, examples, and public identifiers. Translations may supplement English and must name their source revision. Write essential code comments (invariants, compatibility, security, error handling) in Simplified Chinese.
- Route user-facing strings through a message catalog with stable keys and named arguments, with English as the product fallback; preserve user content and model-response language. Use stable error codes and structured data across SDK/IPC/storage boundaries. Keep approval facts in the same structured request that executes. Store timestamps in UTC, use BCP 47 locale tags, and resolve locale from user preference to platform to `en`.

## Design principles

Local first, with explicit degradation when cloud relays or models are unavailable; eventual consistency for synced state; event-driven bounded work; zero trust and least privilege; separate intent from execution.

## Plugins, permissions, and credentials

- Plugin manifests declare capabilities. The host enforces policy, user grants, and Tauri access controls, denying undeclared outbound access by default. New capabilities require SDK serialization, policy, enforcement, and test updates.
- Risk levels: L1 auto-approves read-only/low-risk local actions; L2 requires a plan, signed approval evidence, and an expiring grant; L3 requires a trusted-device user action.
- Desktop permission modes (updated 2026-12-27): **Read Only** blocks workspace writes and scripts; **Workspace Write** (default) allows writes and runs workspace scripts in a Seatbelt sandbox; the retained **Full Access** compatibility mode allows writes and runs scripts directly. Scripts are workspace `.py`/`.sh`/`.bash` files executed through `run_script`; arbitrary shell command strings are not exposed. The desktop does not show approval cards or macOS/Windows presence prompts: user-initiated model sends, external tools, and MCP actions receive app-signed approval evidence automatically after policy checks. Policy, grant, credential, and audit checks still apply.
- The desktop no longer exposes interactive approval commands or events (`respond_approval`, `approval_session`, `revoke_approval_session`, `approval-requested`, `approval-resolved`). `src-tauri/src/approval.rs` uses an `AutoApprover` and the existing signed challenge, grant, and audit path; no OS LocalAuthentication/Windows Hello adapter is wired.
- Credentials stay behind opaque references and the credential proxy; never put secrets in prompts, logs, manifests, plugin output, or audit. Audit policy-relevant calls with subject, decision, target, result, and time. Desktop provider keys and the approval HMAC key are local app-data files with 0600 permissions; Soma does not use OS Keychain/Credential Manager.

## Data and synchronization

- `agent_did` is the cross-domain agent scope key: enforce it at data boundaries and as the leading column of agent-scoped indexes. Use UUIDv7 and keep DIDs as strings.
- Use SQLite/WAL where recovery requires it; store large bodies, ciphertext, and vectors by reference or in dedicated storage. Schema changes require adapter, index, compatibility, and test updates. Keep deletion traceable and treat jurisdiction as an input to settlement routing.
- Model synchronized/device-replica data separately; test offline updates, reconnects, merges, and conflicts.

## Development and verification

- After each completed feature, run incremental tests for the affected crate, module, or contract (for example, `cargo test -p <crate> --lib`). Do not run the full workspace suite after every feature.
- Run full validation once before committing code: `cargo fmt --all -- --check`, `cargo check --workspace --locked`, `cargo clippy --workspace --locked -- -D warnings`, `cargo test --workspace --locked`, and `cargo +1.89.0 check --workspace --locked`. Validate Tauri configuration and affected platforms separately.
- Keep shared dependencies and the minimum Rust version in the root `Cargo.toml`; recheck the minimum as part of full validation when dependencies change.
- Cover new contracts and boundary conditions with focused tests, including compatibility with old data, retries, and concurrent operations.

## Pull request workflow

- Branch from latest `main`; keep one reviewable purpose per PR with tests, docs, compatibility notes, and no credentials/private data. Open PRs in English with an action title, affected modules, verification results, and risks/migration/platform notes. Use `Closes #N` only when the PR fulfills the issue.
- Review the diff and resolve blocking feedback; record review and verification when the sole maintainer authors it. Required checks must pass: full validation runs at commit/push and in CI, while docs-only PRs check the diff and affected links.
- Protect `main` with pull requests, resolved conversations, and required checks; allow squash merges only and block force-pushes and branch deletion. Squash merge using the PR title, then delete the branch. Revert with a new PR.
