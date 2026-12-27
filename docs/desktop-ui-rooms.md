# Desktop UI direction: B · Rooms (Chat first slice)

Maintained in English. Records the selected desktop UI direction, the scope shipped in the
first slice under #115, and the pieces deliberately left for later milestones.

## Decision

After comparing three directions (A · Stage, B · Rooms, C · Workbench), the selected direction
is **B · Rooms** (2026-12-24). The prior UI was a sidebar of memory/Skills forms beside a
linear activity timeline; it was hard to read, had no first-run setup or in-app approval, and
put internal mechanics ahead of the conversation. B keeps a calm, editorial workspace:

- Warm paper (`#f6f1e6`) and card (`#fffdf8`) surfaces, deep green (`#2f5a43`) for primary
  actions and approval accents, amber (`#9a5f1b`) for attention and errors.
- Serif headings with compact sans-serif body text; quiet hairlines instead of heavy panels.
- A room is a place for the work: **Chat** is the room that exists today. The top bar keeps the
  Rooms language (`Soma · Chat`) so a Voice room can join later without redesigning the shell.
- Work collected from the conversation lives in a right-hand **Results** shelf, not in a
  second navigation hierarchy. Results are real tool outcomes from committed messages.
- Approval-gated L2 requests read as an editorial note inside the thread: what runs,
  where, with what data, and for how long; the OS presence check is the final gate in **Read
  Only** and **Workspace Write**. User-initiated model sends are sent directly, and **Full
  Access** skips approval prompts. The top bar offers exactly the Read Only / Workspace Write
  / Full Access permission modes.
- First run is one calm split card (green aside, form) rather than an empty chat with hidden
  configuration.

The UI remains static HTML/CSS/JS under `ui/` (`src-tauri/tauri.conf.json` points
`frontendDist` at `../ui`) with no Node build step. The CSP allows only self-hosted scripts
and styles (`style-src` also allows inline styles for script-driven presentation).

## Scope shipped in the Chat first slice (#115 and follow-ups)

### Chat room

- Empty state with the product promise and composer; thread restores from `history`.
- User bubbles, assistant text, and one clickable line per tool call (outcome icon, summary,
  tool name). Clicking a line or a Results item opens a result preview.
- Assistant text streams into a transient draft with a caret through `model-stream` events;
  the draft is display-only and the committed turn replaces it. A new model round clears the
  previous round's draft, while tool results still appear only in the committed turn.
- Sending is explicit: Enter/submit sends, the composer is disabled while a turn or approval is
  active, and only one turn can be started from the UI at a time.
- While a turn runs, a working row offers **Stop**. Clicking it disables the control and changes
  it to "Stopping…", suppresses further `model-stream` deltas, and cancels the active turn; if the
  turn has not yet installed its cancellation handle the UI retries briefly. Cancellation leaves a
  "Stopped. Nothing was sent." note with per-turn trajectory stats (`Rounds`,
  `Tool calls`, and elapsed `Time`), or marks an open approval card as stopped; the committed user
  message stays in place. The backend's request-id-scoped active-turn guard clears on return or
  drop, and dropping the provider future releases an in-flight streaming request.
- Provider, credential, policy, and other turn failures render an inline error card with the
  catalog message, a retry hint, and **Retry**. Retry uses `retry_turn`; the user message is not
  sent twice.
- A turn that ends `timed_out` or `interrupted` gets an error card with Retry; an empty or
  missing failure message falls back to the catalog generic error.

### First-run model setup

- `bootstrap.provider.mode == "unconfigured"` opens the split setup card instead of the app.
- Fields: provider (`deepseek`), HTTPS endpoint, model, and API key. The key is sent only over
  IPC; it is stored in `credentials.json` (0600 permissions on Unix) and never written to
  `provider.json`, chat, Results, or logs. Non-secret fields are written atomically
  to `provider.json` after the new host is assembled. Soma no longer uses the OS keychain.
- **Connect & continue** calls `configure_provider`. Empty key shows the catalog key hint;
  invalid endpoint/model/setup failures keep the user on the card with `ui.setup.error_connect`.
