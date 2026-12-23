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

The UI renders only catalog output and structured values. Tool outcome summaries are
rendered from catalog keys (memory match count, loaded Skill id, or a stable error code); the
raw structured result stays in the expandable details. Error messages carry a stable code and
a translated message; action identities and approval facts stay locale-independent.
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

## Approval modes

`SOMA_APPROVAL_MODE` selects platform approval behaviour:

- `prompt` (default): every L2 action asks the platform (macOS LocalAuthentication).
- `session:<seconds>` (1–86400): the first confirmation delegates the same action scope
  (action, destination, data scope) for that window; restart or expiry clears it.
- `auto`: development only; logged at startup and never a release default.

All modes still produce the same challenge, binding check, grant and audit records; only the
user-verification step changes. The macOS adapter is compile-verified here; Touch ID
behaviour and the signed-host evidence still need the platform acceptance run (#24).

Both are marked in the startup log and documented as development-only. They must be
replaced before packaging or any platform-support claim; `crates/host/src/dev-policy.json` is likewise a
fixture, not a release policy.

## Related

- [Desktop security decisions](desktop-security.md)
- [Desktop approval mechanism decision](desktop-approval-decision.md)
- [Desktop localization](desktop-localization.md)
- [M1 acceptance matrix](m1-acceptance.md)

## Acceptance

The windowed acceptance sequence and evidence table live in [desktop acceptance runbook](desktop-acceptance.md).
