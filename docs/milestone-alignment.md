# Milestone and business-requirement alignment

- Aligned: 2026-12-29 after the local macOS MVP, Desktop IA core delivery, Context Compaction,
  Results/Activity split, user-facing prompt style (#195), and Conversation Rendering Slices 1–3
  (#197/#198/#199).
- Scope decision (2026-12-27): the desktop MVP is the **local macOS 14+ Apple silicon** app. It
  does not require notarization, Windows x64, or MCP configuration-editing UI. Windows x64
  remains the lowest-priority post-MVP platform work.
- Sources: [development roadmap](development-roadmap.md), [desktop MVP scope](desktop-mvp.md),
  [desktop acceptance](desktop-acceptance.md), [desktop UI direction](desktop-ui-rooms.md),
  [conversation rendering](conversation-rendering.md), [M1 acceptance](m1-acceptance.md),
  [M3 acceptance](m3-acceptance.md), and GitHub milestones.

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
| M2 Local desktop agent | Conversation workflow, memory, Skills, provider, English UI, local macOS packaging | Complete. The Chat UI, first-run setup, three permission modes, Memory/Skills/MCP drawers, Stop/Retry, streamed replies, and local acceptance evidence landed. A local Developer ID-signed app and DMG run on macOS | #36 and #115 closed with [desktop acceptance](desktop-acceptance.md); #113 moved to the Post-MVP milestone | M2 complete for the local macOS MVP. Notarization, Windows, and MCP connection editing are post-MVP |
| M3 Controlled tools | MCP/Wasm tool-calling, sources, recovery, and authorization through the shared gateway | Complete for the local macOS MVP. Host tests cover Wasm/MCP, recovery, limits, and policy; the real provider invoked a configured MCP tool, and the MCP drawer read resources, prompts, remote Skills, and listed Skill files with automatic signed evidence | #40 and #41 closed; [M3 acceptance](m3-acceptance.md) records evidence. #112 closed for the delivered status/catalog/connect/read/manage UI; remaining connection editing and credential references are split to #149 in Post-MVP | M3 complete for the local macOS MVP. Third-party MCP validation, desktop Wasm configuration, and Windows are post-MVP |
| Context Compaction (#10) | Token budgeting, deterministic retention, model-assisted summaries, checkpoint inspection | Complete | #153–#156 closed; Context Workbench tab and conversation divider shipped (#155); milestone closed | Complete |
| Desktop IA: Control Center & Three-Column Workspace (#11) | DSH-aligned single-window shell, Workbench, Control Center, and reserved Workers column | Active. Floating/DSH shell, Workbench dock with Files/Preview/Results/Activity/Context/Terminal, conversation maximize, type-aware file open, split/dedupe rules, Results artifact split, Activity trace, and user-facing prompt style landed | #158, #159, #169, #171, #173, #175, #178, #179, #193, #195 closed; open #163 Browser (P1), #160 Workers (P2), #164 extension tabs (P3); remaining scope in [desktop UI direction](desktop-ui-rooms.md) | Core Workbench shipped; Browser needs an isolation/origin design, Workers follows structured process data, extension tabs are deferred/split |
| Conversation Rendering (#12) | DSH-aligned safe Markdown and structured conversation process | Complete. Slice 1 (#197) ships safe GFM DOM rendering/streaming; Slice 2 (#198) ships structured turn/reasoning/tool rows and folding; Slice 3 (#199) ships schema v4 persisted blocks/tool durations, reasoning parsing, and live reasoning/tool lifecycle events with live process rows. Follow-up #204 enforces response byte budgets during streaming/default stream paths (#206); #205 fixes live process ordering, reasoning finalization, and request-id-scoped event delivery; #208 adds specialized tool result cards and bounded Results/Preview links; #209 adds the assistant reply copy action and bounded presentation polish | #187 tracking issue; #197–#199, #204, #205, #208, #209 implemented; milestone complete | Conversation Rendering complete; next Desktop IA product decisions (#163 Browser, #160 Workers) apply |
| M4 Identity & sync | Device pairing and E2E CRDT sync | Not started | #50 | Not scheduled; start only after an explicit next-increment decision |
| M5 Resilience & edge | Execution ownership, checkpoint handoff, headless/edge clients | Not started; headless CLI deferred | #51, #114 | Not scheduled |
| M6 Plugin ecosystem | Provenance, review, updates, revocation | Deferred; no concrete issues | — | Revisit later |
| M7 Distributed compute | Compute routing, budgets, settlement | Deferred; no concrete issues | — | Revisit after M5/M6 |
| Post-MVP | Optional platform and client follow-ups | Workspace script execution (#151) implemented for macOS; other items not started | Windows x64 (#113); MCP connection editing and credential references (#149); distribution/notarization; Voice room, compact window, full deliverables model | Tracked for later; none blocks the local macOS MVP |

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

## Active next increments

The local macOS MVP (M0–M3) is complete. Active local product work proceeds in this order:

1. **Conversation Rendering (#12) — complete:** #197 Markdown foundation, #198 structured turn/
   reasoning/tool process rows, #199 persisted ordered blocks/live process events, follow-up fixes
   #204 (streaming response budget) and #205 (live process ordering and request-id-scoped events),
   #208 specialized tool result cards, and #209 message copy action/presentation polish are
   implemented.
2. **Desktop IA (#11):** #163 Browser requires a Tauri 2 embedding and origin/isolation decision
   before implementation; #160 Workers should build on structured process data and follows the
   Conversation Rendering model; #164 extension tabs remain deferred and should be split when
   scheduled. Choose the next increment explicitly before starting.
3. **Not scheduled:** M4/M5 (#50/#51/#114), Windows x64 (#113), MCP connection configuration
   editing (#149), notarization, Voice room, a first-class deliverables model, and compact/multi-
   window support. Do not start these or parallel large increments without an explicit product
   decision.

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
- **Workers (#160):** worker/session contracts and the third column; depends on structured
  conversation/process data.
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
- Conversation Rendering (#12) is complete; choose the next Desktop IA increment (#163 Browser or
  #160 Workers) explicitly before starting it.
- Windows x64 (#113) and MCP connection editing (#149) remain post-MVP and lowest priority.
- Notarization/stapling is intentionally not required for this MVP and is not scheduled.
- Schedule the Voice room, first-class deliverables, compact window, or extension tabs only after a
  product decision.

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
