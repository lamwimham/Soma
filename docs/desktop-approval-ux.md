# Desktop approval experience

Maintained in English. Keeps the M1 evidence contract for approval-gated actions; changes only
what the user sees.

## Scope (2026-12-26)

- A user-initiated model request is approved by the Send gesture in every permission mode. The
  desktop auto-approves `model.invoke` internally with app-signed evidence: no approval card and
  no OS presence check. The request still goes through the same policy, grant, credential
  boundary, and audit path. See [desktop shell](desktop-shell.md#approval).
- External tool actions (currently `wasm.network_outbound`, `mcp.invoke`, `mcp.read`) follow
  the app-bar **Permissions** selector modeled on DeepSeek Harness:
  - **Read Only** refuses workspace file writes; approval-gated external L2 actions use the
    interactive approval card and OS presence check below.
  - **Workspace Write** (default) allows writes inside the workspace; approval-gated external L2
    actions use the interactive approval card and OS presence check below.
  - **Full Access** auto-approves every policy-gated L2 action internally through the app-key
    path, with no card or OS presence check.
  The mode is stored in `settings.json` as `permission_mode`; changing it revokes active approval
  sessions. Policy, grant, credential, and audit handling still applies in every mode.
- Approval is not a privacy control. Minimizing and redacting what leaves the device is a
  separate follow-up: [data localization and redaction](backlog/data-localization-and-redaction.md).

## Principles

1. **Explain before asking.** Every request shows the normalized action: what runs, where it goes,
   what data leaves the device, which plugin/artifact, and the risk level. The facts are rendered
   from the same `PreparedAction` and `PolicyEvaluation` that will execute, so the text cannot
   drift from the effect.
2. **One decision, three scopes.** `Deny` / `Allow once` / `Allow for 5 minutes` (same action,
   destination, data scope, resource, and plugin identity+artifact only). The scoped choice is
   explicit, visible, and revocable.
3. **Mode-scoped trust.** Read Only and Workspace Write keep approval explicit; Full Access
   auto-approves the policy-gated L2 actions covered by that user-selected mode. Only the user
   selects a mode; models, plugins, and remote requests cannot change it.
4. **OS presence gates lower modes.** In Read Only and Workspace Write, the inline card collects
   intent and LocalAuthentication or Windows Hello confirms presence. Full Access skips that
   gate by design. Cancellation, locked device, or unavailable verification in a lower mode
   fails closed with an actionable message and a stable error code.
5. **No dead ends.** A denied, failed, or expired request leaves a receipt in the conversation with
   the reason and a **Try again** path that does not require restarting the app. The signed
   approval and its outcome remain linked in the audit log; a new attempt asks again.

## Flow (approval-gated L2 actions in lower modes)

```text
agent proposes an external L2 action (Read Only or Workspace Write)
  -> approval-requested event (facts only, no parameters or credentials)
  -> inline approval card: action, destination, data scope, artifact, risk
  -> user picks Deny / Allow once / Allow for 5 min
       Deny   -> approval-resolved denied; no OS prompt, no grant, no side effect
       Once   -> OS presence check -> approval-resolved approved(once)
       Session-> OS presence check -> approval-resolved approved(session), scope kept for 5 min
  -> signed evidence verified, single-use grant issued, action executes
  -> result returns to the model; audit record linked to the approval
```

A host-side wait bounds the in-app decision (300 seconds); timeout emits `expired` and fails
closed. Platform failure emits `device_failed` and fails closed. Cancelling the turn drops the
pending request and the card becomes "Stopped. Nothing was sent.".

A scoped allowance is shown as a persistent chip above the composer ("Approval active · 4:32 ·
Revoke") once the turn that created it completes. Revocation clears the host's in-memory
delegations immediately; new matching actions prompt again. Expiry or restart also clears them.
The chip reports the latest expiry across active delegations and Revoke clears all of them; the
signed evidence, grants, and audit records are not deleted.

## Copy and localization

Application-authored strings (titles, risk labels, scope descriptions, facts, notices, outcomes,
and errors) go through the message catalog at the presentation boundary with stable keys and
named arguments. Action ids, endpoints, resources, and digests are structured values. The signed
value never contains translated text. Accessibility: the card is a labelled group, its buttons
are plain buttons, focus moves to the first decision when a card appears, and the outcome is
announced in the conversation.

## What stays unchanged

- Evidence binds the complete action and is signed by the app key; verification is constant time.
- Grants remain single-use, expiring, and audited; denial/cancel leaves zero side effects.
- The scoped choice only shortens friction for the exact same action scope (action, destination,
  data scope, resource, plugin identity and artifact digest); changing any of those prompts again.
  It never widens permissions, and it cannot be created by a model, plugin, or remote request.
- `max_uses` from the approval request is carried into the signed challenge; a zero-use request is
  rejected before any prompt appears.

## Implementation status

The inline approval card and session chip ship in the B · Rooms Chat first slice
(`ui/main.js`, `ui/style.css`) with `src-tauri/src/approval_ui.rs` and the
`respond_approval` / `approval_session` / `revoke_approval_session` commands. They appear only
for approval-gated L2 actions in **Read Only** and **Workspace Write**. The top bar carries the
**Permissions** selector (**Read Only** / **Workspace Write** / **Full Access**); the desktop
persists it in `settings.json` as `permission_mode`. Full Access shows no approval card.

- `src-tauri/src/approval.rs` routes approvals with `ApprovalRouter`: `model.invoke` always uses
  an app-key `PlatformApprover` in Auto mode; in Full Access every policy-gated L2 action uses
  that auto path; in Read Only and Workspace Write, non-model L2 actions use the configured
  interactive approver. All paths still sign and verify the same `ApprovalChallenge`, issue
  single-use grants, and write the same audit records.
- The default `prompt` mode honors the per-card choice: Deny, Once, or a 5-minute Session.
- Under `SOMA_APPROVAL_MODE=session:<ttl>`, the host delegates the exact scope for the
  environment TTL; the card still offers the three choices, but Once/Session both delegate for
  that TTL. This mode is for development and windowed acceptance runs.
- Non-macOS targets fail closed (`UnsupportedConfirmation`) for interactive approvals until a
  native presence adapter exists; model sends and Full Access auto-approval still work.
- Touch ID/locked-device behaviour, real keychain prompts, and the signed-host acceptance
  evidence remain tracked in #24/#30/#36 and the runbook in
  [desktop acceptance](desktop-acceptance.md). The approval wait has no visible countdown in the
  card.
