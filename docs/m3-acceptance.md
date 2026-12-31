# M3 controlled tool-calling and MCP workflow acceptance

Maintained in English. Tracks issue #41 (closed 2026-12-27). **M3 is complete for the local macOS
MVP.** Post-MVP follow-ups are recorded separately below.

## Supported scope

- Bounded model/tool loop with `memory_search`, `load_skill`, sandboxed Wasm tools, outbound
  Wasm network tools, and MCP tools (`mcp/<server>/<tool>`) through one shared
  `EffectGuard::authorize` guarded-effect path (policy, L2 approval, single-use grants, decision/approval/grant/outcome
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
| M1 policy and grant implementations are the exact paths used | Host `PolicyAuthorizer` and `guard::EffectGuard` shared by model transport, tool calls, `mcp.read`, terminals, and user hooks; `PolicyDecision`/grant store from `agent-core`/`agent-infra` (no parallel authorization path). |
| Desktop real-model MCP invocation and automatic approval | `docs/desktop-acceptance.md`: a configured desktop `mcp.json` stdio server connected through the MCP drawer, the real provider invoked `mcp/echo/echo`, and MCP reads execute with automatic app-signed approval evidence and no approval card. Earlier interactive-approval/deny evidence is historical after the 2026-12-27 removal. |
| Local macOS MVP coverage | **Complete**: signed macOS 14+ Apple silicon app and DMG; desktop acceptance recorded A0–A8, B1/B2, C1/C2, E1, streaming, MCP tool invocation, MCP read/prompt/remote-Skill, Stop/trajectory-stats, and MCP lifecycle/config-error checks. Windows x64, notarization, and MCP connection editing are post-MVP and not required for #41. |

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
results are recorded there).

## Post-MVP follow-ups

1. Windows x64 build/CI and local acceptance (#113); Windows work is not required for the local
   macOS MVP.
2. Optional MCP connection configuration UI and credential references (#149). The local MVP reads
   `mcp.json`, and the drawer can show state/catalog, connect/disconnect, enable/disable, remove,
   and read resources, prompts, remote Skills, and listed Skill files. Editing connection entries
   and credential references are not implemented.
3. Desktop Wasm tools are supported by the host contracts/tests but no configured Wasm tool is
   loaded by the local desktop app; adding a product Wasm plugin path is optional post-MVP work.
4. A real third-party MCP server has not been exercised; the MVP used a configured local stdio
   echo server with the real provider. Additional MCP validation is post-MVP.
5. Activity timeline, Voice, deliverables, router/worker sessions, compact window, and additional
   locales remain recorded follow-ups in [desktop UI direction](desktop-ui-rooms.md).

Contract-level M3 implementation is covered by the test suites above; #41 is closed for the
local macOS MVP. Delivery order and non-goals are tracked in [milestone alignment](milestone-alignment.md).
