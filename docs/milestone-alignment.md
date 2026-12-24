# Milestone and business-requirement alignment

- Aligned: 2026-12-24 against `main` at `6da1435` (PRs #109 is still open, pending macOS CI).
- Scope: align the milestone roadmap, open issues and implemented evidence with the business goal of
  the desktop MVP, and keep the next steps on a single converging critical path.
- Sources: [development roadmap](development-roadmap.md), [desktop MVP scope](desktop-mvp.md),
  [M1 acceptance](m1-acceptance.md), [M3 acceptance](m3-acceptance.md), GitHub milestones and issues.

## Business goal (north star)

The first release is a local-first desktop Agent for **macOS 14+ Apple silicon and Windows 11 x64**
(`docs/desktop-mvp.md`): conversations with a configured model provider, scoped local memory,
first-class Skills loaded on demand, and controlled Wasm/MCP tool calls through one host
authorization path. **M0 through M3 form the desktop MVP**; M4+ is out of scope until M3 exit
criteria are met.

## Milestone status

| Milestone | Business outcome | Implementation state | Open issues / evidence | Exit decision |
| --- | --- | --- | --- | --- |
| M0 Foundations | Workspace contracts, CI baseline, English-first maintenance, architecture | Complete | 9/9 closed | Complete |
| M1 Security kernel | One policy/approval/grant/credential/audit path, verified on platforms | Code and contract tests complete; platform approval evidence pending | #24 (approval on both launch platforms), #30 (M1 acceptance matrix); evidence in `docs/m1-acceptance.md`; decision in `docs/desktop-approval-decision.md` | Keep open until #24/#30 platform rows are recorded. M1 harness uses ad-hoc/local signing; production signing is M2 |
| M2 Local desktop agent | Interactive desktop workflow: conversation, memory, Skills, provider, English UI, packaging | Runtime, host composition, Tauri commands and headless tests landed; desktop UI assets, Windows build/CI, packaging and manual runbook missing | #36 (packaging/manual acceptance), #113 (Windows x64 build/CI), #115 (desktop UI shell/catalog/timeline/approval panel) | Keep open until UI, packaging, Windows and manual runbook evidence exist |
| M3 Controlled tools | Wasm/MCP tools, sources and approvals through the shared gateway, recovery of unknown outcomes | Contract/host implementation landed (#98–#108, #109 pending): MCP lifecycle/transports/tools/resources/prompts/remote Skills, shared gateway, audit references, fail-closed tests, restart/dispatch recovery tests | #40 (close after #109), #41 (cross-layer acceptance), #112 (MCP configuration/status/capability IPC/UI), #113/#115 (desktop build/UI) | Keep open until #40 closes and #41 acceptance evidence exists |
| M4 Identity & sync | Device pairing, E2E CRDT sync | Not started | #50 | Start only after #41 |
| M5 Resilience & edge | Execution ownership, checkpoint handoff, headless/edge clients | Not started; headless CLI captured as deferred | #51, #114 (ADR-0001 revisit) | Start only after #50; #114 not on the MVP path |
| M6 Plugin ecosystem | Provenance, review, updates, revocation | Deferred; no concrete issues | — | Revisit after desktop MVP |
| M7 Distributed compute | Compute routing, budgets, settlement | Deferred; no concrete issues | — | Revisit after M5/M6 |

## Requirement-to-issue map

| Desktop MVP requirement (`desktop-mvp.md`) | Issues | State |
| --- | --- | --- |
| M1: exact-action policy, approval, grants, credentials out of UI/logs/audit | #27–#30 (closed code work), #24/#30 evidence | Code verified by tests; platform evidence pending |
| M2: configure provider, conversation persists/restores, provider unavailable keeps input for retry | #36, #115 | Host/loop/headless tests exist; interactive desktop surface missing |
| M2: confirmed memory retained, scoped, inspect/delete, cross-agent isolation | #36, #115 | Host/infra tests exist; UI inspect/delete missing |
| M2: Skill summaries, on-demand `load_skill`, path containment, unrelated task does not load body | #36, #115 | Host/app tests exist; UI/Timeline missing; remote MCP Skills are source-labelled content (host API, not a model tool) |
| M2: built-in tool loop, unknown/malformed/over-budget fail closed, cancellation bounded | #36, #41 | Test-verified (app/host/infra) |
| M2: English catalog, locale fallback, localized errors/accessibility | #115, #36 | Catalog/`translate` command exist; UI consumes them only once #115 lands |
| M3: low-risk external tool + approval-gated change, rejection, changed destination, single-use grant, timeline | #41, #115 | Wasm/MCP/approval paths test-verified; timeline/approval UI missing (#115) |
| M3: explicitly configured MCP server, model tool call, catalog change/disconnect, remote Skill stays content | #40, #41, #112 | MCP lifecycle/tools/sources test-verified; desktop configuration/status IPC/UI missing (#112); #40 awaits #109 |
| M3: platform checks on signed desktop hosts (macOS Apple silicon, Windows x64) | #24, #30, #36, #113, #41 | Pending; Windows CI/approval adapter missing (#113) |

## Critical path (ordered, single focus)

1. **Merge #109 → close #40.** PR #109 carries the `mcp_capability` audit reference and reconnect
   re-approval test; it is rebased and locally green, blocked only by the macOS runner queue.
2. **M1 platform evidence (#24/#30).** Run the locally signed M1 harness on macOS 14+ Apple silicon
   and Windows 11 x64; record evidence, cancellation, locked-device behavior, and the decision
   addendum. Production Developer ID/notarization/Authenticode belongs to M2 packaging.
3. **Desktop UI and MCP surface (#115, #112).** Build `src-tauri/ui` (conversation, memory/Skills,
   timeline, approval panel, catalog-backed English) and MCP configuration/status/capability IPC/UI
   over the existing host methods. These are the largest missing M2/M3 items.
4. **Windows build/CI (#113) and packaging (#36).** Add the Windows x64 job, produce installable
   builds, then execute and record `docs/desktop-acceptance.md` on both platforms.
5. **Close #41 (M3 acceptance) and the M1/M2/M3 milestones**, then start M4 (#50) and M5 (#51).
   Do not start M4/M5, M6/M7, real OAuth connectors, or the headless CLI (#114) before #41.

## Deferred / non-goals for the desktop MVP

- M4+ (pairing/CRDT sync, handoff/edge), M6 plugin distribution, M7 distributed compute: no work
  before #41.
- Headless CLI / local daemon (#114, M5): the host library is already headless-testable; no CLI,
  daemon or listening socket ships with the desktop MVP. Pulling it forward requires a new ADR
  under ADR-0001's revisit rule.
- OAuth connector flows and connector marketplace: current MCP authentication is an explicit
  credential reference (platform keyring + bearer header, 401/403 → `needs_auth`); OAuth is not
  part of M3 acceptance.
- Remote MCP Skills as an executable tool: they remain source-labelled content read through
  `mcp.read`; they do not gain tool authority or enter `ToolRegistry`.

## Open decisions / user actions

- Run and record the manual acceptance sequence (`docs/desktop-acceptance.md`); it requires the
  desktop UI (#115) and a configured provider.
- Provide access to a Windows 11 x64 environment/runner for #113/#24 evidence.
- Confirm when to pull the headless CLI (#114) forward; default is after the desktop MVP.
- Real third-party MCP server validation for #41 (current MCP tests use scripted transports and a
  fake HTTP client) — choose a server/test endpoint when running the M3 acceptance sequence.

## Verification

- Code gate: `cargo fmt --all -- --check`, `cargo clippy --workspace --locked -- -D warnings`,
  `cargo test --workspace --locked`, `src-tauri` locked check/tests.
- CI required checks: Rust stable, Rust minimum, Tauri desktop (macOS); Windows job pending #113.
- Evidence docs: `docs/m1-acceptance.md`, `docs/m3-acceptance.md`, `docs/desktop-acceptance.md`;
  this page records the mapping and ordering only.
