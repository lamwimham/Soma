# Desktop shell

The Tauri shell is the first local host for Soma. It owns the window, IPC, access-control
capability, and the static English UI under `ui/` (`tauri.conf.json` `frontendDist: "../ui"`);
it delegates application behavior to `agent-host`. The current UI is the **B · Rooms** Chat
first slice; its scope, flows, and deferred pieces are recorded in
[desktop UI direction](desktop-ui-rooms.md).

## Request path

```text
ui (HTML/CSS/JS) -> Tauri IPC commands -> AppState -> DesktopHost -> AgentLoop
                                                  -> PolicyAuthorizer -> audit + grants
                                                  -> provider adapter
```

- `bootstrap` returns the agent DID, locale, catalog strings for the initial screen, discovered
  Skill metadata, the non-secret `provider` status (`configured`, `development`, or
  `unconfigured`), and the current `permission_mode` (`read_only`, `workspace_write`, or
  `full_access`).
- `send_message` / `retry_turn` run one bounded turn and return the committed timeline, a
  stable error code when the turn fails, and trajectory stats (`model_rounds`, `tool_calls`,
  `duration_ms`) for completed or stopped turns. `cancel_turn` returns whether it signalled the
  active turn and cancels its token; a pending approval is dropped and fails closed. Active-turn
  state is keyed by request id and cleared by a drop guard, so late cleanup cannot clear a newer
  turn and a dropped command future still releases the handle.
- `history` returns committed messages and their tool-call summaries/bodies for the current
  conversation; the UI renders the thread and the Results shelf from it.
