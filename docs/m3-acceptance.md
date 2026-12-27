# M3 controlled tool-calling and MCP workflow acceptance

Maintained in English. Tracks issue #41: cross-layer evidence for the M3 desktop MVP and the
remaining gaps before it can be declared complete.

## Supported scope

- Bounded model/tool loop with `memory_search`, `load_skill`, sandboxed Wasm tools, outbound
  Wasm network tools, and MCP tools (`mcp/<server>/<tool>`) through one shared
  `authorize_action` path (policy, L2 approval, single-use grants, decision/approval/grant/outcome
  audit, dispatch records).
- MCP configured server lifecycle: explicit config, state machine
  (`configured/connecting/ready/needs_auth/failed/disabled`), HTTP (JSON/SSE) and stdio transports,
  capability discovery, reconnect/credential change/removal/shutdown, bounded redacted tool calls.
- MCP sourced capabilities: resources and prompts (`mcp.read`), remote Skill manifests with
  on-demand loading, listed-path and digest validation, cache invalidation on reconnect/credential
  change, `mcp_capability` audit reference events carrying server origin/version without URLs,
  headers or content.
- Desktop approval for policy-gated L2 actions: `AutoApprover` in `src-tauri/src/approval.rs`
  issues and verifies app-key approval evidence automatically for model sends, external tools,
  and MCP calls/reads. There is no approval card, session delegation, or OS presence prompt.
  The app-bar **Permissions** mode controls workspace writes only: **Read Only** refuses them;
  **Workspace Write** (default) and the retained **Full Access** compatibility mode allow them.

## Acceptance evidence

| #41 criterion | Evidence |
| --- | --- |
| Allowed low-risk actions complete with correlated result and audit | `crates/host/tests/desktop_host.rs`: MCP tool through the shared gateway (`mcp_tool_runs_through_the_shared_gateway_and_redacts_credentials`), Wasm tool after approval, network tool after approval, provider proxy path; app loop suites under `crates/app/tests/`. |
| Denied / unapproved / changed-scope / stale / timed-out / malformed produce no unauthorized side effect and a recoverable outcome | `crates/host/tests/desktop_host.rs`: `mcp_tool_without_a_policy_rule_never_reaches_the_server`, `denied_network_tool_makes_no_request`, `disconnected_mcp_tools_are_removed_from_the_catalog`; `crates/infra/tests/mcp_tool_call.rs`: invalid arguments/unknown tool never call the server, timeout and disconnect fail closed, malformed output rejected; `crates/infra/tests/grant_store.rs`: exhausted/changed/revoked grants; `crates/app/tests/approval_contract.rs`: forged/cancelled/rejected approval evidence fails closed. |
| Repeated model and tool rounds are bounded; cancellation stops further dispatch | `crates/app/tests/headless_agent_loop.rs` and `crates/host/tests/desktop_host.rs` loop/dispatch suites; `crates/core/src/security` grant tests for single use. |
| Interrupted external call has an explicit unknown outcome on restart; unresolved requests await explicit resolution | `crates/host/tests/desktop_host.rs` restart/retry and dispatch tests; `crates/infra/tests/` attempt recovery suites; desktop IPC `dispatches` / `resolve_dispatch` (crates/host dispatches/resolve tests, src-tauri commands). |
| MCP catalog change / disconnect, source change, malformed server output, timeout, resource exhaustion, restart during a call | `crates/infra/tests/mcp_lifecycle.rs` (stale tools removed on reconnect, malformed catalogs, failure recovery), `mcp_tool_call.rs` (timeout/disconnect/malformed output), `mcp_skills.rs` (version/digest change clears cache and fails closed), `mcp_capabilities.rs` (unknown/unadvertised reads, oversized/malformed content), `crates/host/tests/desktop_host.rs` (disconnect removes tools, reconnect requires fresh approval), Wasm limit tests in `crates/infra/tests/`. |
| M1 policy and grant implementations are the exact paths used | Host `PolicyAuthorizer`/`authorize_action` shared by model transport, tool calls and `mcp.read`; `PolicyDecision`/grant store from `agent-core`/`agent-infra` (no parallel authorization path). |
| Desktop real-model MCP invocation and automatic approval | `docs/desktop-acceptance.md`: a configured desktop `mcp.json` stdio server connected through the MCP drawer, the real provider invoked `mcp/echo/echo`, and MCP reads execute with automatic app-signed approval evidence and no approval card. Earlier interactive-approval/deny evidence is historical after the 2026-12-27 removal. |
| Platform coverage before MVP completion | **Open**: signed desktop host evidence for macOS Apple silicon and Windows x64 is tracked by #24/#30/#36; desktop interactive approval and the Windows Hello adapter were removed on 2026-12-27. The B · Rooms Chat first slice under `ui/` covers conversation, first-run provider setup, automatic approval evidence, the three-mode **Permissions** selector, Results shelf, Memory, Skills, MCP drawers, and Stop/Retry. The windowed runbook (`docs/desktop-acceptance.md`) is partially executed: A0–A8, B1/B2, C1/C2, E1, streaming, the MCP stdio probe, a windowed Stop/trajectory-stats probe, and signed-build enable/disable/remove plus configuration-error checks are recorded; notarization, remaining platform evidence, and Windows remain open. |

