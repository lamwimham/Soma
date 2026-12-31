# MCP connection lifecycle and capability catalog

Maintained in English. Implements the #38 slice in `crates/infra/src/mcp.rs`.

## Configuration

Each MCP server is configured explicitly (never as a plugin manifest):

- `McpServerId` — stable validated identity (`[A-Za-z0-9._-]`, 1–48 chars) used as the catalog
  namespace; duplicate or invalid identities are rejected before any connection exists.
- `McpTransportConfig` — `Http { endpoint }` or `Stdio { program, args, env }`.
- optional `credential: CredentialReference` — secret resolved at connect time from the platform
  secret store; for HTTP the credential scope destination must equal the endpoint.
- `connect_timeout` and `request_timeout` (non-zero), `enabled`.

## Lifecycle states

`configured → connecting → ready | needs_auth | failed`; `disabled` is terminal until enabled.
The manager owns every transition and exposes `state`, `catalog`, `server_catalog`, `take_events`
(`state_changed`, `catalog_updated`, `catalog_cleared`, `server_removed`).

- **connect** resolves the credential (missing/unavailable → `needs_auth` without calling the
  factory), opens the transport, performs the `initialize` handshake and
  `notifications/initialized`, then discovers capabilities. Unauthorized → `needs_auth`; timeouts,
  malformed protocol payloads and other failures → `failed`, and any previous catalog is cleared.
- **disconnect / disable / credential change / shutdown** close the transport and clear catalogs;
  connections whose credential changed return to `configured` so the next connect resolves the new
  secret.
- **remove** closes the transport, drops state/catalog and emits `server_removed`.
- **reconnect** drops the old transport and catalog, re-resolves the credential and rediscovers,
  so removed tools disappear from the catalog.
- Capability discovery covers `tools/list` (with `inputSchema`), and optional `resources/list`,
  `prompts/list` and `skills/list` when advertised. Duplicate or malformed entries fail the
  connection; pagination is bounded to 10 pages. Catalogs record server name, server version,
  transport kind and the per-capability server origin.

Credentials are resolved inside `McpManager` and handed only to `McpTransportFactory::open`; they
never appear in states, catalogs, events or error messages. `McpTransport` is the adapter port for
HTTP and stdio clients; `McpTransportFactory` builds them per configuration.

## Transports

`crates/infra/src/mcp_transport.rs` provides the concrete adapters:

- **Streamable HTTP** (`HttpMcpTransport`, `ReqwestMcpHttpClient`): POST JSON-RPC with
  `Accept: application/json, text/event-stream`, JSON or SSE replies, `Mcp-Session-Id` reuse,
  bearer credential in the `Authorization` header only, redirects disabled, 401/403 mapped to
  `unauthorized` (needs_auth), 5xx/transport errors mapped to unavailable.
- **stdio** (`StdioMcpTransport`): newline-delimited JSON-RPC over a spawned child process (or
  injected reader/writer), bounded line length, server notifications skipped, server-initiated
  requests rejected, EOF/disconnect mapped to `disconnected`; an optional credential is passed
  only through the child environment (`SOMA_MCP_CREDENTIAL`).
- `InfraMcpTransportFactory` builds either adapter from `McpServerConfig`; HTTP tests inject a fake
  `McpHttpClient`, stdio tests use in-memory duplex streams (spawn failure covered separately).

## Host exposure

`HostConfig.mcp` (`McpSetup`) carries configured servers plus optional transport factory and
secret store; `open` registers the servers without connecting (Configured/Disabled). The host
exposes `mcp_state`, `mcp_catalogs`, `mcp_take_events` (sync) and `mcp_connect`, `mcp_disconnect`,
`mcp_reconnect`, `mcp_disable`, `mcp_enable`, `mcp_remove`, `mcp_credential_changed`, `mcp_shutdown`
(async); `McpError` maps to `HostError::Mcp`. The registry lock no longer crosses awaits, so
registration and catalog reads are synchronous while lifecycle operations remain async.

## Application view

Read-only MCP models (server id, connection state, capability, catalog, events) live in
`agent-core::mcp`; `agent-infra::mcp` re-exports them and keeps configuration, adapters and
connection management. `agent-app::mcp::AgentMcpContext` binds the configured servers to the
current Agent (`agent_did`) and turns ready servers' catalogs into `ready_capabilities()`;
snapshots on non-ready servers are ignored so stale entries cannot leak into the Agent view.
`DesktopHost::mcp_context()` builds this view from the host's manager and configured Agent.

## Desktop configuration and status (2026-12-27 slice)

