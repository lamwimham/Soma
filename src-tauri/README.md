# Soma desktop host

The Tauri 2 desktop shell for Soma. It owns the window, IPC commands, access-control
capability, and the static English UI under `../ui`; application behavior lives in
`agent-host`.

## Current state

- The shell wires a real `DesktopHost` with SQLite conversation/memory, audit, grants,
  Skills, and the local policy. Model requests run through the same authorization and
  audit path as the headless host tests.
- Without configuration it uses a **development echo provider**. With
  `SOMA_MODEL_ENDPOINT` set, it builds the chat-completions provider and runs the request
  through the M1 credential boundary. The secret lives in the system keyring (macOS
  Keychain / Windows Credential Manager); provide `SOMA_MODEL_API_KEY` once to provision
  it, then the endpoint configuration is enough. `SOMA_MODEL_NAME` and
  `SOMA_MODEL_PROVIDER` are optional.
- The **development approver** still auto-approves L2 requests. Replacing it with the
  platform verifier is the remaining approval integration step.
- The UI renders only catalog output. Labels come from `agent-app`'s English catalog via
  the `bootstrap` and `translate` commands; error messages use stable codes and catalog
  keys, never raw internal text.
- Data is stored under the platform app-data directory: `conversation.sqlite`,
  `audit.sqlite`, `grants.sqlite`, and the `skills/user` and `skills/project` roots.

## Approval modes

`SOMA_APPROVAL_MODE` controls L2 approval: `prompt` (default, platform verification),
`session:<seconds>` (delegated for the same action scope), or `auto` (development only,
logged at startup). All modes keep the challenge, grant and audit path.

## Run

```sh
cargo run --manifest-path src-tauri/Cargo.toml
```

The frontend is plain static HTML/CSS/JS loaded from `../ui`; there is no Node build step.

## Validate

```sh
cargo check --manifest-path src-tauri/Cargo.toml --locked
cargo build --manifest-path src-tauri/Cargo.toml
```

The `Tauri desktop` GitHub workflow runs the locked check on a macOS runner. The root
workspace checks do not build this crate because `src-tauri` is outside the Cargo
workspace.

## IPC surface

`bootstrap`, `send_message`, `retry_turn`, `cancel_turn`, `history`, `memory_search`,
`memory_capture`, `memory_inspect`, `memory_delete`, `list_skills`, `translate`.

Commands validate input, call host use cases, and return stable codes plus structured
values. Secrets and raw audit bodies are never returned.

## Security notes

- The capability grants only `core:default`; no shell, filesystem, dialog, or network
  plugin is installed.
- The window loads local assets with a restrictive CSP.
- `crates/host/src/dev-policy.json` is the development policy fixture used by the host model assembly. A release host must load a reviewed policy
  document; the development approver must be replaced before any platform claim.

Windowed acceptance evidence is recorded with the runbook in `docs/desktop-acceptance.md`.
