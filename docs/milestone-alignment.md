# Milestone and business-requirement alignment

- Aligned: 2026-12-29 after the local macOS MVP, Desktop IA core delivery, Context Compaction,
  Results/Activity split, user-facing prompt style (#195), Conversation Rendering delivery
  (#197–#199, #204/#205, #208/#209), and maintenance cleanup (#212).
- Scope decision (2026-12-27): the desktop MVP is the **local macOS 14+ Apple silicon** app. It
  does not require notarization, Windows x64, or MCP configuration-editing UI. Windows x64
  remains the lowest-priority post-MVP platform work.
- Sources: [development roadmap](development-roadmap.md), [desktop MVP scope](desktop-mvp.md),
  [desktop acceptance](desktop-acceptance.md), [desktop UI direction](desktop-ui-rooms.md),
  [conversation rendering](conversation-rendering.md), [M1 acceptance](m1-acceptance.md),
  [M3 acceptance](m3-acceptance.md), roadmap issue #1, architecture follow-up #213, and GitHub
  milestones.

## Business goal

The local macOS MVP is a local-first desktop Agent: conversations with a configured model
provider, scoped local memory, first-class Skills loaded on demand, and controlled tool calls
through one host authorization path. **M0 through M3 form that MVP and are complete for the
recorded local macOS acceptance.** The local desktop product surface now includes the DSH-aligned
single-window workspace, Context Compaction, and structured Conversation Rendering. M4+ is not
started and is out of scope until a separate product decision.

## Milestone status

| Milestone | Business outcome | Implementation state | Issues / evidence | Exit decision |
| --- | --- | --- | --- | --- |
| M0 Foundations | Workspace contracts, CI baseline, English-first maintenance, architecture | Complete | 9/9 closed | Complete |
| M1 Security kernel | One policy/approval/grant/credential/audit path | Complete for the local macOS MVP. Desktop interactive approval and OS presence were removed; app-signed evidence, policy, grants, credentials, and audit remain | #24 closed as superseded by the automatic evidence path; #30 closed with [M1 acceptance](m1-acceptance.md) | M1 complete. Windows and notarization are post-MVP and do not reopen M1 |
| M2 Local desktop agent | Conversation workflow, memory, Skills, provider, English UI, local macOS packaging | Complete. The Chat UI, first-run setup, three permission modes, Memory/Skills/MCP drawers, Stop/Retry, streamed replies, and local acceptance evidence landed. A local Developer ID-signed app and DMG run on macOS | #36 and #115 closed with [desktop acceptance](desktop-acceptance.md); #113 moved to the Post-MVP milestone | M2 complete for the local macOS MVP. Notarization, Windows, and MCP connection editing are post-MVP |
| M3 Controlled tools | MCP/Wasm tool-calling, sources, recovery, and authorization through the shared gateway | Complete for the local macOS MVP. Host tests cover Wasm/MCP, recovery, limits, and policy; the real provider invoked a configured MCP tool, and the MCP drawer read resources, prompts, remote Skills, and listed Skill files with automatic signed evidence | #40 and #41 closed; [M3 acceptance](m3-acceptance.md) records evidence. #112 closed for the delivered status/catalog/connect/read/manage UI; remaining connection editing and credential references are split to #149 in Post-MVP | M3 complete for the local macOS MVP. Third-party MCP validation, desktop Wasm configuration, and Windows are post-MVP |
| Context Compaction (#10) | Token budgeting, deterministic retention, model-assisted summaries, checkpoint inspection | Complete | #153–#156 closed; Context Workbench tab and conversation divider shipped (#155); milestone closed | Complete |
| Desktop IA: Control Center & Three-Column Workspace (#11) | DSH-aligned single-window shell, Workbench, Control Center, and reserved Workers column | Active. Floating/DSH shell, Workbench dock with Files/Preview/Results/Activity/Context/Terminal, conversation maximize, type-aware file open, split/dedupe rules, Results artifact split, Activity trace, and user-facing prompt style landed; Conversation Rendering supplies structured process data | #158, #159, #169, #171, #173, #175, #178, #179, #193, #195 closed; open #163 Browser (design-gated), #164 extension tabs (deferred); Workers moved to #14; remaining scope in [desktop UI direction](desktop-ui-rooms.md) | Core Workbench shipped; Browser needs an isolation/origin ADR/spike |
| Conversation Rendering (#12) | DSH-aligned safe Markdown and structured conversation process | Complete. Safe GFM DOM Markdown rendering/streaming (#197); structured turns, reasoning/tool rows, folding (#198); schema v4 ordered blocks/tool durations and live process events (#199); streaming response budget enforcement (#204/#206); live process ordering, reasoning finalization, and request-id-scoped window events (#205/#207); specialized tool result cards and Results/Preview links (#208/#210); assistant reply copy action and presentation polish (#209/#211) | #187 tracking issue closed; #197–#199, #204, #205, #208, #209 implemented; milestone closed | Complete; structured data and live-event scoping are foundations for future Workers |
| Maintenance & architecture backlog | Remove low-risk debt and record deferred design boundaries | #212 removed the dead reasoning duration contract, redundant committed `ToolView.state`, and unused workspace/crate dependencies; Cargo checks are warning-free. #213 tracks deferred reasoning retention/privacy decisions; blocks/layering moved to #216 | #212 closed; #213 open (no milestone) | Revisit #213 before M4/sync or private reasoning providers; low-risk cleanup is complete |
| M4 Identity & sync | Device pairing and E2E CRDT sync | Not started | #50 | Not scheduled; start only after an explicit next-increment decision |
| M5 Resilience & edge | Execution ownership, checkpoint handoff, headless/edge clients | Not started; headless CLI deferred | #51, #114 | Not scheduled |
| M6 Plugin ecosystem | Provenance, review, updates, revocation | Deferred; no concrete issues | — | Revisit later |
| M7 Distributed compute | Compute routing, budgets, settlement | Deferred; no concrete issues | — | Revisit after M5/M6 |
| Post-MVP | Optional platform and client follow-ups | Workspace script execution (#151) implemented for macOS; other items not started | Windows x64 (#113); MCP connection editing and credential references (#149); distribution/notarization; Voice room, compact window, full deliverables model | Tracked for later; none blocks the local macOS MVP |
| Personal Workspace Foundation (#13) | Life-first Project/Session isolation, explicit Project switching, AskQuestion, workspace binding | Active. #216 architecture baseline, #217 Project/Inbox storage and v5 migration, and #218 Project workspace isolation are complete; #219 backend runtime isolation/event correlation is in progress (frontend per-Session state/filtering next); #220–#221 follow | #216–#221 | Complete Phase 1 before Workers/routing |
| Workers & Project Tasks (#14) | Explicit one-level Worker runtime, structured handoff, Worker attention, Workers column, lightweight tasks | Planned | #222–#225; #160 closed as superseded | Phase 2; requires Phase 1 isolation |
| Smart Routing & Life Experience (#15) | Explicit/suggested routing, life/work templates and deliverables, ActionConfirmation | Planned | #226–#228 | Phase 3; depends on stable explicit switching |

## Requirement-to-issue map

| Desktop MVP requirement (`desktop-mvp.md`) | Evidence | State |
| --- | --- | --- |
| M1: exact-action policy, app-signed evidence, grants, credentials kept out of UI/logs/audit | Core/host contracts and tests; [M1 acceptance](m1-acceptance.md) | Complete; #30 closed |
| M2: configure provider, conversation persists/restores, unavailable provider keeps input for retry | Tauri/app/host tests and windowed A0–A3 evidence | Complete |
| M2: confirmed memory retained, scoped, inspect/delete, cross-agent isolation | Host/infra tests and windowed B1/B2 evidence | Complete |
| M2: Skill summaries, on-demand `load_skill`, path containment, unrelated task does not load body | Host/app/infra tests and windowed C1/C2 evidence | Complete |
| M2: built-in tool loop, unknown/malformed/over-budget fail closed, cancellation bounded | App/host/infra tests; Stop/trajectory-stats windowed probe | Complete |
| M2: English catalog, locale fallback, localized errors/accessibility | Catalog/UI tests and E1 evidence | Complete |
| M3: low-risk external tool and policy-gated action; changed scope, rejected/stale grants, single-use consumption | Host/infra tests; automatic evidence path | Complete |
| M3: explicitly configured MCP server, model tool call, catalog change/disconnect, remote Skill stays content | Host/infra tests; real-provider stdio MCP call; A6–A8 windowed evidence | Complete; #41 closed |
| Platform coverage | Local macOS 14+ Apple silicon Developer ID-signed app and DMG; acceptance recorded | Complete for the local macOS MVP; Windows is #113 post-MVP |

## Open issue inventory (2026-12-29)

| Issue | Milestone | State / disposition |
| --- | --- | --- |
| #1 Development roadmap | — | Open tracker; status updated for the life-first workspace plan |
| #213 Architecture: reasoning retention and privacy boundaries | — | Open design record; blocks/layering moved to #216; revisit before M4/sync/private reasoning providers |
| #216–#221 Personal Workspace Foundation issues | Personal Workspace Foundation (#13) | #216/#217/#218 closed; #219 backend runtime isolation and event correlation complete, frontend per-Session state/filtering next; #220 AskQuestion and #221 Project switcher UI open |
| #222–#225 Worker runtime/handoff, Worker AskQuestion/attention, Workers column, ProjectTask | Workers & Project Tasks (#14) | Planned Phase 2; #160 closed as superseded |
| #226–#228 explicit/suggested routing, life/work templates and deliverables, ActionConfirmation | Smart Routing & Life Experience (#15) | Planned Phase 3 |
| #163 Embedded Browser tab with origin policy and isolation | Desktop IA (#11) | Open; design-gated by Tauri 2 embedding/origin-isolation ADR/spike |
| #164 Extension Workbench tabs | Desktop IA (#11) | Open; deferred umbrella, split per tab when scheduled |
| #149 MCP connection editing and credential references | Post-MVP (#9) | Open; optional small usability increment later |
| #113 Windows x64 build and packaged acceptance | Post-MVP (#9) | Open; lowest priority post-MVP |
| #50 M4 device pairing and sync; #51/#114 M5 ownership/headless | M4/M5 (#5/#6) | Not scheduled; require a separate product decision |
| M6 (#7), M7 (#8) | — | Empty placeholders with no concrete issues; keep deferred |

## Proposed next increments

1. **Personal Workspace Foundation (#13) — current focus.** #216 architecture contract, #217
   Project/Inbox persistence with additive v4→v5 migration, and #218 per-Project workspace
   isolation are complete. #219 backend runtime isolation and event/response correlation are
   implemented; frontend per-Session draft/stream state and stale-response filtering remain before
   #220 AskQuestion and #221 explicit Project chip/switcher/Control Center UI.
2. **Workers & Project Tasks (#14) — planned.** Explicit one-level Worker runtime with structured
   handoff (#222), Worker AskQuestion/attention (#223), Workers column UI (#224), and lightweight
   ProjectTask board (#225). No automatic delegation in the first Worker slice.
3. **Smart Routing & Life Experience (#15) — planned.** Explicit `@project`/suggestion routing
   (#226), travel/presentation templates and deliverables baseline (#227), and explicit
   ActionConfirmation for external side effects (#228). Routing starts only after explicit
   switching and isolation are stable.
4. **Desktop IA (#11):** #163 Browser remains design-gated; #164 extension tabs stay deferred.
5. **Parked:** M4 (#50), M5 (#51/#114), M6/M7, Windows (#113), notarization, #149 MCP
   configuration, Voice room, compact/multi-window support, and full deliverables/export.

## Deferred / non-goals

- M4+ (pairing/CRDT sync, handoff/edge), M6 plugin distribution, and M7 distributed compute are
  not part of M0–M3 and are not scheduled.
- Headless CLI / local daemon (#114, M5) is deferred; pulling it forward requires a new ADR under
  ADR-0001's revisit rule.
- OAuth connector flows, a marketplace, and a first-class deliverables/export model are not part
  of the shipped local MVP. The Results shelf collects successful tool artifacts (#193) but is not
  a full deliverables system.
- Remote MCP Skills remain source-labelled content; they do not gain tool authority.
- Workspace scripts run only through the dedicated `run_script` tool within the policy and
  Seatbelt boundary (#151); arbitrary shell strings remain excluded.
- Notarization/stapling, Windows, and MCP connection-editing UI are post-MVP; none is required
  for the local macOS MVP.

## Recorded post-MVP desktop experience items

The shipped desktop follows the DSH-aligned shell and Workbench direction in
[desktop UI direction](desktop-ui-rooms.md). Remaining or deferred experience items:

- **Browser (#163):** isolated embedded browser with allowed-origin policy and no host IPC exposure.
- **Workers (#222–#225):** explicit one-level worker sessions, structured handoff, attention,
  Workers column, and lightweight ProjectTask; built on Phase 1 Project/Session isolation.
- **Extension Workbench tabs (#164):** Plan, Deliverables/Changes, Schedule task, Timeline, Session
  Inspector, embedded conversations; split per tab when scheduled.
- **Voice room:** ASR/TTS, microphone capture, transcript/privacy policy, and a room switch. No fake
  microphone affordance is shown.
- **Deliverables / artifacts:** generated files with storage, provenance, preview, and export;
  beyond the Results artifact shelf.
- **Compact / separate window:** multi-window Tauri management or a compact mode.
- **MCP connection configuration and credential references (#149):** add/edit `mcp.json` entries
  and resolve credential references without secret exposure (Post-MVP).

The Activity timeline and Context checkpoint surfaces are shipped (#155, #179, #193); they are not
deferred.

## Open decisions / user actions

- No manual MVP acceptance action remains. The local macOS evidence is recorded in
  [desktop acceptance](desktop-acceptance.md).
- Conversation Rendering (#12) and low-risk cleanup (#212) are complete. The active next
  milestone is Personal Workspace Foundation (#13), followed by Workers & Project Tasks (#14)
  and Smart Routing & Life Experience (#15).
- #163 Browser remains design-gated by an accepted embedding/origin-isolation ADR/spike.
- #164 extension tabs, Voice room, compact window, and first-class deliverables require a later
  product decision.
- Windows x64 (#113) and MCP connection editing (#149) remain post-MVP; #149 is the only
  candidate small pre-Workers usability increment.
- Notarization/stapling is intentionally not required for this MVP and is not scheduled.
- M4/M5 (#50/#51/#114) remain unscheduled until a separate multi-device/edge decision.

## Verification

- Code gate: `cargo fmt --all -- --check`, `cargo check --workspace --locked`,
  `cargo clippy --workspace --locked -- -D warnings`, `cargo test --workspace --locked`,
  `cargo +1.89.0 check --workspace --locked`; Tauri: fmt check, check, clippy, tests, and
  `python3 scripts/check-release-version.py`.
- JS gates: `node scripts/test-workbench.mjs`, `node scripts/test-ui-icons.mjs`,
  `node scripts/test-ui-contract.mjs`, `node scripts/test-markdown.mjs`,
  `node scripts/test-conversation-model.mjs`, `node scripts/test-conversation.mjs`, plus JS
  syntax checks.
- CI required checks: Rust stable, Rust minimum, Tauri desktop (macOS). A Windows job is tracked
  in post-MVP #113.
- Evidence docs: [M1 acceptance](m1-acceptance.md), [M3 acceptance](m3-acceptance.md),
  [desktop acceptance](desktop-acceptance.md), [desktop UI direction](desktop-ui-rooms.md),
  [conversation rendering](conversation-rendering.md).