The desktop composition root reads `mcp.json` from the app-data directory
(`~/Library/Application Support/com.soma.agent/mcp.json` on macOS) whenever it builds a runtime.
A missing file means no configured servers. A malformed or unsafe entry disables MCP for that
launch with a stderr diagnostic rather than opening a partial server. Edits take effect on the
next runtime build (restart or provider reconfiguration).

```json
{
  "servers": [
    {
      "id": "echo",
      "enabled": true,
      "connect_timeout_ms": 15000,
      "request_timeout_ms": 30000,
      "transport": {
        "type": "stdio",
        "program": "/usr/bin/python3",
        "args": ["/path/to/echo-server.py"]
      }
    }
  ]
}
```

Supported transports are `stdio` (an absolute program plus args) and `http` (an HTTPS endpoint),
with bounded timeouts and at most 32 unique server ids. Per-server `env` and credential
references are not accepted yet; the file is configuration, not a credential store, and secrets
must not be placed in program arguments.

For every configured server the desktop appends `mcp.invoke` and `mcp.read` rules to the host
policy, scoped to resource `mcp/<server>` (and the HTTPS destination for HTTP). The shared policy,
automatic approval-evidence, grant, and audit path still evaluates each call; no approval card or
OS presence check is shown in any permission mode. Servers do not auto-connect.
The **MCP** drawer shows state plus catalog origin/version and capability kinds, offers Connect,
Disconnect, and Retry, and lets the user lazily read resources, prompts (with JSON arguments),
remote Skills, and listed Skill files. Each read calls the host `mcp.read` methods with the
current conversation scope and a fresh request id; the read uses automatic app-signed approval
evidence and the returned content is rendered as text in the drawer. Connect,
disconnect, and reconnect operations are disabled while a read is in flight, and refreshing the
list prunes output for capabilities that are no longer present. Connect/reconnect refreshes the
`mcp/<server>/<tool>` namespace in the model tool catalog; disconnect removes it.

The drawer also offers Disable/Enable and a two-step Remove. Disable closes any connection and
clears tools; Enable moves a disabled server to Configured, after which it still needs an
explicit Connect. Both changes, and removal, are persisted by validating and atomically rewriting
`mcp.json` (0600 temporary file plus rename) before updating the host runtime. New servers still
require a restart because policy rules are generated at runtime build.

If `mcp.json` failed validation when the runtime was built, the drawer displays a generic load
error and the detailed diagnostic goes to stderr; file contents are never echoed in the UI.

