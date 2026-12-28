# Desktop UI direction: B · Rooms (Chat first slice)

Maintained in English. Records the selected desktop UI direction, the scope shipped in the
first slice under #115, and the pieces deliberately left for later milestones.

## Decision

After comparing three directions (A · Stage, B · Rooms, C · Workbench), the selected direction
is **B · Rooms** (2026-12-24). The prior UI was a sidebar of memory/Skills forms beside a
linear activity timeline; it was hard to read, had no first-run setup or in-app approval, and
put internal mechanics ahead of the conversation. B keeps a calm, editorial workspace:

- Warm paper (`#f6f1e6`) and card (`#fffdf8`) surfaces, deep green (`#2f5a43`) for primary
  actions and primary accents, amber (`#9a5f1b`) for attention and errors.
- Serif headings with compact sans-serif body text; quiet hairlines instead of heavy panels.
- A room is a place for the work: **Chat** is the room that exists today. The top bar keeps the
  Rooms language (`Soma · Chat`) so a Voice room can join later without redesigning the shell.
- Work collected from the conversation lives in a right-hand **Results** shelf, not in a
  second navigation hierarchy. Results are real tool outcomes from committed messages.
- Policy-gated L2 actions — user-initiated model sends, external tools, and MCP calls — run
  directly with automatic app-signed approval evidence after policy checks. The top bar offers
  the Read Only / Workspace Write / Full Access permission modes; only Read Only and the two
  write modes differ on workspace edits.
- First run is one calm split card (green aside, form) rather than an empty chat with hidden
  configuration.

The UI remains static HTML/CSS/JS under `ui/` (`src-tauri/tauri.conf.json` points
`frontendDist` at `../ui`) with no Node build step. The CSP allows only self-hosted scripts
and styles (`style-src` also allows inline styles for script-driven presentation).

## Desktop IA revision: Control Center and three-column workspace (P0)

The desktop shell now follows a conversation-first three-column information architecture so
consumer workflows stay on the conversation while global configuration moves out of the primary
surface:

- **Floating rail:** a slim 56px utility rail (collapsible to a bottom-left floating button,
  persisted in `soma.layout.v1`) toggles the Workbench and opens the Control Center. It is window
  chrome, not a content column; the future Workers entry is reserved and hidden.
- **Column 1 Conversation:** the existing chat room, streaming draft, Stop/Retry, errors, setup
  flow and permission hint. Topbar now keeps only brand, room and provider status; Memory,
  Skills, MCP, Results and Permissions buttons were removed from the primary surface.
- **Column 2 Workbench:** session-scoped artifacts only, starting with `Guide` and `Results`
  tabs. It pushes the conversation (keeping at least 480px at the default 1100px window), becomes
  an in-window overlay at ≤980px, and persists per-session state in `soma.dock.v1.<sessionId>`.
  Memory/Skills/MCP are intentionally absent here.
- **Control Center second screen:** an in-window full-workspace screen (`data-screen="control"`,
  back to chat, `Cmd/Ctrl+,`, Escape) with sections for Memory, Skills, Connections (MCP), Model
  (provider), Permissions & data, and Diagnostics. It reuses the existing IPC commands (`memory_*`,
  `skill*`, `mcp_*`, `configure_provider`, `set_permission_mode`, `mcp_config_error`) and keeps
  conversation/Workbench DOM state mounted while open.
- **Column 3 Workers:** reserved and width 0 until the multi-worker capability lands; no fake
  worker affordances are shown.
- **Modules:** the UI is static native ES modules (`ui/app.js`, `ui/shell.js`, `ui/dom.js`) with no
  Node build step; `ui/main.js` was renamed to `app.js`. Catalog keys were added for all new labels.

The original Chat slice below remains the record of the MVP scope that preceded this IA revision.

## Desktop IA P1: Workbench resource tabs

The Workbench now extends the P0 `Guide`/`Results` pair with read-only session resources:

- **Tabs:** `Guide`, `Files`, `Results`, `Activity`, and a dynamic `Preview` tab that appears after
  opening a file. Tabs persist per session in `soma.dock.v1.<sessionId>` (including the preview
  path); the Preview tab closes without leaving stale state.
- **Resource addresses:** `ui/workbench.js` owns the tab/resource registry. File links use
  `soma-resource://file/<encoded path>`, simple pages use `soma-resource://results|activity|guide`;
  conversation tool lines open/focus Results instead of a drawer, and Control Center addresses use
  `control://<section>` (error cards deep-link to Connections/Model where relevant).
