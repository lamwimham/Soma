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

## Decisions and follow-up

| Decision | Scope and rationale |
| --- | --- |
| M1 approval contract | Bind evidence to a normalized action and actual parameters, agent, device, task, plugin artifact where applicable, destination, policy version, nonce, and expiry. The host verifies it and consumes the grant atomically. Labels and translated strings do not enter the signed value. Reissue approval whenever an action parameter changes. |
| M1 desktop approval adapter | Compare an OS-backed user-verification key and a Passkey/WebAuthn flow. macOS needs verification of the selected credential or key APIs in the signed Tauri app. Windows needs verification in the signed app against Windows Hello or WebAuthn. Prove user verification, binding to the exact action, successful cancellation, and locked-device behavior on both launch targets before claims of platform support. Use test evidence in headless contract tests. |
| M3 native plugins | Limit the desktop MVP to built-in, reviewed native code. Third-party native code shares the host process and falls outside the MVP isolation model. Wasm and explicitly configured MCP are the extension paths for M3. |
| M1 audit | Store timestamp, decision and reason code, subject and action identifiers, approval reference, and outcome. Keep contents of prompts, credentials, and private request payloads out. Specify local retention, removal, and export in M1. Validate a hash chain against an available trusted checkpoint. Determine export protection and any remote anchoring separately because they establish a different trust boundary. |
| M4 expiry and revocation across devices | M1 grants are local, scoped, short-lived, and non-transferable. M4 must choose the maximum offline grant age, how revocation propagates, and which work pauses when the device cannot establish current authorization. Resumed execution on another device requires a new decision and grant. |

Permission and credential interfaces can now be implemented against the M1 policy and audit contracts. The OS-specific approval adapter and audit retention choices remain tracked at their stated milestone. [Development roadmap](development-roadmap.md)
