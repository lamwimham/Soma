# Desktop MVP security decisions

This record defines the desktop trust boundary for M1 policy and M3 tools. The launch targets are macOS on Apple silicon and Windows 11 on x64. The host treats the webview, model responses, plugin code, and remote services as untrusted input. [Desktop MVP scope](desktop-mvp.md) · [Security module plan](security-module-plan.md)

## Trust boundaries

| Boundary | Required enforcement |
| --- | --- |
| Webview to Tauri IPC | Expose only intended commands via Tauri ACL. Validate payloads and derive identity from the host session. The application evaluates authorization before calling adapters. |
| Model response to application | Treat suggested actions as requests. The host resolves the target, scope, and risk from its own action catalog. |
| Application to Wasm and MCP | Wasm has no ambient filesystem, network, or process access. The host bounds resources and rechecks each exposed capability. MCP uses configured destinations and the same scoped checks for calls. |
| Application to OS credential store and outbound adapter | Hold real provider credentials in protected storage and inject them at the authorized request boundary. Inputs to the model and plugins, outbound diagnostic records, and audit carry only scoped references and safe metadata. |
| Application to local audit store | Record decisions and execution outcomes with a request ID. Write required authorization evidence before an L2 side effect. If that write fails, withhold the operation. |
| Device to future sync relay | In M4 the relay may carry encrypted state. It never grants tool authority. Reconnecting devices must refresh revocation state and obtain new grants where required. |

## Initial action catalog

The catalog is an allowlist. The host denies unknown actions, missing policy, and requests outside the declared resource scope. Policy can raise risk when context warrants it.

| Entry and action | Initial disposition | Enforcement point |
| --- | --- | --- |
| IPC conversation open, list, and scoped local memory read | L1 | Application checks agent ownership before calling SQLite. |
| IPC conversation save and scoped local memory write | L1 | Application checks the owner and resource. An action with a wider destructive scope requires its own classification. |
| Send a conversation request to the configured model provider | L2 | Present the destination and approved data scope. A user-initiated submit can supply approval only when the trusted UI captures those facts and binds them to the exact request. The provider adapter enforces the bound destination. |
| Add or replace one provider credential in settings | User-operated | The platform host verifies the user and stores the credential through the vault. The agent and plugins have no credential management command. |
| Invoke a scoped, read-only local Wasm capability | L1 | The plugin host verifies the manifest, policy, and resource scope. |
| Invoke a Wasm host function or MCP action that changes external state | L2 | The controlled host consumes a fresh grant for the action, target or recipients, resource, and plugin artifact. Check the same data again at the adapter. |
| Transfer money, sign an agreement, disclose a secret, spawn an arbitrary process, or irreversibly delete critical records | L3 | The policy denies agent execution. The user performs the action directly through a trusted application or system interface. |

## Local policy contract

`LocalPolicy` evaluates a prepared action against a host-loaded JSON document. The host verifies the identity and device for the action's owner, agent, and task, supplies the policy revision when preparing the action, and selects the current policy when evaluating it. The result carries the action binding, decision, reason, and the available risk and policy revision. An allow or approval-required result includes the effective data limit and any required plugin capability. The application uses a decision only with its bound action and current revision. Bump the revision every time policy content changes.

The code's desktop catalog defines the baseline. Policy schema version `1` requires a nonzero `revision` and a list of `rules`. Each rule specifies an `action_id` and a `max_data_scope` of `public`, `agent_private`, or `sensitive`, in that order. An omitted `destination` matches a local action. An HTTPS destination matches the exact normalized endpoint. An optional `resource` limits the rule to an exact agent-scoped reference. MCP rules require an explicit server/tool reference and an HTTPS endpoint. The v1 catalog classifies HTTP MCP calls as L2. The M3 transport work must define how configured stdio servers enter policy. [Policy fixture](../crates/core/tests/fixtures/desktop-policy-v1.json)

The initial Wasm actions require an exact plugin identity and artifact digest in the rule. The host provides the SDK manifest associated with the verified artifact. The evaluator checks the Wasm runtime and the action's required capability, then enforces the policy rule. An optional `risk_floor` raises the risk for a matching rule. Where rules match the same action, destination, resource, and artifact, the evaluator takes the highest risk floor and enforces the narrowest data limit.