- **Use local echo provider** calls `use_development_provider`. It is runtime-only, is marked
  `development only` in the card and top bar, and does not overwrite saved configuration.
- Startup precedence stays: `SOMA_MODEL_ENDPOINT` environment first, then `provider.json`, then
  unconfigured setup. Environment without a usable key falls back to the development echo
  provider (status `development`); a saved configuration whose credential is missing from
  `credentials.json` falls back to the unconfigured setup. Legacy Keychain credentials are not
  imported; the user re-enters the API key. Existing environment-based workflows keep working.
- Changing the provider replaces the desktop runtime only when no turn is active.

### Inline approval

This section applies to approval-gated L2 actions in **Read Only** and **Workspace Write**.
User-initiated model sends are auto-approved by the desktop and never show a card or OS prompt.
With **Full Access**, all policy-gated L2 actions skip the card and OS prompt. The permission
mode is persisted in `settings.json` and changing it revokes active approval sessions.

- The host's `TauriApprovalConfirmation` registers a one-shot request, emits
  `approval-requested`, and waits up to 300 seconds for the in-app decision. The request view
  is built from the same `PreparedAction` and `PolicyEvaluation` that will execute; it carries
  no action parameters or credentials.
- Card facts: action id, destination (HTTPS endpoint or "This device"), data scope, optional
  plugin identity and artifact digest, risk level, policy revision, and approval binding
  digest. The description comes from the catalog and uses the generic action/resource/
  destination copy.
- Choices: **Deny**, **Allow for 5 min**, **Allow once**.
  - Deny resolves the request immediately (no OS prompt) and the card becomes "Not run — you
    denied access" with **Try again**.
  - Allow once / Allow for 5 min resolve the in-app request, then run the existing platform
    presence check (macOS LocalAuthentication; non-macOS fails closed). The card shows
    "Confirm on your device…" while waiting.
  - Outcomes arrive through `approval-resolved`: `approved` (with decision `once`/`session`),
    `denied`, `device_failed`, or `expired`. Approved cards show "Allowed once" / "Allowed for
    5 minutes" once the turn completes; other outcomes show their receipt and Try again.
  - If the user stops a turn while the card is pending or waiting, the card becomes "Stopped.
    Nothing was sent." and the backend future is dropped; the pending entry cleans itself up.
- After a turn settles, approved/denied/stopped cards collapse to header + title + outcome so
  the transcript stays readable; pending cards keep the full facts and description.
- A session chip above the composer shows the active in-memory delegation with a live
  countdown and **Revoke** (`approval_session`, `revoke_approval_session`). It appears after the
  turn that created the delegation completes. Revocation clears the host's in-memory
  delegations; the next matching action prompts again.
- Session scope remains the host's existing key: action, destination, data scope, resource,
  plugin identity and artifact. The chip reports the latest expiry across active delegations
  and Revoke clears all of them; restart/expiry clears them as before. Signed evidence, grants,
  and audit records are unchanged.
- `SOMA_APPROVAL_MODE=session:<ttl>` keeps its host semantics: while that mode is active, the
  verifier delegates for the environment TTL, so "Allow once" in that mode still delegates for
  that TTL. The default `prompt` mode honors the per-card choice (Once, or a 5-minute Session).
  `auto` never emits an approval card and remains development-only.
- The wait timeout is enforced by the host (300 s). Expiry is reported as `expired`; the card
  has no visible countdown. The OS prompt remains the platform gate; its behaviour on locked
  or unavailable devices is fail-closed and its acceptance evidence is tracked in #24/#30/#36.

### Results shelf

- The top bar **Results** button opens a right-hand shelf. In-flow on wide windows (default
  1100 px window), overlay on narrow windows (≤980 px).
- The shelf lists real tool outcomes from this conversation's committed messages (tool name,
  outcome, catalog summary). A failed tool outcome uses the amber icon; otherwise green.
- Selecting a result opens a preview modal with kind, tool, call id, outcome, summary, and the
  raw structured body formatted when it is JSON. Bodies are the backend's existing bounded
  representation (truncated by `history_views`); no new payload is exposed to the UI.
- The shelf does not create or pretend to create slides, documents, or images. Those are
  deferred with the deliverables milestone below.