Post-MVP desktop follow-ups (#149): adding or editing MCP connection entries in the UI, credential
references and per-server environment, and event-driven catalog refresh.

## Tool calls (#39 slice)

`McpManager::call_tool(server, tool, arguments)` only runs against a `Ready` server and a tool in
its current catalog (unknown capability → fail closed). Arguments must be an object matching the
tool's `inputSchema` at the top level (`required`, property types, and `additionalProperties:
false` when declared); validation happens before any transport request, so rejected calls never
reach the server. `tools/call` is bounded by `request_timeout`. Results are normalized into
`McpToolOutput` (`content` of text, resource text, binary metadata without raw data, or an
unsupported marker; `is_error`; `truncated`) with a 32 KiB aggregate text limit and the
connection's configured credential replaced by `[redacted]`. Transport failures, timeouts and
malformed result envelopes close the connection, clear the catalog and move the server to
`failed`/`needs_auth`; the credential copy used for redaction is dropped on every close path.

## Tool naming and registry (#39b slice)

MCP tools enter the shared tool catalog under a server-scoped namespace `mcp/<server>/<tool>`
with policy resource `mcp/<server>`. Server and tool segments are normalized to lowercase ASCII
letters, digits, `_` and `-`; when rewriting or truncation is needed (or names exceed 64 bytes), a
stable hash of the original pair is appended so distinct MCP names cannot collide. The model-visible
description carries the server origin. `ToolRegistry` accepts up to three name segments and now
exposes `remove` for catalog sync on disconnect/removal.

The neutral name is not a safe Chat Completions function name: on 2026-12-27 the configured
DeepSeek endpoint returned HTTP 400 for `mcp/echo/echo` because function names must match
`^[a-zA-Z0-9_-]+$`. The Chat Completions adapter therefore emits a provider-safe alias for
non-conforming tool names (including MCP names and assistant tool-call history), keeps aliases
unique and bounded, and maps returned calls back to the neutral name before the loop or
conversation store sees them. A direct probe with the safe alias returned HTTP 200. The same
mapping is covered for whole-response and SSE paths by provider tests.

## Shared loop and gateway wiring (#39b)

`DesktopHost` keeps the tool registry behind a mutex and takes a snapshot for each turn. After every
MCP lifecycle change (`connect`, `reconnect`, `disconnect`, `disable`, `enable`, `remove`,
credential change, shutdown) it rebuilds the MCP portion of the catalog from `McpManager::statuses()`:
each ready server's tools register as `mcp/<server>/<tool>` with action `mcp.invoke`, resource
`mcp/<server>`, `SideEffecting` effect and an `McpToolExecutor` that calls
`McpManager::call_tool`. Removing/disconnecting a server unregisters its tools, so later model calls
fail closed as `unknown_tool` before authorization or any server call.

`PolicyAuthorizer` resolves each tool's destination from the host's registration map (HTTP endpoint
or `Local` for stdio) instead of deriving it from Wasm plugin metadata; the existing shared
shared guarded-effect path (`guard::EffectGuard::authorize`) applies policy, L2 approval, single-use grant consumption, audit and dispatch
recording for MCP tools unchanged. Host tests cover a model-selected MCP call authorized through the
gateway (executed once, same call ID, redacted output, no credential sentinel in provider requests,
tool results, errors or audit), policy denial without any server call, and disconnect removing the
tool from the model catalog. MCP grants are consumed atomically during authorization, so no stale
MCP grant survives a catalog change; there is no retained MCP grant to revoke.

## Sourced resources, prompts and remote Skills (#40 slice)

Capabilities advertised by a ready server stay distinct from executable tools: `read_resource`
only accepts a URI present in the current catalog, calls `resources/read`, and returns bounded,
credential-redacted items (text, binary metadata, unsupported markers); `get_prompt` requires an
object argument map, calls `prompts/get`, and returns bounded, redacted text messages. Unknown or
unadvertised capabilities fail closed before any transport request; malformed replies, transport
failures and timeouts clear the server catalog and move it to failed/needs_auth. `AgentMcpContext`
exposes separate `resources()`, `prompts()` and `remote_skills()` views carrying server id, name and
version for UI/audit references; none of these paths change the tool inventory or permission policy.
Remote Skills are manifests advertised through the optional `skills/list` capability:
each manifest requires a name, version, hex digest and an optional list of listed files
(relative paths only; duplicates, absolute paths and `..` are rejected). `load_remote_skill` calls
`skills/get` on demand, verifies name/version/digest and the file list against the manifest, and
returns bounded, credential-redacted instructions; results are cached per server and dropped on
every disconnect, failure, credential change, reconnect or shutdown. `read_remote_skill_file`
accepts only paths listed in that server's current manifest (unlisted paths fail before any
transport request), verifies the returned path and digest when the manifest provides one, and
returns bounded, redacted text. Mismatched versions, digests or file sets fail closed and clear the
server catalog, so a changed source cannot retain old content or approvals. Tests cover on-demand
loading and caching, per-server isolation, unlisted paths, digest mismatch, and version changes
(`crates/infra/tests/mcp_skills.rs`).

## Host-authorized capability reads (#40)

`DesktopHost` exposes `mcp_read_resource`, `mcp_get_prompt`, `mcp_load_remote_skill` and
`mcp_read_remote_skill_file`. Each first checks the capability against the ready server's catalog
(unknown/unready → fail closed, unlisted Skill paths fail before authorization) and then builds an
`mcp.read` action with resource `mcp/<server>`, the same destination mapping as tools, and parameters
`{kind, name, arguments}`; it runs through the shared shared guarded-effect path (`guard::EffectGuard::authorize`) (policy, L2 approval,
single-use grant, decision/approval/grant audit). Denied or invalid requests never reach the MCP
transport. These reads are not tools: they never enter `ToolRegistry`, never change the model tool
inventory, and grant no authority. `AgentMcpContext` reference views carry server id/name/version
for UI references; redacted content and credentials never appear in audit records. Host tests cover
authorized reads with redaction, audit kinds, unchanged tool inventory, unknown/unlisted paths with
zero transport calls, and policy denial with zero server calls.

Authorized capability reads also append a `mcp_capability` audit event carrying server id,
server name, current server version, capability kind and name — never URLs, headers or content;
`mcp.read` policy/approval/grant events remain as before. Host tests assert that the audit trail
includes the origin/version and sentinel-free references, and that after reconnect/re-discovery a
second skill load requires fresh approval evidence (the earlier single-use approval is not reused).

## Not yet implemented

- The desktop MCP drawer can list, connect, disconnect, retry, enable/disable, remove, read
  advertised resources, prompts, remote Skills, and listed Skill files, and show a generic load
  error for malformed configuration, but it cannot add or edit connection entries or manage
  credential references. Those are post-MVP follow-ups in #149. M3 is complete for the local macOS
  MVP (#41 closed); see [desktop acceptance](desktop-acceptance.md) for the windowed probes.
