# Changelog

All notable changes are recorded here. Tags follow [versioning](docs/versioning.md).

## v0.4.3 - 2026-12-30

### Added

- Read-only workspace tools: `workspace_list`, `workspace_read`, `workspace_glob`, and
  `workspace_grep` (L1 policy actions `workspace.list`, `workspace.read`, `workspace.glob`,
  `workspace.grep`) work in every permission mode with bounded, truncated results and
  untrusted-data guidance in the tool-use policy (#261/#263/#264/#267).
- `list_scripts` (`workspace.list_scripts`) discovers runnable workspace scripts under
  `scripts/` in every permission mode (#270).

### Fixed

- `run_script` results with a non-zero or missing exit code render as failed tool rows with
  catalogued summaries (`tool.script_completed`, `tool.script_exited`,
  `tool.script_terminated`), while structured results sent to the model stay unchanged
  (#262/#265).

### Changed

- Every tool-enabled model request states the active permission mode in the system prompt, and
  the `run_script` description points to that mode and notes that Workspace Write and Full
  Access allow outbound network access, so the model attempts real requests instead of
  assuming they are blocked (#269).
- `write_file` and `run_script` accept script files only under the workspace `scripts/`
  directory and reject other script paths with `script_outside_scripts_dir` (#270).
- Hook system design and implementation plan documents added (#270).

## v0.4.2 - 2026-12-30

### Fixed

- Project switcher no longer moves keyboard focus into the search input when opened, so the
  first click on a project row selects that row instead of first leaving the search field.

## v0.4.1 - 2026-12-30

### Added

- Projects and sessions: Project and Session contracts with SQLite migration (#229), project
  workspace isolation and worker sandbox boundaries (#230), session runtime isolation with
  correlated IPC events (#231/#232), Project chip/switcher and Control Center management
  (#234), persistent resumable batch questions with inline Lead UI (#233/#243),
  clarification-first tool preference (#239), duplicate tool-call blocking within an execution
  (#238), composer permission mode switch (#237), and Stop moved into the send button with live
  turn phases (#236).
- Artifacts shelf: produced-file allowlist (`write_file` and successful `run_script`),
  structured normalized `path` and `exit_code` tool fields, path-merged entries, deep-link
  locate from conversation cards, and catalogued accessibility labels (#244).

### Fixed

- Project switcher click and selection races (#240) and header drag-region interception:
  `#projectSwitcher` opts out of `data-tauri-drag-region` so clicks on panel padding no longer
  start a window drag; the main window enables `acceptFirstMouse`.
- Composer shadow no longer covers conversation content (#235).

### Changed

- Desktop builds omit the optional Wasm runtime: `agent-infra`'s `wasm-runtime` feature gates
  `wasmtime`, `agent-host` keeps `wasm-plugins` enabled by default for workspace tests, and
  `src-tauri` disables default features and fails closed (`InvalidConfig`) when Wasm tools are
  configured without the runtime. The desktop `Entitlements.plist` no longer requests the
  Wasmtime JIT entitlement.

### Verification

- Full Rust workspace checks (`fmt`, `check --locked`, `clippy --workspace --locked -- -D warnings`,
  `test --locked`, `+1.89.0 check --locked`), Tauri checks/tests, `agent-host --no-default-features`
  tests, JS model/contract tests, and `python3 scripts/check-release-version.py` pass.
- Signed local macOS `.app`/`.dmg` package `Soma_0.4.1_aarch64.dmg` is validated.

## v0.4.0 - 2026-12-29

### Added

- Conversation Markdown rendering foundation (#197/#201): vendored `marked` lexer (MIT notice) with
  an allowlisted DOM renderer, literal raw-HTML handling, safe link/image policy, streaming
  settled-block reuse, code copy feedback, GFM tables/task lists, and catalogued accessibility
  labels.
- Structured conversation turns (#198/#202): turn/step/block projection, foldable completed-turn
  process disclosures, reasoning rows with lazy Markdown, tool rows with lifecycle states,
  durations, target paths, and Activity locate integration.
- Persisted ordered assistant blocks and live process events (#199/#203): provider
  `reasoning_content` parsing, schema v4 `conversation_messages.blocks` and
  `tool_calls.duration_ms` additive v1–v3 migration with legacy block synthesis, and live
  `reasoning_delta`/`tool_started`/`tool_finished` events over `model-stream`.
- Specialized tool result cards (#208/#210): file, script, memory-search, skill, and generic
  result cards with bounded text/matches, safe malformed/truncated fallbacks, file-open action,
  and Results navigation.
- Assistant reply copy action and conversation presentation polish (#209/#211): raw reply copy
  with success/failure feedback, catalog/UI contract labels, and bounded answer widths.

### Fixed

- Streaming response byte budgets (#204/#206): `ModelContext.max_response_bytes` is enforced while
  streaming with bounded frame buffers, early stop propagated through model/credential transport
  callbacks without flushing redaction tails, `response_too_large`/`response_limit` mapping, and
  coverage for non-streaming/default stream paths.
- Live process ordering and stream event scoping (#205/#207): intermediate streamed text moves
  into the process timeline before tools, reasoning finalizes on text/tool/reset, every
  `model-stream` event carries `request_id`, events emit only to the originating window, and stale
  events are ignored.

### Changed

- Workspace cleanup (#212/#214): removed the always-empty reasoning duration contract and
  redundant committed `ToolView.state` (history now derives state from outcome while live events
  retain lifecycle state), removed unused workspace/crate dependencies, inherited package
  metadata, and brought Cargo checks to zero warnings.
- Milestone planning aligned in `docs/milestone-alignment.md`: Conversation Rendering (#12) is
  complete, #213 records deferred architecture boundaries, and Workers (#160) is proposed as the
  next increment pending business discussion.

### Verification

- Full Rust workspace checks (`fmt`, `check --locked`, `clippy --workspace --locked -- -D warnings`,
  `test --locked`, `+1.89.0 check --locked`), Tauri checks/tests, and JS model/icon/contract tests
  pass with `python3 scripts/check-release-version.py`.
- Headless browser probes cover Markdown, structured turns, live process ordering/event scope,
  specialized tool cards, reply copy feedback, Results/Activity/Context, and terminal UI behavior;
  the signed local macOS `.app`/`.dmg` package is validated.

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
  process-group cleanup; the local signed macOS build validates the packaged v0.3.0 bundle and DMG.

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
