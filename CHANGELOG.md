# Changelog

All notable changes are recorded here. Tags follow [versioning](docs/versioning.md).

## v0.3.0 - 2026-12-28

### Added

- Workbench conversation controls: adaptive Maximize/Restore conversation control with
  `Cmd/Ctrl+Alt+M`, persisted `conversationMaximized` layout state, and type-aware workspace file
  opening (text/code in Preview; images, PDF, Office, media, archives and binaries in the macOS
  default application or `Open With…`) with validated native open commands (#175/#180).
- Context inspection: `latest_checkpoint` host lookup and `context_checkpoint` IPC with bounded
  16 KiB summaries and stable `context_not_found`; `message_id` history entries, collapsible
  compacted-history divider with **View summary**, conditional Guide Context entry, and the
  read-only Context Workbench tab showing summary metadata as literal untrusted text (#155/#183).
- Interactive Terminal Workbench tab: macOS PTY sessions with workspace-root cwd, bounded
  64 KiB output ring and UTF-8-safe cursor reads, policy/audit for `terminal.open/input/close`,
  Read Only denial, Workspace Write Seatbelt sandbox, process-group cleanup on close, multiple
  persisted terminal tabs, inline xterm.js input, ANSI/UTF-8 rendering, resize and stale/closed
  state (#162/#184, #185/#186/#188).
- Soma mascot logo branding: `assets/logo.png` now backs the macOS app icon and in-app brand
  marks via `ui/logo.png` (#185/#188).
- Cloud macOS release workflow `.github/workflows/release-macos.yml`: validates release tag,
  manifests, lockfiles and CHANGELOG, builds the arm64 app/DMG on GitHub's macOS arm64 runner
  (ad-hoc signed by default, Developer ID/notarization when Apple secrets are configured), verifies
  bundle version and checksum, and publishes GitHub Release assets (#189).

### Changed

- Workbench split semantics now move the active tab to a new right pane, disable Split for
  single-tab panes with a catalog explanation, and never seed duplicate Guide panes on split or
  edge drops (#178/#181).
- Results and Activity now have distinct information architecture: Results renders outcome/artifact
  cards with outcome badges and result previews; Activity renders a turn-grouped execution timeline
  with call counts, step markers, optional durations and call references (#179/#182).
- Composer permission and Enter hints were removed; the DSH-aligned shell keeps the compact
  send control and accessible labels (#175/#180).
- Release validation now checks workspace/Tauri manifests, both lockfiles, the CHANGELOG heading
  and optional release tag via `scripts/check-release-version.py`.

### Documentation

- Recorded the Workbench interaction model, PTY terminal contract and security boundaries in
  `docs/desktop-ui-rooms.md`, `docs/terminal.md`, `docs/desktop-security.md` and
  `docs/desktop-acceptance.md`.
- Added `docs/conversation-rendering.md` with the researched Markdown, reasoning, tool-call and
  turn-progress rendering model derived from DSH, OpenCode and Codex (#187).

### Verification

- Full Rust workspace checks (`fmt`, `check --locked`, `clippy -D warnings`, `test --locked`,
  `+1.89.0 check --locked`), Tauri host checks/tests, and UI model/icon/contract tests pass.
- Host integration tests cover real PTY, Seatbelt sandbox, audit denial, UTF-8 output and
  process-group cleanup; cloud macOS build validates the packaged bundle and DMG.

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