### Memory drawer

- The top bar **Memory** button opens a right-hand drawer. Only one of Results, Memory, Skills,
  and MCP is open at a time; the drawer is in-flow on wide windows and an overlay at ≤980 px,
  matching Results.
- **Search** calls `memory_search` with a non-empty query and renders matching items. **Save**
  calls `memory_capture`, prepends the new item when no search is active, and reports the catalog
  confirmation.
- **Inspect** calls `memory_inspect` and reveals the memory ID, source, and updated time inline.
  **Delete** requires a second **Confirm delete** click, then calls `memory_delete` and removes the
  item; a restart re-searches from the database.
- Memory content and tool fields are rendered as text, never HTML. The drawer is keyboard
  accessible and closes with Escape or its Close button.

### Skills drawer

- The top bar **Skills** button opens a right-hand drawer that lists the Skills discovered from
  the user and project roots. It is mutually exclusive with Results and Memory and uses the same
  in-flow/overlay behaviour.
- **Refresh** re-discovers both roots through `refresh_skills`; the same catalog snapshot is used
  by later model turns, so new or edited Skills are visible to the tool loop. **Inspect** calls
  `skill_content` and shows scope, version, digest, and the on-demand body; the host revalidates
  the source path, size, frontmatter, and digest before returning it, so a Skill changed after
  discovery reports "The Skill changed since it was discovered."
- Skill bodies are rendered as text, never HTML. The drawer closes with Escape or its Close
  button.

### MCP drawer

- The top bar **MCP** button opens a right-hand drawer over servers configured in `mcp.json`.
  It is mutually exclusive with Results, Memory, and Skills and follows the same
  in-flow/overlay behaviour. Servers are not connected automatically at launch.
