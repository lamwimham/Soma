# Soma desktop host

The Tauri 2 desktop shell for Soma. It owns the window, IPC commands, access-control
capability, and the static English UI under `../ui` (the B · Rooms Chat first slice);
application behavior lives in `agent-host`. See [desktop UI direction](../docs/desktop-ui-rooms.md)
and the [desktop shell](../docs/desktop-shell.md) for the UI, IPC, and authorization flows.

## Current state

- The shell wires a real `DesktopHost` with SQLite conversation/memory, audit, grants,
  Skills, and the local policy. Model requests run through the same authorization and
  audit path as the headless host tests.
- The UI is static HTML/CSS/JS at `../ui` with no Node build step. It implements the Chat
  room, first-run setup card, **Permissions** selector, Stop/Retry (Stop reports per-turn
  trajectory stats), streamed assistant text, the Results shelf, the
  Memory drawer (search, save, inspect, delete), the Skills drawer (refresh, inspect on
  demand), and the MCP drawer (state/capability view, connect, disconnect, retry). A Voice room,
  deliverables, router/worker sessions, and a compact/separate window are not in this slice.
- MCP servers are configured by editing `mcp.json` in app-data (absolute stdio program plus
  args, or an HTTPS endpoint); malformed entries disable MCP for that launch. The desktop appends
  minimal `mcp.invoke` and `mcp.read` policy rules for each configured server. The MCP drawer shows
  connection state and ready catalogs, and reads resources, prompts, remote Skills, and listed
  Skill files through the host's `mcp.read` path with automatic app-signed approval evidence. Malformed
  configuration shows a generic load error in the drawer. The drawer also persists enable/disable
  and two-step removal through `mcp.json`. Adding or editing MCP connection entries or credential references,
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
- The **Permissions** selector persists `permission_mode` in `settings.json`. Old
  `external_tools_trusted` settings migrate (`true` -> **Full Access**, `false`/absent ->
  **Workspace Write**):
  - **Read Only** refuses workspace file writes and script execution.
  - **Workspace Write** (default) allows writes inside the workspace and runs workspace scripts
    under a Seatbelt sandbox.
  - **Full Access** is retained as a compatibility mode, allows the same workspace writes, and
    runs scripts directly.
  Scripts are `.py`, `.sh`, or `.bash` files inside the workspace; arbitrary shell command
  strings are not exposed.
  Permission modes do not gate approvals. User-initiated model sends, external tools, and MCP
  actions receive app-signed approval evidence automatically after policy checks; no approval
  card or OS presence prompt is shown. `SOMA_APPROVAL_MODE` and the interactive approval UI
  commands were removed.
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
Desktop builds disable the optional Wasm runtime (`agent-host` default feature `wasm-plugins`
is off), so `Entitlements.plist` requests no JIT entitlement; restore
`com.apple.security.cs.allow-jit` if you package a build with `wasm-plugins` enabled. Build a
local, unsigned package from the repository root:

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
- `src-tauri/target/release/bundle/dmg/Soma_<version>_<arch>.dmg`

Developer ID signing, hardened runtime, and the signed DMG can be verified locally with
`codesign --verify --deep --strict --verbose=2` and `codesign -dv --verbose=4`.
Notarization is skipped when Apple credentials are not configured; Tauri requires
`APPLE_ID` + `APPLE_PASSWORD` + `APPLE_TEAM_ID`, or an App Store Connect API key. An unnotarized
signed app is rejected by Gatekeeper with `source=Unnotarized Developer ID`. Notarization and
stapling are post-MVP distribution work and are not required for the local macOS MVP; use
`--no-sign` for local development verification when no identity is available.

## IPC surface

Commands: `bootstrap`, `set_permission_mode`, `configure_provider`,
`use_development_provider`, `send_message`, `retry_turn`, `cancel_turn`, `history`,
`memory_search`, `memory_capture`, `memory_inspect`, `memory_delete`, `list_skills`,
`refresh_skills`, `skill_content`, `translate`, `dispatches`, `resolve_dispatch`.

Events: `model-stream` (`reset` and `delta` text for the active reply).

Commands validate input, call host use cases, and return stable codes plus structured
values. Secrets and raw audit bodies are never returned.

## Security notes

- The capability grants `core:default` and `core:event:default` only; no shell, filesystem,
  dialog, or network plugin is installed.
- Provider API keys and the approval HMAC key are local app-data files (`credentials.json`
  and `approval-signing-key`, 0600 on Unix). Soma does not use OS Keychain/Credential Manager
  or request those OS authorization prompts.
- The window loads local assets with a restrictive CSP; `withGlobalTauri` exposes only the
  IPC and event APIs the static UI uses.
- The host model assembly generates the desktop policy from
  `agent_core::security::policy::DesktopPolicyBuilder` (revision increments on destination/MCP
  composition). A release host must load a reviewed policy document.
- The desktop issues app-signed approval evidence automatically for every policy-gated L2
  action, including model sends, external tools, and MCP calls. There is no approval card,
  session delegation, or OS presence adapter; the existing challenge, grant, credential, and
  audit paths still run. Interactive approval decisions are no longer part of the desktop
  surface. Data localization/redaction is a separate follow-up:
  [data localization and redaction](../docs/backlog/data-localization-and-redaction.md).
