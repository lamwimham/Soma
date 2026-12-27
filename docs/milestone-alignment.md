# Milestone and business-requirement alignment

- Aligned: 2026-12-27 after the local macOS MVP acceptance, the approval-UI removal (#146), and
  the documentation cleanup (#148).
- Scope decision (2026-12-27): the desktop MVP is the **local macOS 14+ Apple silicon** app. It
  does not require notarization, Windows x64, or MCP configuration-editing UI. Windows x64
  remains the lowest-priority post-MVP platform work.
- Sources: [development roadmap](development-roadmap.md), [desktop MVP scope](desktop-mvp.md),
  [desktop acceptance](desktop-acceptance.md), [desktop UI direction](desktop-ui-rooms.md),
  [M1 acceptance](m1-acceptance.md), [M3 acceptance](m3-acceptance.md), and GitHub milestones.

## Business goal

The local macOS MVP is a local-first desktop Agent: conversations with a configured model
provider, scoped local memory, first-class Skills loaded on demand, and controlled tool calls
through one host authorization path. **M0 through M3 form that MVP and are complete for the
recorded local macOS acceptance.** M4+ is not started and is out of scope until a separate
product decision.

## Milestone status

| Milestone | Business outcome | Implementation state | Issues / evidence | Exit decision |
| --- | --- | --- | --- | --- |
| M0 Foundations | Workspace contracts, CI baseline, English-first maintenance, architecture | Complete | 9/9 closed | Complete |
| M1 Security kernel | One policy/approval/grant/credential/audit path | Complete for the local macOS MVP. Desktop interactive approval and OS presence were removed; app-signed evidence, policy, grants, credentials, and audit remain | #24 closed as superseded by the automatic evidence path; #30 closed with [M1 acceptance](m1-acceptance.md) | M1 complete. Windows and notarization are post-MVP and do not reopen M1 |
| M2 Local desktop agent | Conversation workflow, memory, Skills, provider, English UI, local macOS packaging | Complete. The Chat UI, first-run setup, three permission modes, Results shelf, Memory/Skills/MCP drawers, Stop/Retry, streamed replies, and local acceptance evidence landed. A local Developer ID-signed app and DMG run on macOS | #36 and #115 closed with [desktop acceptance](desktop-acceptance.md); #113 moved to the Post-MVP milestone | M2 complete for the local macOS MVP. Notarization, Windows, the activity timeline, and MCP connection editing are post-MVP |
| M3 Controlled tools | MCP/Wasm tool-calling, sources, recovery, and authorization through the shared gateway | Complete for the local macOS MVP. Host tests cover Wasm/MCP, recovery, limits, and policy; the real provider invoked a configured MCP tool, and the MCP drawer read resources, prompts, remote Skills, and listed Skill files with automatic signed evidence | #40 and #41 closed; [M3 acceptance](m3-acceptance.md) records evidence. #112 closed for the delivered status/catalog/connect/read/manage UI; remaining connection editing and credential references are split to #149 in Post-MVP | M3 complete for the local macOS MVP. Third-party MCP validation, desktop Wasm configuration, and Windows are post-MVP |
| M4 Identity & sync | Device pairing and E2E CRDT sync | Not started | #50 | Not scheduled; start only after an explicit next-increment decision |
| M5 Resilience & edge | Execution ownership, checkpoint handoff, headless/edge clients | Not started; headless CLI deferred | #51, #114 | Not scheduled |
| M6 Plugin ecosystem | Provenance, review, updates, revocation | Deferred; no concrete issues | — | Revisit later |
| M7 Distributed compute | Compute routing, budgets, settlement | Deferred; no concrete issues | — | Revisit after M5/M6 |
| Post-MVP | Optional platform and client follow-ups | Workspace script execution (#151) implemented for macOS; other items not started | Windows x64 (#113); MCP connection editing and credential references (#149); sandboxed workspace script execution (#151, macOS); distribution/notarization; recorded Voice, deliverables, router/worker, compact-window, and activity-timeline backlog | Tracked for later; none blocks the local macOS MVP |

## Requirement-to-issue map

| Desktop MVP requirement (`desktop-mvp.md`) | Evidence | State |
| --- | --- | --- |
| M1: exact-action policy, app-signed evidence, grants, credentials kept out of UI/logs/audit | Core/host contracts and tests; [M1 acceptance](m1-acceptance.md) | Complete; #30 closed |
| M2: configure provider, conversation persists/restores, unavailable provider keeps input for retry | Tauri/app/host tests and windowed A0–A3 evidence | Complete |
| M2: confirmed memory retained, scoped, inspect/delete, cross-agent isolation | Host/infra tests and windowed B1/B2 evidence | Complete |
| M2: Skill summaries, on-demand `load_skill`, path containment, unrelated task does not load body | Host/app tests and windowed C1/C2 evidence | Complete |
| M2: built-in tool loop, unknown/malformed/over-budget fail closed, cancellation bounded | App/host/infra tests; Stop/trajectory-stats windowed probe | Complete |
| M2: English catalog, locale fallback, localized errors/accessibility | Catalog/UI tests and E1 evidence | Complete |
| M3: low-risk external tool and policy-gated action; changed scope, rejected/stale grants, single-use consumption | Host/infra tests; automatic evidence path | Complete |
| M3: explicitly configured MCP server, model tool call, catalog change/disconnect, remote Skill stays content | Host/infra tests; real-provider stdio MCP call; A6–A8 windowed evidence | Complete; #41 closed |
| Platform coverage | Local macOS 14+ Apple silicon Developer ID-signed app and DMG; acceptance recorded | Complete for the local macOS MVP; Windows is #113 post-MVP |

## Next decision

There are no open M0–M3 requirement items. The selected post-MVP increment, sandboxed
workspace script execution (#151), is implemented for macOS. M4 (#50) remains the roadmap's next
declared milestone but has not been started; device pairing and encrypted sync are not needed for
local use. The next increment should still be chosen explicitly. Do not open parallel work on
M4/M5, Windows (#113), MCP connection configuration (#149), notarization, or the deferred UI
rooms.

## Deferred / non-goals

- M4+ (pairing/CRDT sync, handoff/edge), M6 plugin distribution, and M7 distributed compute are
  not part of M0–M3 and are not scheduled.
- Headless CLI / local daemon (#114, M5) is deferred; pulling it forward requires a new ADR under
  ADR-0001's revisit rule.
- OAuth connector flows and a marketplace are not part of the MVP.
- Remote MCP Skills remain source-labelled content; they do not gain tool authority.
- Script or shell execution is not a built-in M0–M3 tool; it would require a separate tool and
  permission design.
- Notarization/stapling, Windows, and MCP connection-editing UI are post-MVP; none is required
  for the local macOS MVP.

## Recorded post-MVP desktop experience milestones (not scheduled)

The selected **B · Rooms** direction is the target desktop experience; the Chat slice is what
shipped in the MVP. The remaining pieces stay recorded in [desktop UI direction](desktop-ui-rooms.md)
and do not block M0–M3:

- **Voice room:** ASR/TTS, microphone capture, transcript/privacy policy, and a room switch. No
  fake microphone affordance is shown.
- **Deliverables / artifacts:** generated files with storage, provenance, preview, right-hand
  shelf, and export. The shipped Results shelf lists only tool outcomes.
- **Router and worker sessions:** orchestration, workstreams, budgets, and state; aligns with
  later M5/M7 work.
- **Compact / separate window:** multi-window Tauri management or a compact mode.
- **Activity timeline:** the Chat first slice shows tool outcomes in the thread and Results shelf;
  a separate activity/dispatch-resolution timeline is not implemented.
- **MCP connection configuration and credential references (#149):** add/edit `mcp.json`
  connection entries and resolve credential references without secret exposure.

## Open decisions / user actions

- No manual MVP acceptance action remains. The local macOS evidence is recorded in
  [desktop acceptance](desktop-acceptance.md).
- Choose the next product increment after using the local MVP: M4 sync, local capability work such
  as script execution, or one of the post-MVP follow-ups. Do not start more than one.
- Windows x64 (#113) and MCP connection editing (#149) remain post-MVP and lowest priority.
- Notarization/stapling is intentionally not required for this MVP and is not scheduled.
- Schedule the Voice room, deliverables, router/worker sessions, compact window, or activity
  timeline only after a product decision.

## Verification

- Code gate: `cargo fmt --all -- --check`, `cargo clippy --workspace --locked -- -D warnings`,
  `cargo test --workspace --locked`; Tauri: `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check`,
  `cargo check --manifest-path src-tauri/Cargo.toml --locked`,
  `cargo test --manifest-path src-tauri/Cargo.toml --lib`.
- CI required checks: Rust stable, Rust minimum, Tauri desktop (macOS). A Windows job is tracked
  in post-MVP #113.
- Evidence docs: [M1 acceptance](m1-acceptance.md), [M3 acceptance](m3-acceptance.md),
  [desktop acceptance](desktop-acceptance.md), [desktop UI direction](desktop-ui-rooms.md).
