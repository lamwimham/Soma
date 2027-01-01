# Desktop shell

The Tauri shell is the first local host for Soma. It owns the window, IPC, access-control
capability, and the static English UI under `ui/` (`tauri.conf.json` `frontendDist: "../ui"`);
it delegates application behavior to `agent-host`. The current UI is the DSH-aligned
single-window frame: conversation column plus right Workbench dock, with an in-window Control
Center; its scope, flows, and deferred pieces are recorded in
[desktop UI direction](desktop-ui-rooms.md).

## Request path

```text
ui (HTML/CSS/JS) -> Tauri IPC commands -> AppState -> SessionService -> DesktopHost -> AgentLoop
                                                        (agent-app)        -> PolicyAuthorizer -> audit + grants
                                                                           -> provider adapter
```

- `bootstrap` returns the agent DID, locale, catalog strings for the initial screen, discovered
  Skill metadata, the non-secret `provider` status (`configured`, `development`, or
  `unconfigured`), the current `permission_mode` (`read_only`, `workspace_write`, or
  `full_access`), and the canonical `workspace_root` path.
- `send_message` / `retry_turn` run one bounded turn and return the committed timeline, a
  stable error code when the turn fails, and trajectory stats (`model_rounds`, `tool_calls`,
  `duration_ms`) for completed or stopped turns. Every turn result also carries `hook_runs`
  (`point`, `name`, `source`, `duration_ms`, `outcome`, and `decision_code` when present); a
  fail-closed hook denial keeps the records collected up to the denial so the failed turn still
  shows its hook summary. Turn-starting commands (`send_message`, `retry_turn`,
  `submit_question_batch`, `answer_question`, `decline_question`) also accept an explicit
  `inbox` boolean: the UI sends `inbox: true` for an Inbox target and `inbox: false` together
  with the Project id otherwise, while callers omitting both keep the legacy behavior. The
  desktop forwards the resolved project as the host's `ConfirmedProject`. If the stored
  assignment no longer matches before admission, the host rejects with `workspace_changed` and
  the command returns that as an IPC error instead of a failed `TurnView`: history and the
  previous turn stay unchanged, no hook loads, and the UI restores the unsent message to the
  composer, clears busy state, and shows the error without a retry button. `cancel_turn` returns whether it signalled the
  active turn and cancels its token; the in-flight provider future is dropped. Active-turn state
  is owned by `agent-app` `SessionService` keyed by request id and cleared by a drop guard, so
  late cleanup cannot clear a newer turn and a dropped command future still releases the handle.
  Target parsing/project-inbox validation, retry eligibility and turn admission live in the same
  service; Tauri commands only map inputs, stream events, errors and `TurnView` DTOs. The service
  is held by `AppState` so runtime replacement for provider/workspace changes keeps the same
  active-turn guard. Command handlers are split by domain under `src-tauri/src/commands/` and
  share view conversion in `commands/views.rs`; project commands delegate status transitions,
  duplicate naming and default-project resolution to `agent-app::project::ProjectService`.
- `history` returns committed messages (with `message_id`) and their tool-call summaries/bodies
  for the current conversation; the UI renders the thread and the Artifacts shelf from it.
- `context_checkpoint` returns the latest compaction checkpoint metadata for the current scope
  (bounded summary, shadowed message range, model, prompt version, tokens, timestamp, checkpoint
  id) or stable `context_not_found` when none exists. The summary is read-only untrusted content
  and never grants permissions; see [context compaction](context-compaction.md).
- `terminal_open`, `terminal_read`, `terminal_input`, `terminal_resize`, and `terminal_close`
  implement Workbench interactive terminals: scoped PTY sessions rooted at the workspace folder,
  bounded output with cursor/truncation signals, workspace sandboxing in Workspace Write, policy
  and audit for open/input/close metadata, and process-group cleanup. Switching to a stricter
  permission mode closes terminals wider than the new mode, after which `terminal_read` /
  `terminal_input` return `terminal_not_found` and the tab shows its closed state; see
  [terminal sessions](terminal.md).
