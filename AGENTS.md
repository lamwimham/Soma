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
- `agent-app`: use cases, context assembly, bounded orchestration through core ports.
- `agent-infra`: persistence, provider, runtime, communication, and credential adapters.
- `agent-host`: composition root for stores, audit, policy, grants, providers, and workspace tools.
- `src-tauri`: IPC, access controls, UI, and platform bridges; commands validate input and call application use cases. Keep desktop and mobile bridge assumptions separate.
- `plugin-sdk` and `crates/plugins`: stable host-plugin contracts with compatibility for older manifests/plugins, implemented by independent plugins using host-mediated resources.

Read the affected module, its callers, and its tests before editing; keep changes focused and preserve existing behavior and concurrent user edits.

## Maintenance language and internationalization

- Use English for maintained docs, issues, PRs, examples, and public identifiers. Translations may supplement English and must name their source revision. Write essential code comments (invariants, compatibility, security, error handling) in Simplified Chinese.
- Route user-facing strings through the message catalog with stable keys and named arguments, English as product fallback; preserve user content and model-response language.
- Use stable error codes and structured data across SDK/IPC/storage boundaries; keep approval facts in the structured request that executes. Store timestamps in UTC, use BCP 47 locale tags, and resolve locale from user preference to platform to `en`.

## Design principles

Local first, with explicit degradation when cloud relays or models are unavailable; eventual consistency for synced state; event-driven bounded work; zero trust and least privilege; separate intent from execution.

## Plugins, permissions, and credentials

- Plugin manifests declare capabilities. The host enforces policy, grants, and Tauri access controls, denying undeclared outbound access by default. New capabilities require SDK serialization, policy, enforcement, and test updates.
- Risk levels: L1 auto-approves read-only/low-risk local actions; L2 requires a plan, signed approval evidence, and an expiring grant; L3 requires a trusted-device user action.
- Desktop permission modes: **Read Only** blocks workspace writes and scripts; **Workspace Write** (default) allows writes and runs workspace scripts in a Seatbelt sandbox; **Full Access** is a compatibility mode that runs scripts directly. Scripts are workspace `.py`/`.sh`/`.bash` files under the workspace `scripts/` directory executed through `run_script`; arbitrary shell strings are not exposed. The desktop shows no approval cards or OS presence prompts: user-initiated model sends, external tools, and MCP actions receive app-signed approval evidence automatically after policy checks; policy, grant, credential, and audit checks still apply.
- Credentials stay behind opaque references and the credential proxy; never put secrets in prompts, logs, manifests, plugin output, or audit. Audit policy-relevant calls with subject, decision, target, result, and time. Desktop provider keys and the approval HMAC key are local app-data files with 0600 permissions; Soma does not use OS Keychain/Credential Manager.

## Data and synchronization

- `agent_did` is the cross-domain agent scope key: enforce it at data boundaries and as the leading column of agent-scoped indexes. Use UUIDv7 and keep DIDs as strings.
- Use SQLite/WAL where recovery requires it; store large bodies, ciphertext, and vectors by reference or in dedicated storage. Schema changes require adapter, index, compatibility, and test updates. Keep deletion traceable and treat jurisdiction as an input to settlement routing.
- Model synchronized/device-replica data separately; test offline updates, reconnects, merges, and conflicts.

## Shift-left quality gates

- **Tests first (TDD):** for every behavior change, bug fix, contract, or schema/IPC change, write or update the focused test or contract fixture before implementation (observe the failure), implement until green, and keep a regression test for each fixed bug. Do not defer tests to the end or rely on manual verification.
- **Design the checks with the change:** define invariants, failure modes, compatibility/migration expectations, and security boundaries in the issue or ADR before coding; add negative, denial, retry, timeout, concurrency, and old-data compatibility tests together with the feature.
- **Static/form checks stay in the inner loop:** run formatting, type/compile checks, clippy with `-D warnings`, serialization/schema contract fixtures, IPC/UI syntax checks (`node --input-type=module --check`), and Tauri manifest checks while iterating; fix warnings immediately instead of parking them for PR or CI. Prefer type-level invariants, newtypes, and exhaustive matching over unchecked strings at boundaries.
- **Deterministic tests:** use fake ports, temporary directories, and fixed clocks; never require network, real credentials, or timing sleeps. Cover happy paths, negative paths, and stable error codes.
- **Evidence with docs:** update affected English docs and issue/PR acceptance notes in the same change; docs-only PRs check the diff and affected links.

## Development and verification

- After each completed feature, run incremental tests for the affected crate, module, or contract (for example, `cargo test -p <crate> --lib`). Do not run the full workspace suite after every feature.
- Run full validation once before committing/pushing: `cargo fmt --all -- --check`, `cargo check --workspace --locked`, `cargo clippy --workspace --locked -- -D warnings`, `cargo test --workspace --locked`, and `cargo +1.89.0 check --workspace --locked`. Validate Tauri configuration and affected platforms separately (`src-tauri` is a separate workspace).
- Keep shared dependencies and the minimum Rust version in the root `Cargo.toml`; recheck the minimum as part of full validation when dependencies change. CI is a backstop, not the first feedback loop: keep local validation equivalent to CI and do not push known failures.
- Release versions and tags follow [docs/versioning.md](docs/versioning.md): bump the root `Cargo.toml` workspace version, `src-tauri/Cargo.toml`, and `src-tauri/tauri.conf.json` together, refresh both lockfiles, update `CHANGELOG.md`, and run `python3 scripts/check-release-version.py`; never bump versions in feature PRs or move/reuse existing tags.

## Pull request workflow

- Branch from latest `main`; keep one reviewable purpose per PR with tests, docs, compatibility notes, and no credentials/private data. Open PRs in English with an action title, affected modules, verification results, and risks/migration/platform notes. Use `Closes #N` only when the PR fulfills the issue.
- Review the diff and resolve blocking feedback; record review and verification when the sole maintainer authors it. Required checks must pass before merge.
- Protect `main` with pull requests, resolved conversations, and required checks; allow squash merges only and block force-pushes and branch deletion. Squash merge using the PR title, then delete the branch. Revert with a new PR.
