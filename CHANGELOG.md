# Changelog

All notable changes are recorded here. Tags follow [versioning](docs/versioning.md).

## v0.2.0 - 2026-12-28

### Added

- DSH-aligned single-window desktop shell for Soma's single conversation: conversation main
  column plus edge-anchored right Workbench, macOS overlay titlebar, DSH light design tokens and
  Control Center second screen; the DSH first sidebar column is intentionally omitted (#169/#170).
- Workbench dock with Guide, Files, Results, Activity and per-path Preview tabs, Guide capsule
  entries, split panes, tab drag/drop, floating tabs, context menu, keyboard shortcuts,
  per-session v2 persistence and legacy v1 migration (#170).
- Workspace folder selection: workspace path in the hero, Files header and Permissions; native
  folder picker; validated `set_workspace_root` with active-turn guard, persisted settings,
  runtime rebuild, and `workspace_root` in bootstrap (#170).
- Interface icon set vendored from Lucide 1.96.0 (ISC) and Phosphor 2.1.1 (MIT) filled
  folder/file glyphs, with distinct Lucide glyphs for settings, Guide, split, fullscreen and
  Workbench chrome controls, third-party license notices and icon contract checks
  (#171/#172/#173/#174).
- Token-budgeted context compaction with append-only checkpoints, summary validation/retry, and
  proactive threshold plus overflow recovery (#157).
- Seatbelt-sandboxed workspace script execution on macOS with scoped paths, timeouts, bounded
  output and process-group cancellation (#152).

### Changed

- Control Center diagnostics no longer embeds a hardcoded release version; `docs/versioning.md`
  and `src-tauri/README.md` avoid duplicating the active release version.
- Signed local packaging derives the artifact name and bundle version from the three release
  version sources (`Soma_<version>_<arch>.dmg`).

### Verification

- M1 #24/#30: platform and signing evidence.
- M2 #36: macOS desktop acceptance runbook.
- M3 #38–#41: MCP lifecycle, tools/resources, and desktop workflow verification.

## v0.3.0-alpha.1 — controlled tool execution (#37)

### Added

- Sandboxed Wasm tool runtime without ambient imports: fuel/epoch timeouts, memory/instance limits,
  bounded output and stable errors.
- Registered tool catalog: stable names, JSON schemas, policy action identity, resource reference,
  effect class, duplicate-name rejection, a removal seam (not yet wired to live refresh), and the
  same path for built-in tools.
- External executor contract and loop injection (`AgentLoop::with_tools`); denied or invalid calls
  never reach an executor.
- Wasm tools executed through the plugin policy with verified artifact/manifest facts (L1 read
  action), plus a host-mediated HTTPS transport for `wasm.network_outbound` (L2, bound destination).
- Effect classification: `unknown_outcome` for cancelled/timed-out side-effecting calls.
- Durable dispatch journal (schema v2): pending attempts before dispatch, confirmed outcomes,
  stale-running interruption on reopen, retry blocking with `UnreconciledDispatch`, and explicit
  resolution APIs (confirmed-outcome reads and IPC exposure still open).
- Output normalization at the host Wasm boundary (UTF-8, control characters, size bound).