- `configure_provider` validates and stores first-run model configuration; see
  [Provider configuration](#provider-configuration). `use_development_provider` switches the
  current process to the local echo provider without overwriting saved configuration.
- `set_permission_mode` persists the **Permissions** choice (`read_only`, `workspace_write`, or
  `full_access`) in `settings.json`, then calls `DesktopHost::set_permission_mode`, which updates
  the shared mode handle and closes open terminals whose launch mode exceeds the new mode
  (process groups are killed and removal is audited). It is rejected while a turn is active. The
  app-bar selector reads the initial value from `bootstrap`. It does not manage approval sessions
  because the desktop has none.
- `memory_search`, `memory_scope_options`, `memory_capture`, `memory_inspect`, `memory_update`,
  `memory_delete`, `memory_candidates`, `memory_confirm`, and `memory_dismiss` back the Memory pane (search, save, inspect, edit, delete,
  and review model-proposed candidates before they become active). `list_skills`, `refresh_skills`, and `skill_content`
  back the **Skills** drawer (discovery, refresh, on-demand inspection). `mcp_servers`,
  `mcp_config_error`, `mcp_connect`, `mcp_disconnect`, `mcp_reconnect`, `mcp_enable`,
  `mcp_disable`, and `mcp_remove` back the **MCP** drawer, and `mcp_read_resource`,
  `mcp_get_prompt`, `mcp_load_remote_skill`, and `mcp_read_remote_skill_file` read advertised
  capabilities through host `mcp.read` over `mcp.json`-configured servers; their policy rules and
  current limitations are described in [MCP lifecycle](mcp-lifecycle.md). `dispatches` and
  `resolve_dispatch` remain available for
  later UI slices. Tool outcomes from the built-in loop (for example `memory_search`,
  `load_skill`, `run_script`, or an MCP tool) also appear in the thread and Artifacts shelf.
- `workspace_list` and `workspace_read` expose lazy read-only workspace browsing (bounded,
  symlink/escape rejecting, shared workspace errors, including `workspace_changed` when a running turn's pinned assignment drifts). `choose_workspace_folder` opens the native
  folder picker from Rust; `set_workspace_root` validates an existing absolute folder, rejects an
  active turn, persists `workspace_root` in `settings.json`, rebuilds the runtime with the current
  provider, and returns fresh bootstrap state. `open_workspace_file` and `open_workspace_file_with`
  open a resolved workspace regular file in the platform default application or a validated local
  `.app` bundle through `/usr/bin/open` with separate arguments and no shell; `list_open_with_applications`
  returns a bounded, sorted list of installed application bundles for the **Open With** dialog.
  All three are UI-only user-initiated commands, not model or plugin tools (see
  [desktop security](desktop-security.md)).
- `translate` renders a catalog key with named arguments for dynamic copy.

On macOS the main window enables `acceptFirstMouse` in `src-tauri/tauri.conf.json`. This
delivers the first click to the WebView when the window is inactive, so a project-switcher
button does not require a second click just to activate Soma. Because AppKit does not dispatch
a press while a window is still becoming key, the desktop host also installs a local
mouse-down monitor (`src-tauri/src/first_click.rs`) that activates the app and makes the
pointer window key before dispatch whenever the app is inactive or the pointer window is not yet
key.

## UI direction

The selected direction is a DSH-aligned single-window frame for Soma's single conversation:
the DSH first sidebar column is omitted, leaving the conversation column and the edge-anchored
right Workbench dock, with global management in the Control Center second screen. The visual
language uses DSH light tokens (white base, neutral ink, hairlines, blue accent, compact sans
typography). Voice, deliverables, router/worker sessions, a compact/separate window, Browser,
extension Workbench tabs, and MCP connection editing are deliberately out of this slice.
See [desktop UI direction](desktop-ui-rooms.md) for the shipped details and follow-up list.

## Rendering rules

The UI renders only catalog output and structured values. Tool outcome summaries are rendered
from catalog keys (memory match count, loaded Skill id, or a stable error code); the raw
structured result stays in the bounded conversation card or Activity detail. Error messages carry a stable code and a
translated message; action identities and structured facts stay locale-independent. Timestamps
are stored in UTC and rendered at the presentation boundary when shown. Model output, tool
bodies, and user text are inserted as text, never as HTML; fixed icon markup is the only HTML
source in the script.

## Provider configuration

The first-run card collects provider id (currently `deepseek`), HTTPS endpoint, model, and API
key. `configure_provider` validates the input, assembles the new host runtime, stores the key
through the M1 credential boundary in `credentials.json` in the app-data directory (0600
permissions on Unix), writes only non-secret fields atomically to `provider.json`, and replaces
the runtime when no turn is active. A key is never written to `provider.json`, chat, Artifacts,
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

## Automatic approval

The desktop issues app-signed approval evidence for every policy-gated L2 action through
`AutoApprover` in `src-tauri/src/approval.rs`. This includes user-initiated `model.invoke`,
external tools, MCP actions, and MCP capability reads. There is no approval card, no Allow/Deny
choice, no session chip, and no macOS LocalAuthentication or Windows Hello prompt. The app still
builds the same versioned challenge, verifies the binding, issues and consumes single-use grants,
checks the credential boundary, and writes the same audit records. `SOMA_APPROVAL_MODE`, the
approval UI commands (`respond_approval`, `approval_session`, `revoke_approval_session`), the
`approval-requested` / `approval-resolved` events, and the approval bridge module were removed.

**Read Only** refuses workspace file writes and scripts; **Workspace Write** (default) allows
workspace writes and runs workspace scripts under Seatbelt; **Full Access** runs scripts
directly. Permission modes no longer change approval behavior. `workspace.script` is an L2
action with automatic signed evidence. Policy denials, unavailable signers, invalid evidence, zero-use requests, and
failed grant consumption still fail closed.

Approval is not a data-privacy control. Data localization, minimization, and redaction remain a
follow-up topic in [data localization and redaction](backlog/data-localization-and-redaction.md).

### Known limitations

- Policy denial of a `model.invoke` request surfaces to the model transport as an
  authorization failure, which the host maps to `provider_unavailable`; model sends still produce
  no approval UI receipt. A finer error mapping remains a follow-up.
- Assistant text streams through `model-stream` events while a turn is active, but there are
  no streaming progress events for tool execution; the UI still shows a working row and then
  the committed turn. Each model round resets the transient text.
- MCP connection entries are added or edited only by editing `mcp.json` and restarting the
  runtime. The drawer can connect, disconnect, retry, read advertised resources, prompts, and
  remote Skills, enable/disable a server, and remove it; enable/disable and removal persist by
  rewriting `mcp.json`, but the drawer cannot add or edit connection entries or credentials, or
  refresh on server-pushed catalog changes. A malformed `mcp.json` is surfaced in the drawer as a
  generic load error. Per-server `env` and credential references are not supported. The explicit
  server setup still flows through the shared policy, automatic approval evidence, grant, and
  audit path.

## Related

- [Desktop UI direction: B · Rooms](desktop-ui-rooms.md)
- [Desktop security decisions](desktop-security.md)
- [Data localization and redaction (follow-up)](backlog/data-localization-and-redaction.md)
- [Desktop localization](desktop-localization.md)
- [M1 acceptance matrix](m1-acceptance.md)

## Acceptance

The windowed acceptance sequence and evidence table live in
[desktop acceptance runbook](desktop-acceptance.md).
