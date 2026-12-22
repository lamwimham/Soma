# Changelog

All notable changes are recorded here. Tags follow [versioning](docs/versioning.md).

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

## Unreleased — milestone verification

- M1 #24/#30: platform and signing evidence.
- M2 #36: macOS desktop acceptance runbook.
- M3 #38–#41: MCP lifecycle, tools/resources, and desktop workflow verification.
