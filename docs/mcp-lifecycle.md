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

## Not yet implemented

- Concrete HTTP (Streamable HTTP) and stdio transports (`McpTransport`/`McpTransportFactory`
  implementations) with their own contract tests.
- Application/host exposure of server status, tool registration (#39), and resource/prompt/Skill
  exposure (#40); grant invalidation on catalog removal is wired with #39.
