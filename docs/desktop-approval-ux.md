# Desktop approval experience

Maintained in English. Keeps the M1 evidence contract; changes only what the user sees.

## Principles

1. **Explain before asking.** Every prompt shows the normalized action: what runs, where it goes,
   what data leaves the device, which plugin/artifact, and the risk level. The preview is rendered
   from the same `PreparedAction` that will execute, so the text cannot drift from the effect.
2. **One decision, three scopes.** `Deny` / `Allow once` / `Allow for 5 minutes` (same action,
   destination, data scope, resource, and plugin identity+artifact only). The scoped choice is
   explicit, visible, and revocable.
3. **Progressive trust, never silent.** Repetition may *offer* a session scope; the system never
   auto-escalates. L3 actions always require a fresh explicit decision.
4. **OS presence stays the final gate.** The in-app sheet collects intent; LocalAuthentication or
   Windows Hello then confirms presence. Cancellation, locked device, or unavailable verification
   fails closed with an actionable message and a stable error code.
5. **No dead ends.** A denied or failed approval returns the user to the conversation with the
   reason, the audit reference, and a retry path that does not require restarting the app.

## Flow

```text
model proposes L2 action
  -> approval sheet: action, target, data scope, artifact, risk, expiry
  -> user picks Deny / Once / Session(5 min)
  -> OS presence check (LocalAuthentication / Windows Hello)
  -> signed evidence verified, single-use grant issued, action executes
  -> result returns to the model; audit record linked to the approval
```

A scoped allowance is shown as a persistent chip ("Allowed for this action · 4:32 left") with a
one-click revoke. Revocation clears the in-memory delegation immediately; new actions prompt again.

## Copy and localization

Application-authored strings (titles, risk labels, scope descriptions, expiry, errors) go through
the message catalog at the presentation boundary with stable keys and named arguments. The signed
value never contains translated text. Accessibility: the sheet is keyboard navigable, announces the
action summary, and keeps a readable timeout.

## What stays unchanged

- Evidence binds the complete action and is signed by the app key; verification is constant time.
- Grants remain single-use, expiring, and audited; denial/cancel leaves zero side effects.
- The scoped choice only shortens friction for the exact same action scope (action, destination,
  data scope, resource, plugin identity and artifact digest); changing any of those prompts again.
  It never widens permissions, and it cannot be created by a model, plugin, or remote request.
- `max_uses` from the approval request is carried into the signed challenge; a zero-use request is
  rejected before any prompt appears.

## Implementation status

`ApprovalChoice { Deny, Once, Session }` and the 5-minute scoped delegation are implemented in the
desktop approval adapter. The custom Tauri approval sheet and the visible delegation chip are the
next UI slice; until they land, the OS prompt returns `Once` and the sheet falls back to the OS
reason string.
