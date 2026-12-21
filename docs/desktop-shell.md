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

## Provider configuration

With `SOMA_MODEL_ENDPOINT` and `SOMA_MODEL_API_KEY` set, the shell constructs the
chat-completions provider and routes each request through the M1 credential boundary:
the host builds the `model.invoke` action with the encoded payload and credential
reference, approves it, issues a single-use grant, and the boundary consumes it before
injecting the secret and calling the endpoint. `SOMA_MODEL_NAME` and
`SOMA_MODEL_PROVIDER` are optional. Without those variables the shell uses the local
echo provider.

The secret is stored in the system keyring (macOS Keychain / Windows Credential
Manager). `SOMA_MODEL_API_KEY` provisions the entry on first run; later runs need only
`SOMA_MODEL_ENDPOINT`. The catalog of credential scopes is reconstructed in memory at
startup from the configured provider and endpoint.

## Development adapters

Until the platform-approval adapter lands, the shell uses an auto-approving approver that
still goes through the challenge, verification, grant, and audit path with a local
verifier.

Both are marked in the startup log and documented as development-only. They must be
replaced before packaging or any platform-support claim; `dev-policy.json` is likewise a
fixture, not a release policy.

## Related

- [Desktop security decisions](desktop-security.md)
- [Desktop approval mechanism decision](desktop-approval-decision.md)
- [Desktop localization](desktop-localization.md)
- [M1 acceptance matrix](m1-acceptance.md)
