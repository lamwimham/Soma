# Desktop MVP security decisions

This record defines the desktop trust boundary for M1 policy and M3 tools. The local MVP target is macOS on Apple silicon; Windows 11 on x64 is post-MVP. The host treats the webview, model responses, plugin code, and remote services as untrusted input. [Desktop MVP scope](desktop-mvp.md) · [Security module plan](security-module-plan.md)

## Trust boundaries

| Boundary | Required enforcement |
| --- | --- |
| Webview to Tauri IPC | Expose only intended commands via Tauri ACL. Validate payloads and derive identity from the host session. The application evaluates authorization before calling adapters. |
| Model response to application | Treat suggested actions as requests. The host resolves the target, scope, and risk from its own action catalog. |
| Application to Wasm and MCP | Wasm has no ambient filesystem, network, or process access. The host bounds resources and rechecks each exposed capability. MCP uses configured destinations and the same scoped checks for calls. |
| Application to OS credential store and outbound adapter | Hold real provider credentials in protected storage and inject them at the authorized request boundary. Inputs to the model and plugins, outbound diagnostic records, and audit carry only scoped references and safe metadata. |
| Application to local audit store | Record decisions and execution outcomes with a request ID. Write required authorization evidence before an L2 side effect. If that write fails, withhold the operation. |
| Device to future sync relay | In M4 the relay may carry encrypted state. It never grants tool authority. Reconnecting devices must refresh revocation state and obtain new grants where required. |

## Conversation Markdown rendering

Model reply text is untrusted. `ui/markdown.js` uses the vendored `marked` v18.4.4 lexer only
(pinned, MIT notice in `THIRD_PARTY_NOTICES.md`) and maps tokens to an allowlisted DOM element set
with `document.createElement` and `textContent`; it never calls `marked.parse()` or uses
`innerHTML`/HTML strings. Raw HTML block/inline tokens render as literal text; unknown and deeply
nested tokens fall back to bounded literal text. Links are non-navigating copy-only labels for
`http`/`https` URLs only — other schemes and relative URLs are stripped and no `<a href>` is
created. Images render as non-loading placeholders with no `<img>` and no outbound fetch. Code copy
uses the browser clipboard API with a local fallback. Tests in `scripts/test-markdown.mjs` cover
raw HTML, unsafe protocols, event/style attributes, images, malformed input, nesting depth,
CJK/entities, and streaming reuse; a future external-link bridge must be UI-initiated, allow only
`http`/`https`, and use separate OS opener argv rather than WebView navigation. Structured turn,
reasoning, and tool rows keep model text, reasoning, and tool result bodies as literal text via
DOM APIs; tool file-open actions only pass validated result-relative paths to the existing
workspace Preview/native-open boundary. Persisted assistant blocks (reasoning/text/tool-call
references) and tool durations are local conversation data and never enter model context or
audit metadata. Live `model-stream` reasoning/tool events carry only bounded display fields
(call id, tool name, state, bounded summary, outcome, optional duration): arguments, result
bodies, and raw tool output never cross that event channel or enter logs/audit. Live events carry
the turn `request_id`, are emitted only to the originating window, and are ignored by the frontend
when they do not match the active stream. Response byte
budgets are enforced during stream accumulation: exceeding the configured limit stops observer
deltas, signals the transport/credential stream chain to stop reading without flushing pending
redaction tails, and returns `response_limit` without persisting partial output.

## Initial action catalog

The catalog is an allowlist. The host denies unknown actions, missing policy, and requests outside the declared resource scope. Policy can raise risk when context warrants it.

