# Soma desktop host

The Tauri 2 desktop shell for Soma. It owns the window, IPC commands, access-control
capability, and the static English UI under `../ui` (the B · Rooms Chat first slice);
application behavior lives in `agent-host`. See [desktop UI direction](../docs/desktop-ui-rooms.md)
and the [desktop shell](../docs/desktop-shell.md) for the UI, IPC, and approval flows.

## Current state

- The shell wires a real `DesktopHost` with SQLite conversation/memory, audit, grants,
  Skills, and the local policy. Model requests run through the same authorization and
  audit path as the headless host tests.
- The UI is static HTML/CSS/JS at `../ui` with no Node build step. It implements the Chat
  room, first-run setup card, **Permissions** selector, inline approval card + session chip
  for approval-gated L2 actions, Stop/Retry (Stop reports per-turn trajectory stats), streamed
  assistant text, the Results shelf, the
  Memory drawer (search, save, inspect, delete), the Skills drawer (refresh, inspect on
  demand), and the MCP drawer (state/capability view, connect, disconnect, retry). A Voice room,
  deliverables, router/worker sessions, and a compact/separate window are not in this slice.
- MCP servers are configured by editing `mcp.json` in app-data (absolute stdio program plus
  args, or an HTTPS endpoint); malformed entries disable MCP for that launch. The desktop appends
  minimal `mcp.invoke` and `mcp.read` policy rules for each configured server. The MCP drawer shows
  connection state and ready catalogs, and reads resources, prompts, remote Skills, and listed
  Skill files through the host's `mcp.read` path with the normal approval card. Malformed
  configuration shows a generic load error in the drawer. The drawer also persists enable/disable
  and two-step removal through `mcp.json`. Adding or editing server definitions or credentials,
  per-server environment, and event-driven refresh are not implemented. See
  [MCP lifecycle](../docs/mcp-lifecycle.md) and the
  [desktop acceptance runbook](../docs/desktop-acceptance.md).
- First-run setup (`configure_provider`) collects provider id, HTTPS endpoint, model, and API
  key. The key goes through the M1 credential boundary into `credentials.json` in app-data
  (0600 permissions on Unix); non-secret fields are written atomically to `provider.json`.
  The key is never written to `provider.json`, chat, Results, logs, or audit.
- Environment configuration still works: `SOMA_MODEL_ENDPOINT` plus `SOMA_MODEL_API_KEY`,
  optional `SOMA_MODEL_NAME` and `SOMA_MODEL_PROVIDER`. `SOMA_MODEL_API_KEY` provisions the
  local credential file; later runs need only the endpoint. Without a usable model the
  development echo provider is used; the UI marks it `development only` and never shows it as
  configured.
- For local acceptance only, the development echo provider reads the
  `SOMA_DEV_PROVIDER_*` controls documented in the
  [desktop acceptance runbook](../docs/desktop-acceptance.md); they do not affect a configured
  provider.
- Soma no longer calls macOS Keychain or Windows Credential Manager. Existing Keychain items
  are not read or migrated; a saved `provider.json` with no matching local credential opens
  first-run setup and requires the API key to be entered again.
- The **Permissions** selector offers the three DeepSeek Harness-style modes and persists
  `permission_mode` in `settings.json`. Old `external_tools_trusted` settings migrate
  (`true` -> **Full Access**, `false`/absent -> **Workspace Write**):
  - **Read Only** refuses workspace file writes; approval-gated L2 actions other than
    user-initiated model sends still use the interactive approval card and system presence check.
  - **Workspace Write** (default) allows writes inside the workspace; approval-gated external
    actions still use the interactive card and system presence check.
  - **Full Access** auto-approves every policy-gated L2 action internally through the app-key
    path, with no card or OS prompt.
  User-initiated `model.invoke` requests auto-approve in every mode. Changing the mode revokes
  active approval sessions. `SOMA_APPROVAL_MODE` still sets the interactive mode and remains
  development-only in `auto`.
- The UI renders only catalog output and structured values. Labels come from `agent-app`'s
  English catalog via `bootstrap` and `translate`; error messages use stable codes and
  catalog keys, never raw internal text. Model output, tool bodies, and user text are
  inserted as text, not HTML.
- Data is stored under the platform app-data directory: `provider.json`, `credentials.json`,
  `approval-signing-key`, `settings.json`, `conversation.sqlite`, `audit.sqlite`,
  `grants.sqlite`, and the `skills/user` and `skills/project` roots.

