# Desktop shell

The Tauri shell is the first local host for Soma. It owns the window, IPC, access-control
capability, and the static English UI; it delegates application behavior to `agent-host`.

## Request path

```text
ui (HTML/CSS/JS) -> Tauri IPC commands -> AppState -> DesktopHost -> AgentLoop
                                                  -> PolicyAuthorizer -> audit + grants
                                                  -> provider adapter
```

- `bootstrap` returns the agent DID, locale, catalog strings for the initial screen, and
  discovered Skill metadata.
- `send_message` / `retry_turn` run one bounded turn and return the committed timeline plus
  a stable error code when the turn fails. `cancel_turn` cancels the active turn.
- `history`, `memory_*`, and `list_skills` expose committed state for the panels.
- `translate` renders a catalog key with named arguments for dynamic copy.

## Rendering rules

The UI renders only catalog output and structured values. Error messages carry a stable
code and a translated message; action identities and approval facts stay locale-independent.
Timestamps are stored in UTC and formatted at the presentation boundary.

## Development adapters

Until the provider and platform-approval adapters land, the shell uses:

- a local provider that echoes the last user message (no network, no credentials), and
- an auto-approving approver that still goes through the challenge, verification, grant,
  and audit path with a local verifier.

Both are marked in the startup log and documented as development-only. They must be
replaced before packaging or any platform-support claim; `dev-policy.json` is likewise a
fixture, not a release policy.

## Related

- [Desktop security decisions](desktop-security.md)
- [Desktop approval mechanism decision](desktop-approval-decision.md)
- [Desktop localization](desktop-localization.md)
- [M1 acceptance matrix](m1-acceptance.md)
