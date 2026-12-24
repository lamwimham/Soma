# Desktop approval experience

Maintained in English. Keeps the M1 evidence contract; changes only what the user sees.

## Principles

1. **Explain before asking.** Every request shows the normalized action: what runs, where it goes,
   what data leaves the device, which plugin/artifact, and the risk level. The facts are rendered
   from the same `PreparedAction` and `PolicyEvaluation` that will execute, so the text cannot
   drift from the effect.
2. **One decision, three scopes.** `Deny` / `Allow once` / `Allow for 5 minutes` (same action,
   destination, data scope, resource, and plugin identity+artifact only). The scoped choice is
   explicit, visible, and revocable. **Allow for 5 min is the primary action** and `Allow once`
   is secondary: a single-use approval asks again on the next model request, so making it the
   visual default caused a prompt on every message in the first windowed trial. The card states
   the difference before the buttons (`ui.approval.scope_hint`).
3. **Progressive trust, never silent.** Repetition may *offer* a session scope; the system never
   auto-escalates. L3 actions always require a fresh explicit decision.
4. **OS presence stays the final gate.** The inline card collects intent; LocalAuthentication or
   Windows Hello then confirms presence. Cancellation, locked device, or unavailable verification
   fails closed with an actionable message and a stable error code.
5. **No dead ends.** A denied, failed, or expired request leaves a receipt in the conversation with
   the reason and a **Try again** path that does not require restarting the app. The signed
   approval and its outcome remain linked in the audit log; a new attempt asks again.

## Flow

```text
model proposes L2 action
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
named arguments; the scope hint is `ui.approval.scope_hint`. Action ids, endpoints, resources,
and digests are structured values. The signed value never contains translated text.
Accessibility: the card is a labelled group, its buttons are plain buttons, focus moves to the
first decision (Deny, the safe default) when a card appears, and the outcome is announced in
the conversation.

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
`respond_approval` / `approval_session` / `revoke_approval_session` commands. The host still
signs and checks the same `ApprovalChallenge`, issues single-use grants, and writes the same
audit records; the OS presence check is still the existing platform adapter.

- The default `prompt` mode honors the per-card choice: Deny, Once, or a 5-minute Session.
  `Allow for 5 min` is the primary button; `Allow once` is secondary. The card renders the
  scope hint explaining that 5 minutes covers the same request (revocable from the chat) and
  that Allow once asks again next time.
- Under `SOMA_APPROVAL_MODE=session:<ttl>`, the host delegates the exact scope for the
  environment TTL; the card still offers the three choices, but Once/Session both delegate for
  that TTL. This mode is for development and windowed acceptance runs.
- Non-macOS targets fail closed (`UnsupportedConfirmation`) until a native presence adapter
  exists.
- Touch ID/locked-device behaviour, real keychain prompts, and the signed-host acceptance
  evidence remain tracked in #24/#30/#36 and the runbook in
  [desktop acceptance](desktop-acceptance.md). The approval wait has no visible countdown in the
  card, and a denied `model.invoke` request still maps to `provider_unavailable` at the host
  transport boundary (the UI shows the correct receipt from the approval events).
