# Milestone and business-requirement alignment

- Aligned: 2026-12-24 against `main` including #109, #110, #111 and #116; #40 is closed and
  #109 is merged. Refreshed with the B · Rooms Chat first slice of #115.
- Delivery priority (2026-12-26): macOS 14+ Apple silicon is the first end-to-end target. Windows
  11 x64 remains a launch target but is the lowest-priority workstream and must not block macOS
  progress.
- Scope: align the milestone roadmap, open issues and implemented evidence with the business goal of
  the desktop MVP, and keep the next steps on a single converging critical path.
- Sources: [development roadmap](development-roadmap.md), [desktop MVP scope](desktop-mvp.md),
  [desktop UI direction](desktop-ui-rooms.md), [M1 acceptance](m1-acceptance.md),
  [M3 acceptance](m3-acceptance.md), GitHub milestones and issues.

## Business goal (north star)

The first release is a local-first desktop Agent for **macOS 14+ Apple silicon and Windows 11 x64**
(`docs/desktop-mvp.md`): conversations with a configured model provider, scoped local memory,
first-class Skills loaded on demand, and controlled Wasm/MCP tool calls through one host
authorization path. **macOS 14+ Apple silicon is the first platform to reach end-to-end
acceptance; Windows 11 x64 is the lowest-priority follow-up.** **M0 through M3 form the desktop
MVP**; M4+ is out of scope until M3 exit criteria are met.

## Milestone status