## Local verification

```sh
cargo fmt --all -- --check
cargo check --workspace --locked
cargo clippy --workspace --locked -- -D warnings
cargo test --workspace --locked
CARGO_TARGET_DIR=/tmp/soma-tauri-target cargo check --manifest-path src-tauri/Cargo.toml --locked
CARGO_TARGET_DIR=/tmp/soma-tauri-target cargo test --manifest-path src-tauri/Cargo.toml --lib
```

Desktop manual sequence: `docs/desktop-acceptance.md` (run by the maintainer on the macOS host;
results must be recorded before the desktop MVP is declared complete).

## Remaining gaps

1. Platform evidence and distribution-ready desktop builds for macOS Apple silicon and
   Windows x64 (#24/#30/#36/#113). macOS has a local Developer ID-signed app with hardened
   runtime and the Wasm JIT entitlement; notarization/stapling and Windows x64 build/CI remain
   open. Desktop interactive approval/OS-presence evidence was removed on 2026-12-27.
2. Desktop UI: the B · Rooms Chat first slice (#115) now provides the conversation view,
   first-run provider setup, automatic approval evidence, the **Permissions** selector, Results
   shelf, Memory, Skills, and MCP drawers, and Stop/Retry over the real Tauri IPC. A separate
   activity timeline and the remaining MCP connection configuration and credential-reference UI
   (#112) remain open follow-ups, as do the remaining windowed acceptance evidence and the
   deferred Voice room, deliverables, router/worker sessions, compact window, and additional
   locales recorded in [desktop UI direction](desktop-ui-rooms.md).
3. MCP configuration/status/capability IPC/UI (#112): the desktop app now reads `mcp.json`,
   appends per-server `mcp.invoke` and `mcp.read` policy rules, and shows server state/catalog with
   Connect/Disconnect/Retry, Enable/Disable, and two-step Remove in the MCP drawer. The drawer
   can lazily read advertised resources, prompts (with JSON arguments), remote Skills, and listed
   Skill files through host `mcp.read`; windowed resource, prompt, remote-Skill, and Skill-file
   reads are recorded in [desktop acceptance](desktop-acceptance.md). The earlier interactive
   allow/deny probes are historical after the 2026-12-27 approval removal. Malformed configuration
   is surfaced as a generic drawer error,
   and enable/disable/remove persist by rewriting `mcp.json` before updating the runtime; these
   paths were exercised on the signed app. MCP connection configuration/editing, credential
   references and per-server environment, and event-driven refresh are not implemented.
   #40 is closed (#109 merged the `mcp_capability` audit reference and reconnect re-approval test).
4. macOS manual acceptance is partially recorded in `docs/desktop-acceptance.md`; a local stdio
   MCP echo server was exercised with the real provider in debug and signed builds for tool
   invocation, and a windowed automatic-approval probe recorded resource, prompt, remote-Skill,
   and listed-file reads. The earlier allow/deny and D3 device-confirmation probes are historical
   after the 2026-12-27 approval removal. A real third-party MCP server has not been exercised
   yet.

Contract-level M3 implementation is covered by the test suites above; #41 remains open until the
platform, desktop UI acceptance evidence and remaining MCP IPC gates are closed and the manual
runbook evidence is recorded.
Delivery order and non-goals are tracked in [milestone alignment](milestone-alignment.md).
