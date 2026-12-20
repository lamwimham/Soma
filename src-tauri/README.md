# Soma desktop host

The Tauri 2 desktop shell for Soma. It owns the window, IPC commands, access-control
capability, and the static English UI under `../ui`; application behavior lives in
`agent-host`.

## Current state

- The shell wires a real `DesktopHost` with SQLite conversation/memory, audit, grants,
  Skills, and the local policy. Model requests run through the same authorization and
  audit path as the headless host tests.
- It uses a **development provider** that echoes the last user message and a
  **development approver** that auto-approves L2 requests. Both are explicitly temporary:
  the real provider adapter and the platform approval adapter are the remaining
  integration steps, and the shell must not ship with them enabled.
- The UI renders only catalog output. Labels come from `agent-app`'s English catalog via
  the `bootstrap` and `translate` commands; error messages use stable codes and catalog
  keys, never raw internal text.
- Data is stored under the platform app-data directory: `conversation.sqlite`,
  `audit.sqlite`, `grants.sqlite`, and the `skills/user` and `skills/project` roots.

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
- `dev-policy.json` is a development fixture. A release host must load a reviewed policy
  document; the development approver must be replaced before any platform claim.