| Milestone | Business outcome | Implementation state | Open issues / evidence | Exit decision |
| --- | --- | --- | --- | --- |
| M0 Foundations | Workspace contracts, CI baseline, English-first maintenance, architecture | Complete | 9/9 closed | Complete |
| M1 Security kernel | One policy/approval/grant/credential/audit path, verified on platforms | Code and contract tests complete; desktop interactive approval/OS-presence evidence was retired on 2026-12-27 | #24 (platform checks), #30 (M1 acceptance matrix); evidence in `docs/m1-acceptance.md`; historical decision in `docs/desktop-approval-decision.md` | Keep open until remaining #24/#30 evidence; macOS rows are the current priority and Windows rows are the lowest-priority follow-up. The macOS package is Developer ID-signed locally; notarization and remaining platform checks remain open |
| M2 Local desktop agent | Interactive desktop workflow: conversation, memory, Skills, provider, English UI, packaging | Runtime, host composition, Tauri commands and headless tests landed. The B · Rooms Chat first slice landed under `ui/` (#115): conversation, first-run provider setup, DeepSeek Harness-style permission modes (**Read Only** / **Workspace Write** / **Full Access**), streamed assistant text, Results shelf, Memory, Skills, and MCP drawers, Stop/Retry, catalog-backed English. Every policy-gated desktop L2 action uses automatic app-signed approval evidence with no approval card or OS presence check. Remaining MCP credentials and server-creation/editing UI, a separate activity timeline, Windows build/CI, notarization, and remaining windowed acceptance remain open. Partial macOS runs on 2026-12-26 recorded A0/A1/A2/A3/A4/E1 passes, B1 partial/B2 passes, C1/C2 passes, and an A5 pass. A1/A2/A3/C1 were exercised with a real configured provider in the signed packaged build. Streaming text (including a tool-call round) was then checked with the real provider on the debug and rebuilt signed app. The MCP drawer and a configured stdio server then passed the external-L2 path on the signed build; the interactive D1/D2/D3/E2 approval rows were retired on 2026-12-27. MCP credentials and server-creation/editing, and a third-party MCP server remain open in `docs/desktop-acceptance.md`; a windowed automatic MCP read, a windowed resource capability-read probe, a windowed Stop/trajectory-stats probe, and signed-build enable/disable/remove and configuration-error checks are recorded there. A Developer ID-signed local macOS `.app`/`.dmg` builds with `LSMinimumSystemVersion` 14.0, hardened runtime, and the Wasm JIT entitlement; the packaged build was launched in a clean profile and exercised the Skills refresh/inspect path. Notarization and stapling remain open because Apple notarization credentials are not configured. Data localization/redaction is a separate follow-up in `docs/backlog/data-localization-and-redaction.md` | #36 (packaging/manual acceptance), #112 (remaining MCP UI), #113 (Windows x64 build/CI), #115 (remaining UI slices); design/scope in `docs/desktop-ui-rooms.md` | Keep open until remaining UI, manual runbook evidence and packaging exist; prioritize macOS packaging and acceptance and treat Windows x64 as lowest priority |
| M3 Controlled tools | Wasm/MCP tools, sources and approvals through the shared gateway, recovery of unknown outcomes | Contract/host implementation landed (#98–#109): MCP lifecycle/transports/tools/resources/prompts/remote Skills, shared gateway, audit references, fail-closed tests, restart/dispatch recovery tests. The Chat UI now renders real tool outcomes and an MCP drawer over `mcp.json`; external L2 actions use automatic app-signed approval evidence with no approval card. A real provider invoked a configured stdio MCP tool. The MCP drawer can lazily read advertised resources, prompts, remote Skills, and listed Skill files through host `mcp.read`, and can persist enable/disable and removal in `mcp.json`; a windowed automatic MCP read probe and signed enable/disable/remove/config-error checks are recorded, while MCP credentials/server-creation editing remain open | #40 closed; #41 (cross-layer acceptance), #112 (remaining MCP credential/server UI), #113/#115 (desktop build/UI) | Keep open until #41 acceptance evidence exists; prioritize macOS acceptance and defer Windows parity to the lowest-priority follow-up |
| M4 Identity & sync | Device pairing, E2E CRDT sync | Not started | #50 | Start only after #41 |
| M5 Resilience & edge | Execution ownership, checkpoint handoff, headless/edge clients | Not started; headless CLI captured as deferred | #51, #114 (ADR-0001 revisit) | Start only after #50; #114 not on the MVP path |
| M6 Plugin ecosystem | Provenance, review, updates, revocation | Deferred; no concrete issues | — | Revisit after desktop MVP |
| M7 Distributed compute | Compute routing, budgets, settlement | Deferred; no concrete issues | — | Revisit after M5/M6 |

## Requirement-to-issue map

| Desktop MVP requirement (`desktop-mvp.md`) | Issues | State |
| --- | --- | --- |
| M1: exact-action policy, approval, grants, credentials out of UI/logs/audit | #27–#30 (closed code work), #24/#30 evidence | Code verified by tests; desktop OS-presence approval retired 2026-12-27; remaining platform evidence pending |
| M2: configure provider, conversation persists/restores, provider unavailable keeps input for retry | #36, #115 | First-run provider setup (local 0600 credential file + `provider.json`), chat thread, error/retry, and Stop are implemented in `ui/` + `src-tauri`; environment path preserved. Windowed acceptance pending |
| M2: confirmed memory retained, scoped, inspect/delete, cross-agent isolation | #36, #115 | Host/infra tests exist; Memory drawer with search, save, inspect, and delete is implemented; restart restores from the database |
| M2: Skill summaries, on-demand `load_skill`, path containment, unrelated task does not load body | #36, #115 | Host/app tests exist; Skills drawer with refresh and on-demand inspection is implemented; tool outcomes from the loop appear in the conversation/Results shelf. Remote MCP Skills are source-labelled content (host API, not a model tool) |
| M2: built-in tool loop, unknown/malformed/over-budget fail closed, cancellation bounded | #36, #41 | Test-verified (app/host/infra); Stop/cancel is wired in the UI |
| M2: English catalog, locale fallback, localized errors/accessibility | #115, #36 | New UI consumes `bootstrap`/`translate` catalog copy and accessibility labels; catalog coverage tests pass |
| M3: low-risk external tool + approval-gated change, rejection, changed destination, single-use grant, timeline | #41, #115 | Wasm/MCP/approval paths test-verified; policy-gated L2 actions use automatic app-signed approval evidence, the three **Permissions** modes, and real tool outcomes. No separate activity timeline; windowed acceptance pending |
| M3: explicitly configured MCP server, model tool call, catalog change/disconnect, remote Skill stays content | #40, #41, #112 | MCP lifecycle/tools/sources and audit references test-verified (#40 closed); desktop `mcp.json` config, status/connect/read drawer with persisted enable/disable/removal, and lazy `mcp.read` capability reads landed (#112 partial); the windowed automatic MCP read probe is recorded, while MCP credentials/server-creation editing remain open |
| M3: platform checks on signed desktop hosts (macOS Apple silicon, Windows x64) | #24, #30, #36, #113, #41 | Pending; Windows CI remains missing (#113); interactive approval adapter retired |

## Critical path (ordered, single focus)

1. **macOS M1 evidence (#24/#30 macOS rows).** Run the locally signed M1 harness on macOS 14+
   Apple silicon; record evidence, cancellation, locked-device behavior, and the decision
   addendum. Production Developer ID/notarization belongs to M2 packaging. Windows rows follow at
   the lowest priority.
2. **Finish the macOS desktop UI and MCP surface (#115, #112).** The B · Rooms Chat first slice is
   in `ui/`: conversation, first-run provider setup, automatic approval evidence with the
   three permission modes, Results shelf, Memory/Skills/MCP drawers, Stop/Retry, and
   catalog-backed English. Next:
   the remaining MCP credentials and server-creation/editing UI over the existing host methods,
   the windowed MCP capability-read probe, and any accepted gaps from the windowed acceptance
   run.
   Voice, deliverables, and
   router/worker sessions are recorded as post-MVP milestones and are not part of this work.
3. **macOS packaging and acceptance (#36).** Produce the macOS Apple silicon installable,
   execute and record `docs/desktop-acceptance.md` on macOS 14+ Apple silicon, then close #41
   (M3 acceptance) and record the macOS M1/M2/M3 milestone evidence.
4. **Lowest priority: Windows x64 parity (#113, Windows rows of #24/#30/#36).** Add the Windows
   job and evidence only after the macOS end-to-end path is recorded; do not let it block macOS
   progress. Close M1/M2/M3 formally once the required Mac and Windows rows exist, then start M4
   (#50) and M5 (#51). Do not start M4/M5, M6/M7, real OAuth connectors, or the headless CLI
   (#114) before #41.

## Deferred / non-goals for the desktop MVP

- M4+ (pairing/CRDT sync, handoff/edge), M6 plugin distribution, M7 distributed compute: no work
  before #41.
- Headless CLI / local daemon (#114, M5): the host library is already headless-testable; no CLI,
  daemon or listening socket ships with the desktop MVP. Pulling it forward requires a new ADR
  under ADR-0001's revisit rule.
- OAuth connector flows and connector marketplace: current MCP authentication is an explicit
  credential reference (host credential store + bearer header, 401/403 → `needs_auth`); OAuth
  is not part of M3 acceptance.
- Remote MCP Skills as an executable tool: they remain source-labelled content read through
  `mcp.read`; they do not gain tool authority or enter `ToolRegistry`.

## Recorded post-MVP desktop experience milestones (not scheduled)

The selected **B · Rooms** direction is the target desktop experience; the first slice is Chat.
The rest is recorded in [desktop UI direction](desktop-ui-rooms.md) so the next milestones can
build on it without redoing the shell. None of these is part of M2/M3 or the Chat first slice:

- **Voice room.** A default full-screen voice conversation with speech input/output and a room
  switch next to Chat. It needs new ASR/TTS adapters, microphone permissions/capture, transcript
  and privacy behavior, and provider/credential policy; none exists yet. Chat remains the usable
  room and no fake microphone affordance is shown.
- **Deliverables / artifacts.** A shelf that collects and previews generated slides, documents,
  or images with provenance and export. It needs an artifact model, storage, generation tools
  (with their permissions), and packaging work. The current Results shelf lists only real tool
  outcomes and their raw previews.
- **Router and worker sessions.** An orchestrator that routes work across worker sessions
  ("workstreams") with budgets and state. It needs a task/workstream model, scheduling, session
  delegation, and UI; it aligns with the later M5/M7 execution and distributed-compute work.
- **Compact / separate window.** Multi-window Tauri management or a compact mode; deferred from
  the single-window Chat slice.
- **Next MVP UI slice (not post-MVP):** the remaining MCP credentials and server-creation/editing UI (#112) remains
  inside the desktop MVP and is tracked above.

## Open decisions / user actions

- Complete and record the manual acceptance sequence (`docs/desktop-acceptance.md`); the
  2026-12-26/27 macOS runs recorded A0–A5, B1/B2, C1/C2, E1, streaming, and the MCP stdio
  probe. The interactive approval rows D1–D3/E2 were retired on 2026-12-27; notarization and
  remaining platform evidence are still open.
- Provide access to a Windows 11 x64 environment/runner only after macOS acceptance; Windows is
  the lowest-priority workstream for #113/#24 evidence.
- Confirm when to pull the headless CLI (#114) forward; default is after the desktop MVP.
- Real third-party MCP server validation for #41 (current MCP tests use scripted transports and a
  fake HTTP client) — choose a server/test endpoint when running the M3 acceptance sequence.
- Decide when to schedule the recorded Voice room, deliverables, and router/worker milestones
  (after the desktop MVP and platform evidence); opening their tracking issues/milestones is a
  follow-up.

## Verification

- Code gate: `cargo fmt --all -- --check`, `cargo clippy --workspace --locked -- -D warnings`,
  `cargo test --workspace --locked`; Tauri: `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check`,
  `cargo check --manifest-path src-tauri/Cargo.toml --locked`,
  `cargo test --manifest-path src-tauri/Cargo.toml --lib`.
- CI required checks: Rust stable, Rust minimum, Tauri desktop (macOS); Windows job pending #113.
- Evidence docs: `docs/m1-acceptance.md`, `docs/m3-acceptance.md`, `docs/desktop-acceptance.md`,
  `docs/desktop-ui-rooms.md`; this page records the mapping and ordering only.