## Run

```sh
cargo run --manifest-path src-tauri/Cargo.toml
```

Launch with no model environment to see the first-run setup card. To use the environment
path instead:

```sh
SOMA_MODEL_ENDPOINT=https://api.deepseek.com/chat/completions \
SOMA_MODEL_API_KEY=sk-<test-key> \
cargo run --manifest-path src-tauri/Cargo.toml
```

## Validate

```sh
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo check --manifest-path src-tauri/Cargo.toml --locked
cargo test --manifest-path src-tauri/Cargo.toml --lib
cargo build --manifest-path src-tauri/Cargo.toml
```

The `Tauri desktop` GitHub workflow runs the locked check on a macOS runner. The root
workspace checks do not build this crate because `src-tauri` is outside the Cargo
workspace. Windowed acceptance is tracked in
[docs/desktop-acceptance.md](../docs/desktop-acceptance.md); a partial macOS run is recorded
there.

## Package (macOS)

The macOS bundle sets `LSMinimumSystemVersion` to `14.0` for the Apple-silicon target.
`Entitlements.plist` enables Wasmtime JIT under the hardened runtime. Build a local, unsigned
package from the repository root:

```sh
cargo tauri build --no-sign --bundles app,dmg
```

To produce a Developer ID-signed package, select an identity from
`security find-identity -v -p codesigning` and set it for the build:

```sh
APPLE_SIGNING_IDENTITY="Developer ID Application: <name> (<TEAMID>)" \
  cargo tauri build --bundles app,dmg
```

Artifacts:

- `src-tauri/target/release/bundle/macos/Soma.app`
- `src-tauri/target/release/bundle/dmg/Soma_0.1.0_aarch64.dmg`

Developer ID signing, hardened runtime, the JIT entitlement, and the signed DMG can be verified
locally with `codesign --verify --deep --strict --verbose=2` and `codesign -dv --verbose=4`.
Notarization is skipped when Apple credentials are not configured; Tauri requires
`APPLE_ID` + `APPLE_PASSWORD` + `APPLE_TEAM_ID`, or an App Store Connect API key. An unnotarized
signed app is rejected by Gatekeeper with `source=Unnotarized Developer ID`. Notarization and
stapling remain tracked with #36; use `--no-sign` for local development verification when no
identity is available.

## IPC surface

Commands: `bootstrap`, `set_permission_mode`, `configure_provider`,
`use_development_provider`, `respond_approval`, `approval_session`, `revoke_approval_session`,
`send_message`, `retry_turn`, `cancel_turn`, `history`, `memory_search`, `memory_capture`,
`memory_inspect`, `memory_delete`, `list_skills`, `refresh_skills`, `skill_content`, `translate`,
`dispatches`, `resolve_dispatch`.

Events: `approval-requested` (facts only; no parameters or credentials) and
`approval-resolved` (`approved`/`denied`/`device_failed`/`expired`).

Commands validate input, call host use cases, and return stable codes plus structured
values. Secrets, raw audit bodies, and approval parameters are never returned.

## Security notes

- The capability grants `core:default` and `core:event:default` only; no shell, filesystem,
  dialog, or network plugin is installed.
- Provider API keys and the approval HMAC key are local app-data files (`credentials.json`
  and `approval-signing-key`, 0600 on Unix). Soma does not use OS Keychain/Credential Manager
  or request those OS authorization prompts.
- The window loads local assets with a restrictive CSP; `withGlobalTauri` exposes only the
  IPC and event APIs the static UI uses.
- `crates/host/src/dev-policy.json` is the development policy fixture used by the host model
  assembly. A release host must load a reviewed policy document. The macOS approval adapter
  is compile-verified; Touch ID/locked-device behaviour and signed-host evidence still need
  the platform acceptance run (#24/#30/#36).
- Interactive approval decisions for approval-gated L2 actions are one-shot and fail closed on
  timeout, cancellation, unknown or late responses, and platform verification failure.
  Revoking a session clears the host's in-memory delegations; signed evidence, grants, and
  audit records are retained. Model sends and Full Access actions use app-signed evidence and
  record the same audit path without a user prompt. Data localization/redaction is a
  separate follow-up: [data localization and redaction](../docs/backlog/data-localization-and-redaction.md).