| Entry and action | Initial disposition | Enforcement point |
| --- | --- | --- |
| IPC conversation open, list, and scoped local memory read | L1 | Application checks agent ownership before calling SQLite. |
| IPC latest compaction checkpoint read | L1 | Application reads the latest checkpoint for the current agent/conversation scope; summary text is bounded to 16 KiB and treated as untrusted literal content; no secrets or raw internal errors cross the boundary. |
| IPC conversation save and scoped local memory write | L1 | Application checks the owner and resource. An action with a wider destructive scope requires its own classification. |
| Create or replace a file inside the configured Agent workspace | L1, mode-gated | The host resolves `write_file` relative to a configured workspace root and rejects absolute paths, traversal, symlink escapes, directories, and non-file targets. Writes are atomic and record a `workspace.write` action. **Read Only** returns `permission_denied`; **Workspace Write** and **Full Access** allow the existing workspace-contained path. The workspace root defaults to `~/SomaWorkspace`, can be set with `workspace_root` in `settings.json`, and can be changed from the UI by choosing an existing absolute folder; `set_workspace_root` rejects active turns, persists the non-secret path atomically, and rebuilds the runtime so list/read/write/script tools follow the same root. |
| Open a workspace file in a native application | User-initiated | `open_workspace_file` resolves and canonicalizes the target under the workspace root, rejects traversal, symlink escapes, directories and missing files, then launches `/usr/bin/open` with separate argv entries and no shell interpolation. `open_workspace_file_with` additionally validates the chosen Open With… application as an existing absolute `.app` directory; `list_open_with_applications` only scans installed application folders, skips symlinks and bounds results. These commands are UI-initiated only and are not registered as model/plugin tools. Failures return stable `workspace_invalid_path` / `workspace_not_found` / `workspace_unavailable` / `workspace_open_unavailable` codes. |
| Use an interactive workspace terminal | L2, automatic evidence, mode-gated | `terminal.open`, `terminal.input`, and `terminal.close` are local L2 Script actions. Every open/close and input dispatch (metadata only: terminal id, byte count, or size) passes policy, automatic app-signed evidence, single-use grant, and audit; raw input/output and environment never enter audit. **Read Only** returns `permission_denied` and records an audit denial for `terminal.open`/`terminal.input` (close remains available for cleanup). **Workspace Write** runs the PTY shell under the shared Seatbelt profile (workspace + per-session `0700` temp dir + system/toolchain paths + `/dev/tty`; network denied; scrubbed environment). **Full Access** runs directly with a scrubbed environment. Closing a tab or dropping the host kills the process group (`SIGKILL` to the PTY session group). See [terminal sessions](terminal.md). |
| Run a workspace script file | L2, automatic evidence, mode-gated | `run_script` accepts only `.py`, `.sh`, or `.bash` regular files inside the workspace and explicit argv entries. **Read Only** returns `permission_denied`; **Workspace Write** runs the interpreter under a Seatbelt profile limited to the workspace plus a per-run temporary directory, with network access denied; **Full Access** runs directly. The child environment is scrubbed, the process group is killed on timeout/cancellation, and output is bounded. No arbitrary shell command string is accepted. See [script execution](script-execution.md). |
| Send a conversation request to the configured model provider | L2, automatic evidence | The desktop auto-approves `model.invoke` internally with app-signed evidence; there is no approval card or OS presence check. Policy still checks the destination and data scope, and the request still passes the credential boundary and audit. Privacy of outbound data is a separate follow-up: [data localization and redaction](backlog/data-localization-and-redaction.md). |
| Add or replace one provider credential in settings | User-operated | The platform host verifies the user and stores the credential through the vault. The agent and plugins have no credential management command. |
| Invoke a scoped, read-only local Wasm capability | L1 | The plugin host verifies the manifest, policy, and resource scope. |
| Invoke a Wasm host function or MCP action that changes external state | L2, automatic evidence | The controlled host automatically signs and verifies approval evidence and consumes a fresh grant for the action, target or recipients, resource, and plugin artifact. No approval card or OS presence check is shown in any permission mode. Check the same data again at the adapter. |
| Transfer money, sign an agreement, disclose a secret, spawn an arbitrary process, or irreversibly delete critical records | L3 | The policy denies agent execution. The user performs the action directly through a trusted application or system interface. |

## Local policy contract

`LocalPolicy` evaluates a prepared action against a host-loaded JSON document. The host verifies the identity and device for the action's owner, agent, and task, supplies the policy revision when preparing the action, and selects the current policy when evaluating it. The result carries the action binding, decision, reason, and the available risk and policy revision. An allow or approval-required result includes the effective data limit and any required plugin capability. The application uses a decision only with its bound action and current revision. Bump the revision every time policy content changes.

The code's desktop catalog defines the baseline. Policy schema version `1` requires a nonzero `revision` and a list of `rules`. Each rule specifies an `action_id` and a `max_data_scope` of `public`, `agent_private`, or `sensitive`, in that order. An omitted `destination` matches a local action. An HTTPS destination matches the exact normalized endpoint. An optional `resource` limits the rule to an exact agent-scoped reference. MCP rules require an explicit server/tool reference and an HTTPS endpoint. The v1 catalog classifies HTTP MCP calls as L2. The M3 transport work must define how configured stdio servers enter policy. [Policy fixture](../crates/core/tests/fixtures/desktop-policy-v1.json)