- Each row shows the server id, connection state, and, when ready, the server name/version,
  transport, and advertised capabilities grouped by kind. **Connect**, **Disconnect**, **Retry**,
  **Disable**/**Enable**, and **Remove** call the MCP lifecycle commands; a disconnected or
  disabled server contributes no tools to the model catalog. Remove requires a second confirmation.
  Enable returns a disabled server to Configured and still needs an explicit Connect. The drawer
  closes with Escape or its Close button.
- Resources offer **Read**, prompts offer a JSON arguments field and **Get prompt**, remote Skills
  offer **Load skill** and then per-file **Read file**. While a read waits for authorization the
  composer and MCP controls are disabled and the normal inline L2 approval card appears in the
  thread (Full Access skips the card). Returned text, binary metadata, prompt messages, Skill
  instructions, and file text are rendered in the drawer with `textContent`; output is pruned
  when a capability disappears and cleared on connect/disconnect/reconnect.
- The config file is loaded by the desktop composition root and `mcp.invoke`/`mcp.read` policy
  rules for each configured server are appended at runtime build. Enable/disable and remove
  validate and atomically rewrite `mcp.json` before updating the running host. A configuration
  load failure is shown as a generic drawer error. Adding or editing server definitions, secrets,
  credential references, per-server environment, and event-driven refresh are not exposed in this
  slice.

### Deferred from the UI (explicitly not in this slice)

- **Voice room** (the default full-screen voice conversation in the vision): there is no
  ASR/TTS adapter, microphone capture/permission flow, or speech provider boundary in this
  slice. The Rooms visual language and top-bar room indicator remain ready for a Voice switch;
  no microphone button or fake voice affordance is shown.
- **Compact / separate window**: no multi-window Tauri management or compact mode is included.
- **Deliverables / artifacts**: no artifact model, generation, storage, preview, or export.
  The Results shelf only lists tool outcomes.
- **Router and worker sessions**: no orchestrator, workstream, or worker-session routing is
  included.
- **MCP server creation/editing and credentials** (#112), activity timeline, and additional
  locales remain follow-ups.

## IPC and event contract

New or extended Tauri commands:

| Command | Arguments | Result |
| --- | --- | --- |
| `bootstrap` | — | Existing fields plus `provider: { mode, provider_id, model_name, endpoint }` where `mode` is `configured`, `development`, or `unconfigured`, and `permission_mode` (`read_only`, `workspace_write`, or `full_access`). |
| `configure_provider` | `input: { endpoint, model_name, provider_id?, api_key }` | Fresh `Bootstrap`; validates input and stores the secret in the local credential file, non-secrets in `provider.json`, then replaces the runtime. |
| `use_development_provider` | — | Fresh `Bootstrap` with mode `development`; runtime-only. |
| `set_permission_mode` | `mode: "read_only" \| "workspace_write" \| "full_access"` | Persists **Permissions** mode, revokes approval sessions, and returns `Ok(())`; rejected while a turn is active. |
| `memory_search` | `query`, `limit?` | Matching agent-scoped `MemoryView` items, at most the requested limit. |
| `memory_capture` | `content` | New `MemoryView` with fact kind, user-authored source, and the desktop reference. |
| `memory_inspect` | `memoryId` | The inspected `MemoryView` (Tauri camelCase argument). |
| `memory_delete` | `memoryId` | `Ok(())`; removes the item from the agent-scoped store. |
| `list_skills` | — | Current `SkillView` list from the host catalog. |
| `refresh_skills` | — | Re-discovers both Skill roots and returns the updated `SkillView` list. |
| `skill_content` | `skillId`, `scope?` (`user` or `project`) | On-demand `SkillContentView` with metadata and body; source/digest validation errors use `skill_changed` or `skill_unavailable`. |
| `mcp_servers` | — | Configured MCP server views with id, state, and ready catalog origin/version/capabilities. |
| `mcp_config_error` | — | Whether startup validation disabled MCP for this runtime; the UI maps it to a generic message. |
| `mcp_connect` | `serverId` | Connects a configured server and returns the updated MCP server views; errors use `mcp_error`. |
| `mcp_disconnect` | `serverId` | Closes the server, clears its catalog, and returns the updated views. |
| `mcp_reconnect` | `serverId` | Re-establishes and rediscovers a failed or needs-auth server. |
| `mcp_enable` | `serverId` | Persists `enabled: true`, moves the host to Configured, and returns the updated views. |
| `mcp_disable` | `serverId` | Persists `enabled: false`, closes the connection, clears tools, and returns the updated views. |
| `mcp_remove` | `serverId` | Removes the server from `mcp.json` and the running host, then returns the updated views. |
| `mcp_read_resource` | `serverId`, `uri` | Reads an advertised resource through host `mcp.read`; returns bounded text items or binary metadata. |
| `mcp_get_prompt` | `serverId`, `name`, `arguments?` | Gets an advertised prompt through host `mcp.read`; arguments must be a JSON object. |
| `mcp_load_remote_skill` | `serverId`, `name` | Loads an advertised remote Skill and its instructions through host `mcp.read`. |
| `mcp_read_remote_skill_file` | `serverId`, `name`, `path` | Reads a manifest-listed remote Skill file through host `mcp.read`; unlisted paths fail closed. |
| `respond_approval` | `request_id`, `decision: "deny" \| "once" \| "session"` | `Ok(())`; unknown/late requests fail with `approval_expired`. |
| `approval_session` | — | RFC 3339 expiry of the latest active in-memory delegation, or `null`. |
| `revoke_approval_session` | — | Clears the host's in-memory delegations. |

Events:

- `approval-requested` payload: `{ request_id, action_id, destination: { kind: "https"|"local", endpoint? }, data_scope: "public"|"agent_private"|"sensitive", resource, plugin?: { identity, artifact_sha256 }, risk?: "l1"|"l2"|"l3", policy_revision?: number, binding_sha256 }`.
- `approval-resolved` payload: `{ request_id, outcome: "approved"|"denied"|"device_failed"|"expired", decision?: "once"|"session" }`.

The UI registers both listeners before calling `bootstrap`. The Tauri capability grants
`core:default` and `core:event:default`; no shell, filesystem, dialog, or network plugin is
installed.

## Presentation rules

- Every application-authored string is a catalog key rendered through `bootstrap.messages` or
  the `translate` command; dynamic sentences use named arguments
  (`ui.approval.risk`, `ui.approval.generic_desc`, `ui.approval.details`,
  `ui.approval.binding`, `ui.provider.configured`). Action ids, tool names, endpoints,
  resources, and digests are structured values, not catalog text.
- Model output, tool bodies, user text, and structured facts are inserted with `textContent`
  (or DOM text nodes); only fixed icon markup is assigned as HTML. No inline script is used.
- Accessibility: labelled composer, send, Stop, Results toggle/drawer, Memory/Skills/MCP drawers,
  preview dialog, and setup dialog; focus moves to the first approval action when a card appears
  and back to the preview trigger when it closes; `Escape` closes preview then the active
  drawer; status regions announce provider and error states; reduced-motion disables animations.
- Keyboard: Enter in the composer submits; form controls are reachable in order; approval
  buttons are plain buttons; the preview closes with its button, backdrop, or `Escape`.
- Layout: designed for the default 1100×760 window and verified in a browser mock at
  1100×760 and 1440×900; the Results shelf becomes an overlay at ≤980 px and the setup card
  stacks at ≤900 px. Minimum window remains 880×600.

## Verification and evidence

- `cargo fmt --all -- --check`, `cargo clippy --workspace --locked -- -D warnings`,
  `cargo test --workspace --locked` pass with the catalog additions.
- `cargo check --manifest-path src-tauri/Cargo.toml --locked` and
  `cargo test --manifest-path src-tauri/Cargo.toml --lib` pass (including the approval router,
  bridge view/coordinator/timeout cleanup, provider validation, the persisted permission mode,
  the local credential/signer files, the bootstrap UI-key catalog guard, MCP configuration/policy
  validation, and MCP capability-read view mapping).
- A process-only browser mock of the Tauri commands/events (not committed; kept under the
  ignored `.oil-ui/` workspace) was screenshotted at 1440×900 and 1100×760 for: first-run
  setup and validation, empty state, approval card, waiting for device confirmation, allowed
  answer, denied receipt + Try again, offline error + retry, Stop, session chip + reuse +
  revoke, echo provider, Results shelf, and result preview. No console errors or horizontal
  overflow were reported.
- A temporary process-only browser mock for the turn-stop path exercised **Stop** during
  `model-stream` deltas, an initial `cancel_turn` miss followed by a successful retry, suppression
  of further deltas, the stopped note with `Rounds`/`Tool calls`/`Time`, and composer re-enable.
  The agent-loop tests also cancel a blocking streaming provider and assert its future is dropped
  and its stats recorded.
- A real windowed Stop probe on the signed app streamed a live provider reply, pressed Stop, and
  showed the stopped note with `Rounds`/`Tool calls`/`Time` and a re-enabled composer; no reply
  was committed. It also caught and fixed bootstrap rendering of placeholder-bearing catalog keys
  (`ui.turn.stats.missing_argument`, also affecting `ui.mcp.binary_item`). See
  [desktop acceptance](desktop-acceptance.md).
- A temporary process-only browser mock for the MCP drawer exercised resource text and binary
  display, prompt JSON argument validation and message rendering, remote Skill and listed-file
  rendering, the inline `mcp.read` approval card outside a turn, allow/deny outcomes, disabled
  controls while waiting, error display without a stale turn-retry action, the generic MCP
  configuration-load error, and disable/enable plus two-step remove. A real windowed
  capability-read probe is recorded in [desktop acceptance](desktop-acceptance.md) (allow once,
  deny, and device-confirmation failure for a resource read); enable/disable/remove and the
  configuration-load error were also exercised on a later signed build. Prompt and Skill/file
  read paths remain mock/unit-test verified.
- Not yet verified on the real windowed host: D2/E2 session delegation and expiry/revoke,
  locked-device behavior, notarization, and the remaining platform acceptance rows. Those remain
  in `docs/desktop-acceptance.md` and #24/#30/#36.

## Related

- [Desktop shell](desktop-shell.md)
- [Desktop approval experience](desktop-approval-ux.md)
- [Desktop acceptance runbook](desktop-acceptance.md)
- [Milestone alignment](milestone-alignment.md)
- [Desktop MVP scope](desktop-mvp.md)
- [Data localization and redaction (follow-up)](backlog/data-localization-and-redaction.md)