- `configure_provider` validates and stores first-run model configuration; see
  [Provider configuration](#provider-configuration). `use_development_provider` switches the
  current process to the local echo provider without overwriting saved configuration.
- `respond_approval`, `approval_session`, and `revoke_approval_session` connect the inline
  approval card and session chip to the host approval path; see [Approval](#approval).
- `set_permission_mode` persists the **Permissions** choice (`read_only`, `workspace_write`, or
  `full_access`) in `settings.json` and clears active approval sessions; it is rejected while a
  turn is active. The app-bar selector reads the initial value from `bootstrap`.
- `memory_search`, `memory_capture`, `memory_inspect`, and `memory_delete` back the **Memory**
  drawer (search, save, inspect, delete). `list_skills`, `refresh_skills`, and `skill_content`
  back the **Skills** drawer (discovery, refresh, on-demand inspection). `mcp_servers`,
  `mcp_config_error`, `mcp_connect`, `mcp_disconnect`, `mcp_reconnect`, `mcp_enable`,
  `mcp_disable`, and `mcp_remove` back the **MCP** drawer, and `mcp_read_resource`,
  `mcp_get_prompt`, `mcp_load_remote_skill`, and `mcp_read_remote_skill_file` read advertised
  capabilities through host `mcp.read` over `mcp.json`-configured servers; their policy rules and
  current limitations are described in [MCP lifecycle](mcp-lifecycle.md). `dispatches` and
  `resolve_dispatch` remain available for
  later UI slices. Tool outcomes from the built-in loop (for example `memory_search`,
  `load_skill`, or an MCP tool) also appear in the thread and Results shelf.
- `translate` renders a catalog key with named arguments for dynamic copy.

## UI direction

The selected direction is **B · Rooms**: a calm, conversation-first shell with warm paper
surfaces, serif headings, right-hand Results, Memory, Skills, and MCP drawers, editorial inline
approval cards, and a split first-run setup card. The Chat room is the only room in this slice;
the top bar keeps the Rooms language so a Voice room can be added later. Voice, deliverables,
router/worker sessions, a compact/separate window, and MCP credentials and server-creation/editing
UI are deliberately out of this slice. See
[desktop UI direction](desktop-ui-rooms.md) for the shipped details and follow-up list.

## Rendering rules

The UI renders only catalog output and structured values. Tool outcome summaries are rendered
from catalog keys (memory match count, loaded Skill id, or a stable error code); the raw
structured result stays in the result preview. Error messages carry a stable code and a
translated message; action identities and approval facts stay locale-independent. Timestamps
are stored in UTC and rendered at the presentation boundary when shown. Model output, tool
bodies, and user text are inserted as text, never as HTML; fixed icon markup is the only HTML
source in the script.

## Provider configuration

The first-run card collects provider id (currently `deepseek`), HTTPS endpoint, model, and API
key. `configure_provider` validates the input, assembles the new host runtime, stores the key
through the M1 credential boundary in `credentials.json` in the app-data directory (0600
permissions on Unix), writes only non-secret fields atomically to `provider.json`, and replaces
the runtime when no turn is active. A key is never written to `provider.json`, chat, Results,
logs, or audit. Soma does not use the OS keychain. The local echo provider is development-only,
does not write `provider.json`, and is marked as such in the UI.

Startup precedence:

1. `SOMA_MODEL_ENDPOINT` (with optional `SOMA_MODEL_NAME`, `SOMA_MODEL_PROVIDER`, and
   `SOMA_MODEL_API_KEY`) keeps the previous environment-driven workflow. If the endpoint is
   set but no usable key is available, the process uses the development echo provider and
   logs a warning; the UI status is `development`.
2. Otherwise a valid `provider.json` is loaded and its credential is read from
   `credentials.json`. If the local credential entry is missing, the host falls back to the
   development echo provider but reports `unconfigured`, so the UI opens first-run setup.
3. With neither source, the host is ready but reports `unconfigured`; the UI opens first-run
   setup and `send_message` refuses with `setup_required` until a provider is configured or
   the echo provider is explicitly chosen.

The catalog of credential scopes is reconstructed in memory at startup from the configured
provider and endpoint. A changed provider/endpoint derives a new local credential entry; the
old entry is not deleted automatically. Legacy OS keychain entries are not read or migrated;
an existing provider without a local credential requires the API key to be entered again.

## Approval

### Scope

`ApprovalRouter` in `src-tauri/src/approval.rs` dispatches approvals:

- `model.invoke` (a user-initiated model send) is auto-approved with app-key evidence: no
  inline card and no OS presence check, because the Send gesture is the consent. The policy,
  grant, credential boundary, and audit path are unchanged.
- All policy-gated L2 actions except `model.invoke` follow the app-bar **Permissions** selector
  modeled on DeepSeek Harness. **Read Only** and **Workspace Write** (default) use the interactive
  card and platform presence flow below; **Full Access** auto-approves them internally with
  app-key evidence, with no card or OS presence check. Changing the mode revokes active approval
  sessions. **Read Only** additionally refuses workspace file writes at execution and is
  documented in [desktop approval experience](desktop-approval-ux.md).

Approval is not a data-privacy control. Data localization, minimization, and redaction are a
follow-up topic in [data localization and redaction](backlog/data-localization-and-redaction.md).

### Inline card and events

`TauriApprovalConfirmation` wraps the platform presence check. For each approval-gated L2
request in Read Only or Workspace Write it:

1. registers a one-shot request in the in-process `ApprovalCoordinator` and emits
   `approval-requested` with facts from the same `PreparedAction` and `PolicyEvaluation`
   (action id, destination, data scope, resource, optional plugin identity/artifact digest,
   risk level, policy revision, binding digest; no parameters or credentials);
2. waits up to 300 seconds for `respond_approval` (`deny`, `once`, or `session`); a timeout
   emits `approval-resolved` `expired` and fails closed;
3. for Deny, emits `approval-resolved` `denied` and returns the choice without prompting the
   OS;
4. for Once/Session, runs the existing platform presence check (macOS LocalAuthentication;
   other targets fail closed), emits `approved` with the decision on success or `device_failed`
   on failure, and returns the corresponding choice.

Pending entries are owned by a guard that removes them when the approval future is dropped
(cancellation/timeout), so late UI responses are rejected. The UI disables the card's buttons
while resolving and shows the receipt from the event.

### Session delegation

The host's session semantics are unchanged: a session covers the same action, destination,
data scope, resource, plugin identity, and artifact for a bounded time; expiry or restart
clears it. The UI shows a chip with the latest expiry across active in-memory delegations and
offers **Revoke**, which clears all in-memory delegations. Signed evidence, grants, and audit
records remain; revocation only means the next matching action prompts again.

`SOMA_APPROVAL_MODE` selects platform approval behaviour for approval-gated L2 actions:

- `prompt` (default): every such L2 action asks the inline card and then the platform. `Deny`
  denies; `Once` runs once; `Session` delegates the exact scope for five minutes.
- `session:<seconds>` (1–86400): the first confirmation delegates the same scope for that
  window. In this mode the host chooses the TTL regardless of Once/Session, so the card's
  "Allow once" also delegates for the environment TTL; this is a development/acceptance mode
  and is documented rather than hidden.
- `auto`: development only; no approval card is shown and all L2 requests are auto-approved.
  Logged at startup and never a release default.

Model sends are always auto-approved by the desktop with app-key evidence, and the app-bar
**Permissions** mode can auto-approve other L2 actions in **Full Access**. All paths still
produce the same challenge, binding check, grant, and audit records; only the user-verification
step changes. The macOS adapter is compile-verified here; Touch ID behaviour, locked-device
handling, and the signed-host evidence still need the platform acceptance run (#24/#30/#36).
Non-macOS builds fail closed on interactive approval until a native adapter exists.

### Known limitations

- Policy denial of a `model.invoke` request surfaces to the model transport as an
  authorization failure, which the host maps to `provider_unavailable`; auto-approved model
  sends produce no approval receipt. A finer error mapping remains a follow-up.
- Assistant text streams through `model-stream` events while a turn is active, but there are
  no streaming progress events for tool execution; the UI still shows a working row and then
  the committed turn. Each model round resets the transient text. Approval waiting has no
  visible countdown.
- MCP server definitions are added or edited only by editing `mcp.json` and restarting the
  runtime. The drawer can connect, disconnect, retry, read advertised resources, prompts, and
  remote Skills, enable/disable a server, and remove it; enable/disable and removal persist by
  rewriting `mcp.json`, but the drawer cannot add or edit definitions or credentials, or refresh
  on server-pushed catalog changes. A malformed `mcp.json` is surfaced in the drawer as a generic
  load error. Per-server `env` and credential references are not supported.
  The explicit server setup still flows through the shared policy, approval, grant, and audit
  path.
- `SOMA_APPROVAL_MODE=auto` produces no approval events, so no card or session chip appears.

## Related

- [Desktop UI direction: B · Rooms](desktop-ui-rooms.md)
- [Desktop security decisions](desktop-security.md)
- [Desktop approval experience](desktop-approval-ux.md)
- [Desktop approval mechanism decision](desktop-approval-decision.md)
- [Data localization and redaction (follow-up)](backlog/data-localization-and-redaction.md)
- [Desktop localization](desktop-localization.md)
- [M1 acceptance matrix](m1-acceptance.md)

## Acceptance

The windowed acceptance sequence and evidence table live in
[desktop acceptance runbook](desktop-acceptance.md).