The initial Wasm actions require an exact plugin identity and artifact digest in the rule. The host provides the SDK manifest associated with the verified artifact. The evaluator checks the Wasm runtime and the action's required capability, then enforces the policy rule. An optional `risk_floor` raises the risk for a matching rule. Where rules match the same action, destination, resource, and artifact, the evaluator takes the highest risk floor and enforces the narrowest data limit.

Every action needs a matching rule. The optional `deny_actions` list blocks an action across all rules. Catalog L3 actions and actions elevated to L3 can run only through trusted user-operated paths. A missing or invalid document, stale revision, unverified subject, mismatched scope, or unknown action denies execution. The `ActionNotAllowed` and `PolicyRevisionMismatch` reasons serialize as `action_not_allowed` and `policy_revision_mismatch`. Update consumers of policy reasons before exposing the new codes through an external interface. [Core security contract](../crates/core/README.md#security-action-contract)

## L2 approval evidence contract

The host starts approval evidence only after local policy returns `require_approval` at L2 for the prepared action and its revision. The desktop issues that evidence automatically through its app-key `AutoApprover` for every policy-gated L2 action, including user-initiated model sends, external tools, MCP calls, and MCP reads. There is no approval card, user choice, session delegation, or OS presence check. Every path still binds the same challenge, consumes a grant, and writes audit records.

Challenge version 2 signs the compact JSON tuple `["soma.l2_approval",2,binding,nonce,max_uses,issued_at,expires_at]`. Version 2 adds the positive bounded use count to the signed challenge. The binding covers the complete prepared action. The nonce is a new random UUID per challenge. UTC expiry is exclusive. The host supplies a positive challenge lifetime and checks trusted time before and after platform verification. Clock failure, rollback during the observed window, or expiry prevents issuance. Version 1 approval evidence has no use-count claim and cannot be upgraded into a version 2 issuance input. The verifier interface receives the decoded challenge fields and exact signing bytes from its versioned contract.

Only the host supplies an `ApprovalVerifier`. The desktop `AutoVerifier` verifies the cryptographic proof against the challenge; user presence is not part of the current desktop contract because no interaction is asked for. The verifier returns a safe evidence reference or a structured failure. The kernel challenge, grant, and audit contract is unchanged; OS-specific user-verification evidence is no longer a desktop prerequisite. [Desktop approval evidence issue](https://github.com/lamwimham/Soma/issues/24)

Verification consumes the challenge and yields a non-cloneable issuance input with the action binding, evidence reference, nonce, and expiry. The store must atomically finalize the nonce with grant issuance and recheck the current authorization context, revision, and expiry. It owns replay protection across duplicate requests and restarts. Raw evidence stays at the verification boundary. [Atomic grant store issue](https://github.com/lamwimham/Soma/issues/25)

The issuance input carries a bounded use count. A normal L2 request uses one. A caller that needs a bounded repeated action must request an explicit positive count before verification, and every consume decrements the same grant in the write transaction. A stale policy, changed binding, revoked device or artifact, expired grant, clock rollback, or unavailable store rejects the consume without restoring the count.

The local grant adapter uses SQLite WAL, full synchronous durability, and immediate transactions. Its schema version is independent from application tables. Policy revision increases monotonically. Every operation persists the last observed UTC time. A backwards or unavailable clock denies the operation, including after a process restart. Each successful use records the bound attempt and use number in the same transaction as the decrement. A SQLite busy, disk, or statement error maps to `storage_unavailable`; callers never dispatch an action after a failed consume. Local grant, device, and artifact revocations persist and apply to outstanding records.

## Credential vault and authorized outbound boundary

`CredentialReference` is an opaque UUID in serialized user configuration. The host restores its owner, agent, action, provider, exact HTTPS destination, and validity interval by resolving that UUID through the trusted credential catalog. A caller-supplied UUID cannot provide trusted scope metadata. The agent, model, plugin, and ordinary application workflow receive references only. User-operated host settings call the vault port to add, atomically replace, or revoke a credential. Core has no credential lookup operation that returns secret bytes.

The application routes a prepared outbound action and its L2 grant through `CredentialProxy`. The trusted infrastructure boundary verifies the current action policy and atomically consumes the grant before checking the credential catalog or resolving secret material. The catalog holds only scope and revocation metadata. The separate secret vault is not queried for denied, expired, mismatched, or catalog-revoked references. Before sending, the boundary rechecks catalog state and expiry in case the secret-store read took time. It binds the prepared action to the same credential reference, owner, agent, provider resource, action, exact endpoint, and lifetime. Missing, revoked, or unavailable credentials fail with structured codes that omit provider diagnostics and secret values. Failed credential retrieval consumes the single-use authorization and requires a new authorization before retry; all desktop L2 actions obtain that authorization automatically with app-signed evidence.

The secret exists only as a zeroized value in the trusted connector and an authorization header for one request. The HTTP transport disables redirects and cannot change the destination after authorization. A 3xx response is denied without a follow-up request. The response type has no serialization contract or secret-bearing debug output, and the boundary removes an echoed token before returning the provider body. Credential material never enters model input, plugin calls, grant records, action logs, or audit events. The desktop local-file credential store implements this boundary; OS-protected vaults are no longer used. Provider-specific connectors are M2 integrations. User-initiated model sends, external tools, and MCP actions obtain credential grants automatically in every permission mode.

## Decisions and follow-up

| Decision | Scope and rationale |
| --- | --- |
| Automatic approval evidence (2026-12-27) | Every policy-gated desktop L2 action — model sends, external tools, MCP calls, and MCP reads — receives app-signed approval evidence automatically. The desktop removed approval cards, Allow/Deny choices, session chips, interactive approval commands/events, and macOS LocalAuthentication/Windows Hello prompts. Policy, challenge binding, single-use grants, credential checks, and audit remain. Data minimization and redaction are tracked in [data localization and redaction](backlog/data-localization-and-redaction.md). |
| Workspace folder choice (2026-12-28) | `choose_workspace_folder` runs the native picker through the Rust-side `tauri-plugin-dialog` registration (no frontend dialog capability is granted). `set_workspace_root` accepts only an existing absolute directory, canonicalizes it, refuses while a turn is active, writes only the non-secret path to `settings.json`, and replaces the host runtime. `workspace_list`/`workspace_read` remain read-only, bounded, and confined to the selected root; writes and scripts use the same root. A missing or invalid saved root falls back to the default `~/SomaWorkspace` at startup. |
| Permission modes (updated 2026-12-27) | Modes persist in `settings.json`: **Read Only** refuses workspace writes; **Workspace Write** (default) allows writes inside the workspace; **Full Access** is retained as a compatibility mode with the same workspace writes. Modes no longer change approval behavior or manage sessions. Legacy `external_tools_trusted: true` migrates to **Full Access**; false/absent migrates to **Workspace Write**. |
| Local credential storage (2026-12-26) | Provider API keys live in `credentials.json` and the approval HMAC key in `approval-signing-key`, both app-data files with 0600 permissions on Unix. Soma removed OS Keychain/Credential Manager access to eliminate authorization prompts. Legacy Keychain entries are not read or migrated; a saved provider without a local credential requires the API key to be re-entered. |
| M1 approval contract | Bind evidence to a normalized action and actual parameters, agent, device, task, plugin artifact where applicable, destination, policy version, nonce, and expiry. The host verifies it and consumes the grant atomically. Labels and translated strings do not enter the signed value. Reissue approval whenever an action parameter changes. |
| M1 desktop approval adapter (retired for desktop) | The desktop no longer calls an OS user-verification adapter. The app-key `AutoApprover` remains internal evidence signing; OS presence, locked-device behavior, and session delegation are no longer desktop acceptance rows. |
| M3 native plugins | Limit the desktop MVP to built-in, reviewed native code. Third-party native code shares the host process and falls outside the MVP isolation model. Wasm and explicitly configured MCP are the extension paths for M3. |
| M1 audit | Store timestamp, decision and reason code, subject and action identifiers, approval reference, and outcome. Keep contents of prompts, credentials, and private request payloads out. Specify local retention, removal, and export in M1. Validate a hash chain against an available trusted checkpoint. Determine export protection and any remote anchoring separately because they establish a different trust boundary. |
| M4 expiry and revocation across devices | M1 grants are local, scoped, short-lived, and non-transferable. M4 must choose the maximum offline grant age, how revocation propagates, and which work pauses when the device cannot establish current authorization. Resumed execution on another device requires a new decision and grant. |

Permission and credential interfaces can now be implemented against the M1 policy and audit contracts. Audit retention choices remain tracked at their stated milestone. [Development roadmap](development-roadmap.md)