Every action needs a matching rule. The optional `deny_actions` list blocks an action across all rules. Catalog L3 actions and actions elevated to L3 can run only through trusted user-operated paths. A missing or invalid document, stale revision, unverified subject, mismatched scope, or unknown action denies execution. The `ActionNotAllowed` and `PolicyRevisionMismatch` reasons serialize as `action_not_allowed` and `policy_revision_mismatch`. Update consumers of policy reasons before exposing the new codes through an external interface. [Core security contract](../crates/core/README.md#security-action-contract)

## L2 approval evidence contract

The host starts an approval only after local policy returns `require_approval` at L2 for the prepared action and its revision. The trusted approval surface reads the operation, destination, resource, data scope, and effect details from that same immutable action. It formats expiry and any labels at display time. A user-initiated send uses the same verification path when it supplies consent for an outbound action.

Challenge version 2 signs the compact JSON tuple `["soma.l2_approval",2,binding,nonce,max_uses,issued_at,expires_at]`. Version 2 adds the positive bounded use count to the signed challenge. The binding covers the complete prepared action. The nonce is a new random UUID per challenge. UTC expiry is exclusive. The host supplies a positive challenge lifetime and checks trusted time before and after platform verification. Clock failure, rollback during the observed window, or expiry prevents issuance. Version 1 approval evidence has no use-count claim and cannot be upgraded into a version 2 issuance input. The verifier interface receives the decoded challenge fields and exact signing bytes from its versioned contract.

Only the host supplies an `ApprovalVerifier`. That adapter must verify the cryptographic proof, challenge, user verification, and credential association with the action's owner and device. Ordinary UI events may start the interaction. Verified platform evidence is required to complete it. The verifier returns a safe evidence reference or a structured failure. Platform validation is tracked separately. [Desktop approval evidence issue](https://github.com/lamwimham/Soma/issues/24)

Verification consumes the challenge and yields a non-cloneable issuance input with the action binding, evidence reference, nonce, and expiry. The store must atomically finalize the nonce with grant issuance and recheck the current authorization context, revision, and expiry. It owns replay protection across duplicate requests and restarts. Raw evidence stays at the verification boundary. [Atomic grant store issue](https://github.com/lamwimham/Soma/issues/25)

The issuance input carries a bounded use count. A normal L2 request uses one. A caller that needs a bounded repeated action must request an explicit positive count before verification, and every consume decrements the same grant in the write transaction. A stale policy, changed binding, revoked device or artifact, expired grant, clock rollback, or unavailable store rejects the consume without restoring the count.

The local grant adapter uses SQLite WAL, full synchronous durability, and immediate transactions. Its schema version is independent from application tables. Policy revision increases monotonically. Every operation persists the last observed UTC time. A backwards or unavailable clock denies the operation, including after a process restart. Each successful use records the bound attempt and use number in the same transaction as the decrement. A SQLite busy, disk, or statement error maps to `storage_unavailable`; callers never dispatch an action after a failed consume. Local grant, device, and artifact revocations persist and apply to outstanding records.

## Credential vault and authorized outbound boundary

`CredentialReference` is an opaque UUID in serialized user configuration. The host restores its owner, agent, action, provider, exact HTTPS destination, and validity interval by resolving that UUID through the trusted credential catalog. A caller-supplied UUID cannot provide trusted scope metadata. The agent, model, plugin, and ordinary application workflow receive references only. User-operated host settings call the vault port to add, atomically replace, or revoke a credential. Core has no credential lookup operation that returns secret bytes.

The application routes a prepared outbound action and its L2 grant through `CredentialProxy`. The trusted infrastructure boundary verifies the current action policy and atomically consumes the grant before checking the credential catalog or resolving secret material. The catalog holds only scope and revocation metadata. The separate secret vault is not queried for denied, expired, mismatched, or catalog-revoked references. Before sending, the boundary rechecks catalog state and expiry in case the secret-store read took time. It binds the prepared action to the same credential reference, owner, agent, provider resource, action, exact endpoint, and lifetime. Missing, revoked, or unavailable credentials fail with structured codes that omit provider diagnostics and secret values. Failed credential retrieval consumes the single-use authorization and requires a new approval before retry.

The secret exists only as a zeroized value in the trusted connector and an authorization header for one request. The HTTP transport disables redirects and cannot change the destination after authorization. A 3xx response is denied without a follow-up request. The response type has no serialization contract or secret-bearing debug output, and the boundary removes an echoed token before returning the provider body. Credential material never enters model input, plugin calls, grant records, action logs, or audit events. Platform-protected vault implementations and provider-specific connectors are M2 integrations.

## Decisions and follow-up

| Decision | Scope and rationale |
| --- | --- |
| M1 approval contract | Bind evidence to a normalized action and actual parameters, agent, device, task, plugin artifact where applicable, destination, policy version, nonce, and expiry. The host verifies it and consumes the grant atomically. Labels and translated strings do not enter the signed value. Reissue approval whenever an action parameter changes. |
| M1 desktop approval adapter | Compare an OS-backed user-verification key and a Passkey/WebAuthn flow. macOS needs verification of the selected credential or key APIs in the signed Tauri app. Windows needs verification in the signed app against Windows Hello or WebAuthn. Prove user verification, binding to the exact action, successful cancellation, and locked-device behavior on both launch targets before claims of platform support. Use test evidence in headless contract tests. The selected mechanism and the local-then-signed verification plan are recorded in the [desktop approval mechanism decision](desktop-approval-decision.md). |
| M3 native plugins | Limit the desktop MVP to built-in, reviewed native code. Third-party native code shares the host process and falls outside the MVP isolation model. Wasm and explicitly configured MCP are the extension paths for M3. |
| M1 audit | Store timestamp, decision and reason code, subject and action identifiers, approval reference, and outcome. Keep contents of prompts, credentials, and private request payloads out. Specify local retention, removal, and export in M1. Validate a hash chain against an available trusted checkpoint. Determine export protection and any remote anchoring separately because they establish a different trust boundary. |
| M4 expiry and revocation across devices | M1 grants are local, scoped, short-lived, and non-transferable. M4 must choose the maximum offline grant age, how revocation propagates, and which work pauses when the device cannot establish current authorization. Resumed execution on another device requires a new decision and grant. |

Permission and credential interfaces can now be implemented against the M1 policy and audit contracts. The OS-specific approval adapter and audit retention choices remain tracked at their stated milestone. [Development roadmap](development-roadmap.md)
