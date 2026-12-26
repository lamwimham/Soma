# Data localization and redaction

**Status:** Backlog — follow-up topic, not implemented. Opened 2026-12-24.

## Decision context

The user-facing L2 approval card and system-presence check for user-initiated model sends
were removed on 2026-12-24. Approving a send does not reduce what leaves the device, and
system authentication answers "who is at the device", not "which data may leave". The desktop
therefore treats an explicit Send as consent for that model request. External side-effecting
actions such as network tools and MCP calls still go through policy and grants; **Read Only**
and **Workspace Write** require approval, while **Full Access** auto-approves the remaining L2
actions. That permission mode is not a privacy control.

Privacy for cloud model use is a separate topic: keep the data local where possible, send the
minimum needed, and redact sensitive data before egress. This page records that follow-up.
"Localization" here means local data handling and minimizing what leaves the device, not UI
translation. The current approval behavior is described in
[Desktop approval experience](../desktop-approval-ux.md).

## Problem

Soma is local-first. When the user chooses a cloud model, the desktop currently sends the
user's message, recent conversation history, and the instructions and tool context needed for
that turn to the configured provider endpoint. Long-term memory and conversation history are
stored locally in SQLite. Audit records carry identifiers and outcomes, not prompt bodies.

The current path has no context minimization, no redaction, no outbound preview, no
per-provider data-scope setting, and no local-only model path. A user who does not want to
send personal data to a provider can only avoid using a cloud model. Removing per-message
approval did not address this gap.

## Requirements (proposed)

- **R1 Minimal context by default.** Send the current user message plus the system
  instructions and tool definitions required for the turn. Conversation history, long-term
  memory, attachments, and previous tool results are excluded unless the user explicitly
  includes them. The default may be configured per provider.
- **R2 Local redaction before egress.** Remove or replace secrets and personal data before any
  request leaves the device: API keys and tokens, passwords, government identifiers, phone
  numbers, email addresses, postal addresses, account and payment details, file paths, and
  names. Use local deterministic rules plus optional local detection; allow user-added rules;
  keep tests and fixtures; fail closed for classes that cannot be safely handled. State openly
  that redaction is not perfect.
- **R3 Visible outbound manifest.** Before or after a send, the user can see the categories
  and size of data sent, the redaction count, the destination, and the provider/model. The
  local audit records only a metadata manifest, never the payload.
- **R4 User control.** Allow data classes per provider; require a fresh choice when the scope
  grows (for example enabling history, memory, or an attachment, or changing the provider or
  endpoint); restrict endpoints to an allowlist; never silently switch providers; let the user
  clear retained context.
- **R5 Local-only mode.** Provide a local model or an explicit no-cloud path. Sensitive
  content must be able to stay on the device; when cloud inference is unavailable, preserve
  local workflows and state the limit.
- **R6 Memory and attachments.** Kept memory stays local by default. If selected memory or
  tool output is sent, it passes the same minimization and redaction rules. Attachments are
  explicit. Do not treat memory writes or model output as automatic egress consent.
- **R7 Honest UI copy.** Do not present approval or system presence as privacy protection.
  Replace misleading labels such as "this agent only" or "no local files" with the actual data
  categories and redaction state.
- **R8 Audit and deletion.** Retain metadata about what left the device and when, without
  retaining prompt bodies. Keep the user's ability to inspect and delete local memory and
  conversation records.

## Non-goals

- No per-message OS-presence check or identity proof for model sends; approval is not the
  privacy control. External L2 actions keep their interactive approval flow in **Read Only** and
  **Workspace Write**; **Full Access** auto-approves them.
- No guarantee that redaction catches every identifier; minimization, local-only mode, and
  provider choice remain the primary controls.
- No enforcement of a provider's retention or training terms inside Soma. That is a provider
  and product boundary; document it and let the user choose.
- No silent fallback from cloud to local (or the reverse).

## Current behavior to change

- The model request is assembled by the agent loop from committed history, instructions, Skill
  summaries, and request-scoped tool definitions. There is no per-segment opt-in and no
  outbound preview.
- Memory is retrieved locally through the `memory_search` tool and its results can enter the
  next model request. No redaction runs on those results.
- The configured provider receives the request through the host credential boundary. The
  desktop does not show what categories were included.
- Local SQLite data is agent-scoped; audit records contain identifiers and outcomes, not
  prompt text.

## Open questions

1. What default context window should ship: current message only, last N messages, or a
   user-selected default per provider?
2. Which redaction rules are deterministic defaults, and is a local NER model worth the added
   footprint? How should the user review or override redactions?
3. Should the outbound manifest be shown before sending, after sending, or both? What is the
   minimum viable UI that does not add friction to an ordinary message?
4. Where should the setting live: provider setup, a privacy panel, or both? How are settings
   stored and reset?
5. What counts as "local-only" for this product (bundled local model, user-supplied endpoint,
   or an offline mode with no model)?
6. How does this work with MCP-provided Skills, Wasm tools, and future scheduled tasks that
   send data without a user click?
7. What retention and deletion rules apply to the outbound manifest metadata?

## Acceptance criteria (future work)

- A new install sends only the current message, system instructions, and required tool
  definitions by default, and the user can see and change that before a provider is used.
- Sensitive values in a representative fixture set are redacted before egress; the redaction
  rules are covered by tests and the limitations are documented.
- The outbound manifest matches the request actually sent and appears in the local audit as
  metadata only.
- Enabling history, memory, or attachments, or changing endpoint/provider, requires a fresh,
  explicit choice; no silent provider switch occurs.
- A local-only path works without network access and leaves local state intact.
- Approval remains in force for approval-gated L2 side effects in **Read Only** and **Workspace
  Write**; **Full Access** auto-approves them, and model sends never show a card.

## References

- [Desktop approval experience](../desktop-approval-ux.md)
- [Desktop security decisions](../desktop-security.md)
- [Desktop UI direction](../desktop-ui-rooms.md)
- [Agent capabilities: memory](../agent-capabilities.md)
- [Local memory contract](../memory-contract.md)
- [Model provider adapter](../model-provider.md)
