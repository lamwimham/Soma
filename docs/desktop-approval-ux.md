# Desktop approval experience

Maintained in English. Updated 2026-12-27: the desktop removed interactive approval cards,
approval sessions, and OS presence prompts.

## Current behavior

- Every policy-gated L2 action — user-initiated `model.invoke`, external tool calls, MCP actions,
  and MCP capability reads — receives app-signed approval evidence automatically after local
  policy checks.
- There is no in-app **Allow this action?** card, no `Allow once` / `Allow for 5 min` / `Deny`
  choice, no session chip, and no macOS LocalAuthentication or Windows Hello prompt. The
  `respond_approval`, `approval_session`, and `revoke_approval_session` commands and the
  `approval-requested` / `approval-resolved` events were removed.
- The top bar keeps the **Permissions** selector and persists `permission_mode` in
  `settings.json`. **Read Only** refuses workspace file writes; **Workspace Write** (default)
  and the retained **Full Access** compatibility mode allow workspace writes. Permission modes
  no longer change approval behavior.
- Approval is not a privacy control. Minimizing and redacting what leaves the device remains a
  separate follow-up: [data localization and redaction](backlog/data-localization-and-redaction.md).

## Flow

```text
agent or MCP drawer proposes an L2 action
  -> local policy evaluates the prepared action and revision
  -> AutoApprover signs and verifies the versioned approval challenge
  -> single-use grant is consumed, credential/delegate boundary is checked
  -> action executes; audit records decision, grant, and outcome
```

A policy denial, unavailable signer, invalid evidence, zero approved uses, expired grant, or
failed grant consumption still fails closed. The MCP drawer shows the resulting content or
stable error without an approval round trip.

## What stays unchanged

- Evidence binds the complete action and is signed by the app key; verification is constant time.
- Grants remain single-use, expiring, and audited.
- The signed challenge carries the positive bounded use count; zero-use requests are rejected.
- The automatic approval path uses the same challenge, binding, credential boundary, and audit
  records as the former interactive path.
- Local-only data and outbound-data minimization concerns remain tracked separately from
  approval UX.

## Removed

The B · Rooms Chat first slice no longer ships the inline approval card, approval presentation
styles, session chip, Tauri approval bridge (`src-tauri/src/approval_ui.rs`), or platform
presence adapter. `src-tauri/src/approval.rs` now contains `AutoApprover`; the remaining
cryptographic approval contract is internal to the authorization path. The old approval
decision and acceptance records are retained as project history only.
