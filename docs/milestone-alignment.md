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
| Desktop IA: Control Center & Three-Column Workspace (#11) | DSH-aligned single-window shell, Workbench, Control Center, and reserved Workers column | Active. Floating/DSH shell, Workbench dock with Files/Preview/Results/Activity/Context/Terminal, conversation maximize, type-aware file open, split/dedupe rules, Results artifact split, Activity trace, and user-facing prompt style landed; Conversation Rendering supplies structured process data | #158, #159, #169, #171, #173, #175, #178, #179, #193, #195 closed; open #163 Browser (design-gated), #160 Workers (primary candidate), #164 extension tabs (deferred); remaining scope in [desktop UI direction](desktop-ui-rooms.md) | Core Workbench shipped; choose the next increment after business alignment. Browser needs an isolation/origin ADR/spike; Workers is the recommended primary increment |
| Conversation Rendering (#12) | DSH-aligned safe Markdown and structured conversation process | Complete. Safe GFM DOM Markdown rendering/streaming (#197); structured turns, reasoning/tool rows, folding (#198); schema v4 ordered blocks/tool durations and live process events (#199); streaming response budget enforcement (#204/#206); live process ordering, reasoning finalization, and request-id-scoped window events (#205/#207); specialized tool result cards and Results/Preview links (#208/#210); assistant reply copy action and presentation polish (#209/#211) | #187 tracking issue closed; #197–#199, #204, #205, #208, #209 implemented; milestone closed | Complete; structured data and live-event scoping are foundations for future Workers |
| Maintenance & architecture backlog | Remove low-risk debt and record deferred design boundaries | #212 removed the dead reasoning duration contract, redundant committed `ToolView.state`, and unused workspace/crate dependencies; Cargo checks are warning-free. #213 records canonical `blocks` storage, `AssistantBlock` layering, and reasoning retention decisions | #212 closed; #213 open (no milestone) | #213 is a design prerequisite to revisit before worker/sync/schema work; low-risk cleanup is complete |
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

## Open issue inventory (2026-12-29)

| Issue | Milestone | State / disposition |
| --- | --- | --- |
| #1 Development roadmap | — | Open tracker; update status paragraph to match this alignment |
| #213 Architecture: canonical blocks storage and reasoning retention semantics | — | Open design record; resolve scoped conversation-contract decisions before Workers/M4/schema migration |
| #160 Workers column and worker session switching | Desktop IA (#11) | Open; proposed primary next increment pending business discussion; split into reviewable child issues before coding |
| #163 Embedded Browser tab with origin policy and isolation | Desktop IA (#11) | Open; design-gated. Run a time-boxed Tauri 2 embedding/origin-isolation ADR/spike before implementation |
| #164 Extension Workbench tabs (Plan, Deliverables, Schedule, Timeline, Inspector, embedded conversations) | Desktop IA (#11) | Open; deferred umbrella, split per tab only when scheduled |
| #149 MCP connection editing and credential references | Post-MVP (#9) | Open; optional small user-facing increment, not a blocker for Workers |
| #113 Windows x64 build and packaged acceptance | Post-MVP (#9) | Open; lowest priority post-MVP |
| #50 M4 device pairing and sync; #51/#114 M5 ownership/headless | M4/M5 (#5/#6) | Not scheduled; require a separate product decision |
| M6 (#7), M7 (#8) | — | Empty placeholders with no concrete issues; keep deferred |

## Proposed next increment (pending business discussion)

The local desktop baseline is ready, but the next business increment should be chosen
explicitly before implementation.

1. **Recommended primary increment: Workers (#160).** It matches the single-window multi-worker
   product direction and builds on the just-completed structured Conversation Rendering model
   and request-id-scoped live events. It is application/host/UI work with existing policy and
   credential boundaries, avoiding the platform-embedding risk of Browser.
2. **Prerequisite decision: #213 (scoped).** Before worker sessions introduce another consumer
   of conversation state, decide whether `blocks` remains a validated display projection or is
   derived from canonical fields, and define the conversation contract workers read. Reasoning
   retention/privacy can be documented and deferred separately if not needed for the first
   worker slice.
3. **Split #160 before implementation:**
   - Worker/session contracts and runtime (list/create/cancel, parent/lead binding, status,
     activity, budgets, scoped persistence, authorization, audit, stable errors, independent
     streaming state).
   - Third-column Workers UI (status-grouped roster, current task/duration/usage, Stop/retry,
     conversation switching, collapsed session island, hidden when unavailable).
   - Shared task board and background activity, including worker conversations in Workbench
     tabs if selected for the first slice.
   - Acceptance and regression coverage (single-window only, background persistence, cancel/
     failure/offline behavior, no fake controls when disabled).
4. **Browser (#163):** run a time-boxed ADR/spike for Tauri 2 WebView embedding versus sandboxed
   iframe, CSP/IPC isolation, and allowed-origin/navigation policy. Do not start implementation
   until the security boundary is accepted; keep it independent of the Workers PR sequence.
5. **MCP configuration (#149):** candidate small increment if quick consumer setup is more
   urgent than Workers; otherwise schedule after the Workers baseline.
6. **Parked:** M4 (#50), M5 (#51/#114), M6/M7, Windows (#113), notarization, #164 extension
   tabs, Voice room, first-class deliverables, compact/multi-window support.

## Business decisions to discuss

- **Worker model:** Should a lead/router session delegate automatically, or should the first
  release expose explicit user-created workers? What conversation/task boundaries and parent
  links are required?
- **Concurrency and limits:** Is the first slice sequential worker switching or concurrent
  background workers? What per-worker budgets, timeouts, and usage displays are needed?
- **Authority:** Should workers inherit the active permission mode and automatic signed evidence
  path, and how should worker actions/results be attributed in audit? No worker may exceed the
  existing policy/grant/credential boundary.
- **Browser priority:** Is embedded browsing needed before Workers for the target workflow, or
  can it follow once the isolation design is proven?
- **MCP setup:** Is hand-editing `mcp.json` an immediate usability blocker worth a quick #149
  increment before Workers?
- **Sync timing:** Confirm M4 stays out of scope until single-device collaboration is validated;
  if multi-device becomes the priority, revisit #213 and M4/M5 together.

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
  conversation/process data and the scoped #213 conversation contract decision.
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
- Conversation Rendering (#12) and low-risk cleanup (#212) are complete; agree the next business
  increment (recommend Workers #160, with #213 scoped first) before starting implementation.
- #163 Browser requires an accepted embedding/origin-isolation ADR/spike before implementation.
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