- **Files tree:** `workspace_list` lists workspace directories lazily with directories first,
  relative paths and bounded entries; symlinks and path escapes are excluded. `workspace_read`
  returns bounded UTF-8 text (128 KiB cap) or binary metadata; both read-only commands use the
  configured workspace root, reject traversal/symlink escapes with stable workspace error codes,
  and never mutate files or bypass policy modes. No shell/network capability is added.
- **Preview:** shows the file path, bounded bytes and literal text (no HTML insertion); binary and
  oversized files show stable explanatory states.
- **Activity:** lists tool calls from committed history with outcome and time; selecting one keeps
  the existing result preview modal.
- **Control Center:** adds a section filter and error-card deep links; Memory/Skills/Connections
  behavior is unchanged.
- **Still open in #159:** richer per-result/file resource actions (for example opening a specific
  result resource) remain follow-ups; Terminal (#162), Browser (#163), and extension tabs (#164)
  require separate backend/security work.

### Workbench two-pane controls

The Workbench now keeps a per-session pane model (`soma.dock.v1.<sessionId>`: `panes`,
`activePane`, `ratio`, `previewPath`; legacy single-tab state migrates to one pane). Each pane
has its own tab strip; core tabs (`guide`, `files`, `results`, `activity`) always remain
available and `preview` is added dynamically. Splitting moves the active (or context-menu)
tab into a second horizontal pane of equal width (ratio clamped 20–80%); the divider drags to
resize; a tab's context menu can move it to the other pane, split, or close the preview tab.
Empty panes merge away. Two-pane layouts widen the Workbench column within conversation-width
limits and stack vertically in the narrow overlay. All panels stay mounted DOM nodes moved
between pane bodies, so file-tree expansion and preview content survive switching.

## Scope shipped in the Chat first slice (#115 and follow-ups)

### Chat room

- Empty state with the product promise and composer; thread restores from `history`.
- User bubbles, assistant text, and one clickable line per tool call (outcome icon, summary,
  tool name). Clicking a line or a Results item opens a result preview.
- Assistant text streams into a transient draft with a caret through `model-stream` events;
  the draft is display-only and the committed turn replaces it. A new model round clears the
  previous round's draft, while tool results still appear only in the committed turn.
- Sending is explicit: Enter/submit sends, the composer is disabled while a turn or MCP read is
  active, and only one turn can be started from the UI at a time.
- While a turn runs, a working row offers **Stop**. Clicking it disables the control and changes
  it to "Stopping…", suppresses further `model-stream` deltas, and cancels the active turn; if the
  turn has not yet installed its cancellation handle the UI retries briefly. Cancellation leaves a
  "Stopped. Nothing was sent." note with per-turn trajectory stats (`Rounds`,
  `Tool calls`, and elapsed `Time`); the committed user message stays in place. The backend's
  request-id-scoped active-turn guard clears on return or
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

### Automatic approval

The desktop no longer shows approval cards, session chips, or OS presence prompts. Every
policy-gated L2 action — user-initiated model sends, external tools, MCP calls, and MCP reads —
receives app-signed approval evidence automatically after policy checks. The host still verifies
the challenge and binding, consumes a single-use grant, checks the credential boundary, and
writes audit records. Read Only refuses workspace writes; Workspace Write and the retained Full
Access compatibility mode allow them; permission modes do not change approval behavior.

The MCP drawer's read buttons issue the same command calls as before; they receive the resource,
prompt, skill, or file content without a card. Denials and other failures still render as errors.
The approval UI commands/events, LocalAuthentication/Windows Hello coupling, and
`SOMA_APPROVAL_MODE` were removed.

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
  offer **Load skill** and then per-file **Read file**. While a read is in flight the composer
  and MCP controls are disabled; the read completes with automatic app-signed approval evidence
  and no approval card. Returned text, binary metadata, prompt messages, Skill
  instructions, and file text are rendered in the drawer with `textContent`; output is pruned
  when a capability disappears and cleared on connect/disconnect/reconnect.
- The config file is loaded by the desktop composition root and `mcp.invoke`/`mcp.read` policy
  rules for each configured server are appended at runtime build. Enable/disable and remove
  validate and atomically rewrite `mcp.json` before updating the running host. A configuration
  load failure is shown as a generic drawer error. Adding or editing MCP connection entries,
  secrets, credential references, per-server environment, and event-driven refresh are not
  exposed in this slice.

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
- **MCP connection configuration and credential references** (#149), activity timeline, and
  additional locales remain post-MVP follow-ups.

## IPC and event contract

New or extended Tauri commands:

| Command | Arguments | Result |
| --- | --- | --- |
| `bootstrap` | — | Existing fields plus `provider: { mode, provider_id, model_name, endpoint }` where `mode` is `configured`, `development`, or `unconfigured`, and `permission_mode` (`read_only`, `workspace_write`, or `full_access`). |
| `configure_provider` | `input: { endpoint, model_name, provider_id?, api_key }` | Fresh `Bootstrap`; validates input and stores the secret in the local credential file, non-secrets in `provider.json`, then replaces the runtime. |
| `use_development_provider` | — | Fresh `Bootstrap` with mode `development`; runtime-only. |
| `set_permission_mode` | `mode: "read_only" \| "workspace_write" \| "full_access"` | Persists **Permissions** mode and returns `Ok(())`; rejected while a turn is active. |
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

Events:

- `model-stream` payload: `{ kind: "reset" | "delta", text: string }` for the transient reply
  draft.

The UI registers the `model-stream` listener before calling `bootstrap`. The Tauri capability grants
`core:default` and `core:event:default`; no shell, filesystem, dialog, or network plugin is
installed.

## Presentation rules

- Every application-authored string is a catalog key rendered through `bootstrap.messages` or
  the `translate` command; dynamic sentences use named arguments (for example
  `ui.provider.configured` and `ui.turn.stats`). Action ids, tool names, endpoints,
  resources, and digests are structured values, not catalog text.
- Model output, tool bodies, user text, and structured facts are inserted with `textContent`
  (or DOM text nodes); only fixed icon markup is assigned as HTML. No inline script is used.
- Accessibility: labelled composer, send, Stop, Results toggle/drawer, Memory/Skills/MCP drawers,
  preview dialog, and setup dialog; focus returns to the preview trigger when it closes;
  `Escape` closes preview then the active
  drawer; status regions announce provider and error states; reduced-motion disables animations.
- Keyboard: Enter in the composer submits; form controls are reachable in order; the preview
  closes with its button, backdrop, or `Escape`.
- Layout: designed for the default 1100×760 window and verified in a browser mock at
  1100×760 and 1440×900; the Results shelf becomes an overlay at ≤980 px and the setup card
  stacks at ≤900 px. Minimum window remains 880×600.

## Verification and evidence

- `cargo fmt --all -- --check`, `cargo clippy --workspace --locked -- -D warnings`,
  `cargo test --workspace --locked` pass with the catalog additions.
- `cargo check --manifest-path src-tauri/Cargo.toml --locked` and
  `cargo test --manifest-path src-tauri/Cargo.toml --lib` pass (including the automatic approver,
  provider validation, the persisted permission mode, the local credential/signer files, the
  bootstrap UI-key catalog guard, MCP configuration/policy validation, and MCP capability-read
  view mapping).
- A process-only browser mock of the Tauri commands/events (not committed; kept under the
  ignored `.oil-ui/` workspace) was screenshotted at 1440×900 and 1100×760 for: first-run
  setup and validation, empty state, offline error + retry, Stop, echo provider, Results shelf,
  and result preview. No console errors or horizontal overflow were reported. Approval-card and
  session-chip screenshots from before 2026-12-27 are historical; that UI was removed.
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
- A real windowed automatic-approval probe on the signed app connected a stdio MCP server and
  returned its resource, prompt, remote Skill, and remote Skill-file content with no approval
  card, OS presence prompt, or session chip; the server log and audit recorded the reads. See
  [desktop acceptance](desktop-acceptance.md).
- A temporary process-only browser mock for the MCP drawer exercised resource text and binary
  display, prompt JSON argument validation and message rendering, remote Skill and listed-file
  rendering, disabled controls during reads, error display without a stale turn-retry action,
  the generic MCP configuration-load error, and disable/enable plus two-step remove. The real
  windowed capability-read probe recorded before 2026-12-27 exercised the now-removed approval
  path; enable/disable/remove and the configuration-load error were also exercised on a later
  signed build. The later automatic-approval probe covered prompt and remote Skill/file reads
  as well.
- Out of the local macOS MVP scope: notarization and Windows platform acceptance (post-MVP).
  Interactive approval, session delegation, and locked-device rows were removed from the desktop
  on 2026-12-27; the local macOS windowed acceptance is recorded in
  [desktop acceptance](desktop-acceptance.md).

## Related

- [Desktop shell](desktop-shell.md)
- [Desktop acceptance runbook](desktop-acceptance.md)
- [Milestone alignment](milestone-alignment.md)
- [Desktop MVP scope](desktop-mvp.md)
- [Data localization and redaction (follow-up)](backlog/data-localization-and-redaction.md)
