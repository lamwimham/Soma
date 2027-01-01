# Desktop UI direction: DSH-aligned single-window workspace

Maintained in English. Records the desktop UI direction and the current shipped shell. Conversation
Markdown, reasoning, tool-call, and turn-progress rendering is specified in
[conversation rendering](conversation-rendering.md).

## Decision (2026-12-28)

Soma now follows the DSH web/desktop information architecture and interaction model with one
deliberate difference: because Soma is a single-conversation desktop window, the DSH first
(sidebar) column is omitted. The window is a two-column frame — the conversation main column and
the edge-anchored right Workbench dock. Global management stays in the in-window Control Center
second screen, reached from the conversation header (and `Cmd/Ctrl+,`). The future Workers column
remains reserved and hidden (#160).

The visual language adopts the DSH light design tokens: white base, neutral-bluish ink scale,
hairline borders, 8/12/16/20/28px radii, 13/14px system sans typography, the blue accent
`rgb(65, 118, 230)`, and soft elevation shadows. The earlier warm-paper **B · Rooms** visual
direction and the topbar/floating-rail shell are superseded for the shell; the conversation-first
content model and the Control Center remain.

## Desktop shell

- **AppFrame:** `.frame` is a CSS grid with the conversation column and the right Workbench
  track. While the dock reserves a track the center keeps `minmax(400px, 1fr)`; collapsed, both
  the track and the center minimum fall to zero. The macOS window uses the overlay titlebar
  (`titleBarStyle: "Overlay"`, hidden title, traffic lights at 16/18), so the conversation header
  fills the top 76px and is draggable through `data-tauri-drag-region="deep"`.
- **Conversation header:** a 76px pair of rows aligned with the Workbench strip (38px tab strip
  plus 38px page header). The title row holds Soma / Chat crumbs, the provider status utility,
  the Control Center settings button and the corner Workbench expand button; below it a single
  active Chat view tab underlined in blue. A 68px inline inset inside the 20px header padding
  puts the title 88px from the window edge, clear of the traffic lights.
- **Project switcher:** the open dialog keeps a snapshot of the project list. Background
  refreshes update the catalog for the next opening. Search and pinning update the open
  list immediately. Opening clears the search field but does not move keyboard focus into
  it, so a first click on a project row selects that row. If a session response arrives after the dialog reopens, activation
  waits for dismissal so restoring the Workbench layout cannot move a button during a click.
  Dismissal resumes the pending selection. Choosing another project or creating one takes
  precedence. A failed switch leaves the current session active. The header and list show
  a short ID suffix for projects with identical names. Creation uses the returned project
  immediately while the catalog refreshes. History, questions, and context updates belong
  to the visit that requested them, even when the user returns to the same project.
  [Regression checks](../scripts/test-project-switcher.mjs)
- **Conversation column:** centered hero (leaf mark and `What's on your mind?` headline),
  workspace folder chip above the composer, right-aligned light-blue user bubbles, full-width
  assistant replies, compact tool rows, and a DSH-style rounded composer card (28px radius, soft
  elevation, 32px blue send button). The composer carries no permission or keyboard hints.
  Messages scroll under a sticky composer with a 36px top fade.
- **Right Workbench:** an edge-anchored panel that slides and pushes the conversation. Its first
  open is 45% of the frame; dragging its 8px seam clamps within 300px and 70% of the frame while
  the center keeps 400px; the dock concedes space before the center. Width and conversation
  maximize presentation persist in
  `soma.layout.v2` (`{ "rightbar": number | null, "conversationMaximized": boolean }`). The panel
  presents fullscreen below 768px
  and in manual fullscreen mode. Steady resizes and drags do not ease geometry; discrete
  open/collapse uses the DSH 0.3s curve and respects reduced motion.
- **Control Center:** the sections (Memory, Skills, Connections, Model, Permissions & data,
  Diagnostics) remain, restyled with DSH tokens. It opens from the header settings button, the
  provider utility (Model section), error-card deep links, or `Cmd/Ctrl+,`; Back or Escape returns
  to the same conversation and Workbench DOM state. Permissions shows the current workspace
  folder and a Change folder action.

## Workbench dock

- **Tab strip:** 28px chips with a 100–190px footprint, leading kind icon, title fade, and a close
  control overlaid on the trailing edge for active, hovered, or focused tabs; 10px separator
  slots; an add-guide `+` control when the pane has no Guide; a split control; and top-right pane
  chrome (fullscreen, collapse). In fullscreen the strip clears the macOS traffic lights and is a
  window drag region.
- **Pages and resources:** page tabs are Guide, Files, Artifacts, Activity and Context; resource
  tabs are Preview tabs for files (`soma-resource://file/<path>`, deduped by content id per path
  and titled with the basename) and Terminal tabs (`terminal:<terminal id>`, multiple instances
  deduped per backend id). Pages are unique per pane. Guide is a compass hero with capsule entries
  (Workspace files, Artifacts, Activity, Terminal, plus conditional Context); picking an entry
  replaces the Guide tab in place and closes it.
- **Panes and docks:** Split right moves the active tab to a new right pane while the source pane
  keeps its remaining tabs; splitting a pane with fewer than two tabs is disabled. Edge drops
  follow the same two-tab rule and never seed a duplicate Guide; a lone tab can still float
  outside the panel. At most two panes; an empty non-root pane merges away; an emptied root pane
  reseeds Guide while expanded. The divider drags within 20–80%. Split is disabled when the
  Workbench is narrower than 360px, two panes exist, or the pane has fewer than two tabs.
- **Tab gestures:** the active-tab context menu offers Close, Split, or Move to other pane;
  middle-click closes closable chips; arrow/Home/End keys move focus across chips and Enter/Space
  select. Dragging a chip reorders within its strip, moves it across panes, splits on a pane half
  when the source pane has at least two tabs, or releases outside the panel to float. Drop
  feedback shows half/center dashed hints and insertion carets. Floating panels hold one tab,
  drag by the header, resize from the corner,
  draw above the docked surface, and offer dock-back and close controls; floats remain visible
  while the dock is collapsed.
- **State and migration:** per-session state persists in `soma.dock.v2.<sessionId>` (`version: 2`,
  `expanded`, `mode`, `panes`, `tabs`, `activePaneId`, `floats`, `splitRatio`, `nextId`); Workbench width and conversation-maximize presentation persist in `soma.layout.v2` (`{ rightbar, conversationMaximized }`). Missing
  v2 state migrates the legacy P1/P2 `soma.dock.v1.<sessionId>` shape into one pane strip
  (flattening the old two-pane split, preserving pages and preview path, and retaining the old
  `open` flag); malformed v2 state is repaired (unknown kinds, duplicate ids, duplicate pages,
  cross-pane repeats) or falls back to a fresh collapsed dock. This resolves the persisted state
  where Files lived alone in a second pane while the Workbench stayed collapsed.
- **Files page:** the header shows the workspace root path (clickable to change folder) with
  reload and change-folder icon controls; rows use folder/file icons, lazy directory expansion
  with loading/empty/error notes, and clicking a file opens a preview tab in the originating pane
  while keeping the Files tab. Preview loads bounded text or binary metadata; errors stay inline.
- **Artifacts and Activity:** Artifacts is the file shelf for workspace files produced or run in
  this conversation; Activity is the complete turn-grouped execution trace of every committed tool
  call, including failures and process-only steps. Conversation tool rows toggle their own bounded
  inline details; artifact cards open Preview or their default app and the card action locates the
  matching artifact, while Activity steps expand inline trace details and can locate/highlight
  their conversation tool row. See [Artifacts and Activity](#artifacts-and-activity-179-193).
- **Keyboard:** `Cmd/Ctrl+Alt+B` toggles the Workbench; `Cmd/Ctrl+P` opens or focuses Files;
  `Cmd/Ctrl+\` splits the active pane when it has at least two tabs; `Cmd/Ctrl+Alt+Enter` toggles
  Workbench fullscreen;
  `Cmd/Ctrl+,` toggles Control Center; Escape closes an open menu, then Control Center, then an
  auto-fullscreen Workbench.

## Workbench interaction model (2026-12-28)

This section records the follow-up interaction and UX design from #175. Soma's three-column
plan names the conversation column first, the Workbench column second (the "middle column"),
and the future Workers column third (#160); until Workers ships, the Workbench is the
edge-anchored right dock.

### Column roles and presentation states

The Workbench has four explicit presentation states plus the narrow-window override:

| State | Frame | Entered by | Left by |
| --- | --- | --- | --- |
| Collapsed | Conversation fills the frame; Workbench hidden | Panel Collapse, `Cmd/Ctrl+Alt+B` | Header Workbench control restores last tabs/panes/width; a fresh session opens Guide |
| Docked | Conversation and Workbench side by side | Header control, contextual open, shortcut | Panel Collapse, conversation Maximize, Workbench Fullscreen |
| Conversation Maximized | Conversation fills the frame; Workbench hidden with all state preserved (#175) | Conversation header Maximize control, `Cmd/Ctrl+Alt+M` | Restore Workbench control, `Cmd/Ctrl+Alt+M`, `Cmd/Ctrl+Alt+B` |
| Workbench Fullscreen | Workbench covers the frame; conversation preserved | Panel Fullscreen control, `Cmd/Ctrl+Alt+Enter` | Fullscreen control, Escape, shortcut |
| Auto-fullscreen (<768px) | Workbench overlays the frame; conversation Maximize is unavailable | Narrow viewport with Workbench expanded | Collapse / Escape returns to conversation |

The conversation header carries one adaptive corner control:

- Workbench collapsed: `panel-right-open` "Open Workbench" (restores previous tabs/panes/width;
  a fresh session opens Guide).
- Workbench docked: `maximize-2` "Maximize conversation" (hides the Workbench track and panel
  without mutating Workbench state).
- Conversation maximized: `minimize-2` "Restore Workbench" (returns to the exact previous split
  layout and width).
- When Workbench is collapsed, Maximize is not shown because the conversation already has full
  width. Workbench fullscreen/auto-fullscreen hides the conversation header behind the panel.

Workbench panel chrome keeps Fullscreen (`expand`/`shrink`) and Collapse (`panel-right-close`).
Collapse clears the maximize flag; Maximize leaves `expanded: true` and preserves panes, tabs,
active tab, split ratio, floats, and the persisted width. `soma.layout.v2` stores
`{ rightbar, conversationMaximized }`; `soma.dock.v2.<sessionId>` keeps the Workbench state.
Maximize only changes presentation and never unmounts tab content (Files expansion, Preview text,
and terminal/browser state survive).

Shortcuts:

- `Cmd/Ctrl+Alt+B` — toggle Workbench visibility; while conversation-maximized it restores the
  split.
- `Cmd/Ctrl+Alt+M` — maximize/restore the conversation while Workbench is docked.
- `Cmd/Ctrl+Alt+Enter` — toggle Workbench fullscreen.
- `Cmd/Ctrl+\` — split the active pane when it has at least two tabs, moving its active tab to the
  new right pane.
- `Cmd/Ctrl+P` — open/focus Files.
- Escape priority: close menu/popover -> exit Workbench fullscreen or narrow overlay -> leave
  Control Center; normal docked panels are not collapsed by Escape.

Focus returns to the triggering control after Collapse/Restore; reduced-motion disables the
track/panel transition. `aria-expanded`, `aria-label`, and tooltips follow the adaptive state.

### Default and contextual content

- First Workbench open seeds Guide. Later opens restore the last active tab, panes and width.
- Contextual opens expand the Workbench and reveal the matching resource without replacing the
  conversation: conversation tool rows expand their inline details in place; tool file-open
  actions open Preview/native apps; a text/code file opens Preview in the originating pane; a
  compaction boundary opens Context (#155); a worker conversation opens an embedded conversation
  tab (#160). Model/MCP error deep links open Control Center rather than Workbench.
- Guide is a launcher: Workspace files, Artifacts, Activity, Terminal (disabled with a Read Only
  explanation; #162), conditional Context (#155) when a checkpoint exists, Browser (#163) only
  when its capability and security gates ship, and extension entries (Plan, Deliverables,
  Schedule, Timeline, Inspector, embedded conversations, #164) only when registered. Entries
  with unavailable permission modes are disabled with an explanation; no dead affordances.
- Picking a Guide entry replaces the Guide tab in that pane; page kinds are unique per pane.

### Tab content contracts

| Tab | Content | Key interactions |
| --- | --- | --- |
| Files | Workspace path header (click to change folder), Reload, Change folder; lazily expanded directory tree with loading/empty/error states | Text/code opens Preview in the originating pane; images, PDF, Office, audio/video and archives launch the default associated app (#175); directories expand; current file can be marked |
| Preview | File name, relative path and bytes header; bounded literal text body; binary/oversize metadata states | Preview header offers **Open** (default app) and **Open With…** (installed application chooser); errors inline/toast with stable codes; deduped per file path |
| Artifacts | Artifact shelf: page intro, counted successful produced workspace files deduped by normalized path (kind pill File/Script, path, tool name); `write_file` and exit-0 `run_script` only, script runs merged into the file entry; questions, MCP/read-only tools and errors excluded | Opened from Guide/Workbench or a tool card's **View in Artifacts** (locates and highlights the entry); cards open Preview or the default app by `fileOpenMode`; empty state shown when none; read-only and literal-text |
| Activity | Complete execution timeline: page intro, all turns grouped chronologically with turn/time headings, call counts, step markers, tool name, outcome badge, summary and optional duration; includes failures and process-only calls; later background/worker activity (#160) | Selecting a step toggles inline trace details (never the result preview); **Show in conversation** expands compacted history and folded turn process if needed, scrolls to and highlights the matching conversation tool row; distinct from Artifacts (#179/#193); read-only and literal-text |
| Context (#155) | Latest compaction summary as untrusted literal text, shadowed message range, model/prompt version, input/output token metadata, checkpoint id and timestamp | Opens/focuses from the conversation compacted-history divider (`View summary`) or `soma-resource://context` (`compaction-summary` alias); one per pane; read-only; Guide entry appears only when a checkpoint exists |
| Terminal (#162) | Scoped PTY session with workspace-root cwd, numbered title, running/exited/closed status, bounded literal output, labeled input and interrupt control | Multiple instances per session (deduped by terminal id); Guide card disabled in Read Only; Workspace Write runs under the shared Seatbelt boundary; closing the tab kills the process group; stale tabs show closed state; no reconnect after restart |
| Browser (#163) | Isolated browser surface with address bar, back/forward/reload, loading and error states | Allowed-origin policy fails closed with stable errors; explicit external open; no host IPC or credential exposure; multiple instances |
| Extension tabs (#164) | Plan, Deliverables/Changes, Schedule task, Timeline, Session Inspector, embedded conversations | Opened/focused through the Workbench resource registry; stateful tabs keep mounted; embedded conversations carry independent session state without elevated authority |

### Pane, split and dedupe rules

Split right moves the active tab to a new right pane and leaves the remaining tabs in the source
pane; it is disabled for panes with fewer than two tabs with the catalog explanation from
`ui.workbench.split_requires_tabs`. Edge-drop splits require at least two tabs in the source pane,
move the dragged tab into the new pane, and never seed a duplicate Guide; a lone tab can still
float outside the panel. At most two horizontal panes remain; closing a non-root pane's last tab
merges it back. Page tabs (Guide, Files, Artifacts, Activity, Context) are unique per pane; the `+`
Open Guide control stays hidden when the pane already has Guide. Resource tabs (Preview by file
path, Terminal, Browser) allow multiple instances and dedupe by content id.

### Artifacts and Activity (#179, #193, #244)

Artifacts is artifact-oriented: `collectArtifacts` in `ui/workbench.js` keeps only successful
output-producing tool calls through the shared `artifactTarget` / `isArtifactToolCall` check:
`write_file` (File) and `run_script` with a structured `exit_code` of `0` (Script). Interactive
`ask_question`, MCP tools, process-only context tools (`memory_search`, `load_skill`,
`workspace_list`, `workspace_read`), errors, and non-zero script exits stay in Activity only. The
backend `ToolView` exposes the normalized workspace-relative `path` and structured `exit_code`
(#244); the UI never parses result bodies, truncated JSON, or localized `File written:` summaries
for paths. Entries are deduped by normalized path: writing and running the same path merge into
one entry (`callIds` keeps every contributing call), and entries are presented
most-recently-updated first. Its page intro uses `ui.results.eyebrow/title/subtitle`, followed by
a counted section (`a11y.results_count`) of artifact cards with a kind pill, path and tool name.
Cards open Preview for text/code or the default application for rich media through `fileOpenMode`;
the conversation card action **View in Artifacts** appears only when the same eligibility check
passes and opens the shelf with the matching entry scrolled into view and briefly highlighted.
Conversation tool rows expand their own bounded details and keep `.tool-line[data-call-id]`
anchors for Activity locate; Artifacts remains the Workbench artifact shelf; empty state copy
describes retained produced files.

Activity is process/timeline-oriented: its page intro uses `ui.activity.*`, and the page groups
every committed tool call (including errors and process-only calls) by assistant message in
chronological order as turns (`Turn {index}`, formatted turn time, call count). Each step has a
timeline marker, tool name, outcome badge, summary, optional duration (`duration_ms` or
`elapsed_ms`, rendered as ms or seconds) and call reference. Selecting a step toggles accessible
inline trace details (`aria-expanded`/`aria-controls` region with literal formatted body bounded
by the history body cap, or an explicit "No output recorded." state); it never opens the Artifacts
shelf or a result preview. When a matching `.tool-line[data-call-id]` exists, the detail offers **Show in
conversation**, which closes transients (Control Center, maximized conversation, Workbench
fullscreen; in a narrow auto-fullscreen viewport it collapses the Workbench), expands compacted
history when the line is shadowed, scrolls it into view, focuses the line and briefly highlights
it with `.is-located`. Empty states use distinct Artifacts and
Activity copy. Both pages render committed history only, read-only and literal-text, bounded by the
existing history page (`MAX_HISTORY_PAGE`), and are persisted per pane by the Workbench dock model.

Process data that is not in the committed history yet is a documented follow-up; Activity can
consume these fields without changing Artifacts when available: stable `turn_id`, tool `duration_ms`
(or `started_at`/`finished_at`), `worker_id`/`parent_call_id`, and an activity `kind` for
background/worker entries (#160). No new backend payload was introduced in #179 or #193; #244 adds
only the structured `path` and `exit_code` fields to `ToolView`.

### Context checkpoint surface (#155)

`history` entries carry `message_id`. When the current session has a checkpoint, the conversation
column marks messages at or before `shadowed_to_message_id` with an accessible compacted-history
divider: a toggle exposes or hides those raw messages (default collapsed; `aria-expanded` reflects
state) and **View summary** opens Workbench Context through the resource API. The divider is
removed when no checkpoint exists; the toolbar `context_checkpoint` command returns stable
`context_not_found` in that state.

The Context page shows the active summary as literal untrusted text (never HTML), the shadowed
message range, model, prompt version, input/output tokens (or "Not reported"), creation time, and
checkpoint id. Summaries arriving over IPC are bounded to 16 KiB with a truncation notice. The
Guide Context entry is conditional on a checkpoint, page tabs stay unique per pane, and state
reloads on history load and after a turn whose stats report committed compactions. A compaction
summary grants no instruction authority and keeps existing authorization/audit behavior unchanged.

### Terminal sessions (#162)

Guide's Terminal card opens an independent `terminal` Workbench tab; in Read Only it is disabled
and explains `ui.terminal.guide_read_only`. Tabs are multiple-instance resources keyed by
backend terminal ID, persisted per session in `soma.dock.v2.<sessionId>` (including the numbered
title), and closing a tab calls `terminal_close` to clean up the PTY process group. A persisted
tab whose backend session is gone polls to `terminal_not_found`, switches to the closed state,
and disables input. The same closed state appears after a permission-mode downgrade closes a
terminal that exceeds the new mode (Full Access -> Workspace Write/Read Only; any mode -> Read
Only), while Workspace Write terminals remain usable when switching to Full Access.

The terminal page shows the workspace folder, running/exited/closed status, exit code or signal,
bounded literal output, a truncation note, a labeled input field (Enter sends a line), and an
Interrupt control (`Ctrl+C`). The host implementation, policy actions, Seatbelt rules, bounded
buffering, and audit behavior are described in [terminal sessions](terminal.md).

### Type-aware file opening (#175)

The Files tree classifies files by type: text/code remains on the in-app Preview; non-previewable
binary/rich media (images, PDF, Office documents, audio/video, archives) resolves and launches
the default macOS application. The Preview header and tab context menu offer **Open** and **Open
With…**. The native open commands live in the Rust host: resolve and canonicalize the target
inside the workspace root (rejecting traversal, symlink escapes, directories and missing files),
validate an `Open With…` choice as an existing `.app` directory under the installed application
folders, and invoke `/usr/bin/open` with separate arguments and no shell interpolation. These
are user-initiated only and are not exposed as model/plugin tools. Failures surface inline/toast
with stable `workspace_*` codes including `workspace_open_unavailable`.

### Composer surface (#175)

The composer no longer renders explanatory copy: the permission-mode hint and `Enter to send`
hint are removed along with their DOM wrappers, CSS, catalog keys and translate allowlist
entries. Permission modes remain selectable in Control Center, and the composer/send controls
keep their accessible labels.

### Conversation Markdown (#197)

Assistant history answers and streaming drafts render through `ui/markdown.js`, backed by the
vendored `marked` v18.4.4 lexer (`ui/vendor/marked.esm.js`, MIT notice in
`THIRD_PARTY_NOTICES.md`) used only for tokenization. The allowlisted DOM renderer supports the GFM
subset for paragraphs, headings, emphasis/strong including CJK, strikethrough, lists/task lists,
blockquotes, fenced/indented code and inline code, links/autolinks, tables, horizontal rules, and
single-line breaks. Raw HTML renders as literal `.md-literal` text; unknown/deeply nested tokens
fall back to bounded literal text; no `marked.parse()`, HTML strings, or `innerHTML` are used.
Code blocks have a language label and Copy action; tables use a keyboard-focusable horizontal
scroll region; task checkboxes are disabled with accessible names. Only `http`/`https` links are
recognized, rendered as non-navigating labels with a **Copy link** action (no `<a href>`); other
schemes are stripped, and images render as non-loading placeholders (no `<img>` or remote fetch).
Streaming reuses matching settled top-level blocks by token signature and re-renders only the
growing tail, settling with a full comparison pass. User messages remain literal text. Catalog keys
`ui.markdown.*` and `a11y.markdown_*` cover copy, image, table, and task labels. Remaining slices
#198–#200 cover structured turns, reasoning/tool rows, live events, and specialized cards; see
[conversation rendering](conversation-rendering.md).

### Structured conversation turns (#198)

The conversation column renders committed history as `.conversation-turn` sections projected by
`ui/conversation-model.js` and rendered incrementally by `ui/conversation.js`. A user message opens
a turn; consecutive assistant messages become steps with ordered blocks. Optional additive
`blocks` (`reasoning`/`text`/`tool_call`), tool `duration_ms`/`elapsed_ms` (with committed state
derived from `outcome`), and live turn `status`/`durationMs` metadata are consumed when present;
legacy `text` + `tool_calls` history projects identically, malformed/empty records are skipped,
and unreferenced tool calls stay visible. Turn status for the current live result comes from the
`TurnView`; historical durations are computed from message timestamps.

Completed successful turns fold process rows (reasoning, intermediate narration, tool rows) behind
a keyboard-accessible **Show/Hide work details** disclosure labelled with duration and tool count,
while the final answer remains visible. Failed/stopped/running turns and process-only turns expand
by default. Reasoning rows hide empty blocks, show a shimmering preview while running, and lazily
render compact Markdown when expanded. Tool rows render localized titles, summaries, lifecycle
states (`preparing`/`running`/`ok`/`error`/`stopped`), optional durations, a lazily mounted bounded
literal result body, and an **Open file** action for successful file artifacts; `.tool-line`
keeps `data-call-id` so Activity **Show in conversation** expands folded turns, expands compacted
history when needed, scrolls, focuses, and highlights the row. Disclosure state is preserved across
turn updates and reset per session. Slice 3 (#199) persists ordered blocks
(`conversation_messages.blocks`) and optional tool `duration_ms` with additive schema v4 migration,
parses provider reasoning separately, and streams reasoning/tool lifecycle events over
`model-stream`; the active turn renders a lightweight `live-process` strip for streaming reasoning
previews, intermediate process text, and running/finished tool rows, then swaps to the committed
turn. While a turn runs, the compact working row shows the current phase (`Thinking…`, `Running a
tool…`, or `Writing reply…`); streaming reasoning rows appear when the provider supplies
`reasoning_content`, and tool lifecycle rows appear as tools start and finish. The send button
itself becomes the Stop control while busy (no separate transcript Stop button). Live rows follow
event order (streamed text before a tool moves into the process timeline), reasoning settles when
text or a tool starts, and events carry the turn `request_id` to the originating window so stale
events are ignored (#205). Tool events carry only call id, name, state,
bounded summary, outcome, and optional duration — never arguments or result bodies. Specialized
tool cards (#208) render bounded file, script, memory-search, skill, and generic result details
with safe fallbacks and Artifacts/Preview actions; #209 adds the assistant reply copy action with
success/failure feedback and keeps wide Markdown content and long threads bounded (presentation
policy modes remain deferred). Catalog keys `ui.conversation.*` and `a11y.reasoning_details` cover
labels.

### Issue map

- #175: conversation Maximize/Restore, type-aware file opening (Open / Open With…), remove
  composer helper copy.
- #178: Split semantics move the active tab, single-tab split disabled, no duplicate Guide.
- #179/#193: Artifacts vs Activity differentiation and artifact/timeline split.
- #187/#197–#200: Conversation Rendering milestone (#12): Markdown foundation (#197, shipped),
  structured turns/process rows (#198, shipped), persisted blocks/live events (#199, shipped),
  follow-up streaming-budget (#204) and live-process ordering/scope (#205) fixes, specialized
  tool cards (#208), message copy action and presentation polish (#209).
- #155 Context/compaction summary; #162 Terminal (shipped); #163 Browser; #164 extension tabs; #160
  Workers column and embedded worker conversations.

## Workspace folder choice

`bootstrap` exposes `workspace_root` (canonical absolute path). The hero workspace chip shows the
short path (`~` for the home prefix); the Files header shows the same with a change control; the
Permissions section shows the folder and a Change folder button. `choose_workspace_folder` opens
the native folder picker through `tauri-plugin-dialog` from the Rust command (cancel returns
`null`). `set_workspace_root` validates an existing absolute directory, rejects changes during an
active turn, writes `workspace_root` to `settings.json` atomically, rebuilds the host runtime
with the same provider configuration and the new root, and returns a fresh `bootstrap`; read,
list, write and script tools all bind to the new root. Invalid or missing folders return stable
`workspace_invalid_path` / `workspace_not_found` / `workspace_unavailable` errors shown as a
toast. Startup keeps the default `~/SomaWorkspace` when no valid absolute folder is configured.

## Scope shipped in the Chat first slice (#115 and follow-ups)

This section records the original Chat slice behavior; where it names top-bar buttons or the
Artifacts shelf, the current locations are the header utilities, the Control Center, and the
Workbench Artifacts tab described above.

## Scope shipped in the Chat first slice (#115 and follow-ups)

### Chat room

- Empty state with the product promise and composer; thread restores from `history`.
- User bubbles, assistant text, and one clickable line per tool call (outcome icon, summary,
  tool name). Clicking a line expands inline details and the **View in Artifacts** action opens or
  focuses Artifacts and locates the produced entry; artifact cards open the produced workspace
  file, while Activity steps expand inline trace details.
- Assistant text streams into a transient draft with a caret through `model-stream` events;
  the draft is display-only and the committed turn replaces it. A new model round clears the
  previous round's draft, while tool results still appear only in the committed turn.
- Sending is explicit: Enter/submit sends, the composer is disabled while a turn or MCP read is
  active, and only one turn can be started from the UI at a time. A compact permission-mode
  switcher sits at the bottom-left of the composer and stays synchronized with Control Center →
  Permissions & data.
- While a turn runs, the composer send button switches to a stop control and the working row
  displays the live phase (`Thinking…`, `Running a tool…`, `Writing reply…`). Clicking stop changes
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
  `provider.json`, chat, Artifacts, or logs. Non-secret fields are written atomically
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

### Artifacts shelf

- The top bar **Artifacts** button opens a right-hand shelf. In-flow on wide windows (default
  1100 px window), overlay on narrow windows (≤980 px).
- The shelf lists workspace files produced or run in this conversation's committed messages
  (`write_file`, successful `run_script`), deduped by normalized path with script runs merged into
  the file entry. Questions, MCP searches, read-only tools, and failures are excluded.
- Selecting an artifact opens the workspace file through the validated file-open boundary (Preview
  for text/code, the default application for rich media). Each card shows the path, kind pill, and
  tool name.
- The shelf does not create or pretend to create slides, documents, or images, and has no result
  preview modal. Those are deferred with the deliverables milestone below.

### Trips (Control Center)

- The Control Center **Trips** section opens a compact Trip Dossier: trip selector/create form,
  editable trip details, travelers, itinerary and booking forms, task completion/reopen, recent
  activity, and pending trip-scoped memory suggestions.
- `trips_list`, `trip_dossier`, and `trip_update` back the view; `trip_update` reuses the same
  typed operation validation as the model tool. All copy is catalogued and content is rendered as
  text.

### Memory drawer

- The top bar **Memory** button opens a right-hand drawer. Only one of Artifacts, Memory, Skills,
  and MCP is open at a time; the drawer is in-flow on wide windows and an overlay at ≤980 px,
  matching Artifacts.
- **Needs your attention** loads `memory_candidates` when the pane opens. Automatic low-risk
  memories are already active and do not create a user task. Only uncertain or sensitive entries
  appear here with **Confirm** (`memory_confirm`) and **Dismiss** (`memory_dismiss`) actions.
  Confirmed entries become active and enter later search/profile context; dismissed entries are
  archived. The section stays hidden when there are no entries.
- **Search** calls `memory_search` with a non-empty query and renders matching active items.
  **Save** calls `memory_capture` with structured kind, selected scope, sensitivity, and optional
  secret reference, prepends the new item when no search is active, and reports the catalog
  confirmation. Scope options come from `memory_scope_options` so projects/trips are not hidden by
  a client-side limit.
- **Inspect** calls `memory_inspect` and reveals the memory ID, status, source, updated time,
  confidence, optional validity end, and scope inline. **Edit** calls `memory_update` and keeps the
  existing memory identity and scope. **Delete** requires a second **Confirm delete** click, then
  calls `memory_delete` and removes the item. A restart re-searches from the database.
- Memory content and tool fields are rendered as text, never HTML. The drawer is keyboard
  accessible and closes with Escape or its Close button.

### Skills drawer

- The top bar **Skills** button opens a right-hand drawer that lists the Skills discovered from
  the user and project roots. It is mutually exclusive with Artifacts and Memory and uses the same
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
  It is mutually exclusive with Artifacts, Memory, and Skills and follows the same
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
- **Deliverables / artifacts**: no first-class artifact model, generation, storage, preview, or
  export. The Artifacts shelf only lists workspace files produced by `write_file` or successful
  `run_script`; explicit delivery and a persisted artifact view are follow-ups (#245, #246).
- **Router and worker sessions**: no orchestrator, workstream, or worker-session routing is
  included.
- **MCP connection configuration and credential references** (#149), activity timeline, and
  additional locales remain post-MVP follow-ups.

## IPC and event contract

New or extended Tauri commands:

| Command | Arguments | Result |
| --- | --- | --- |
| `bootstrap` | — | Existing fields plus `provider: { mode, provider_id, model_name, endpoint }` where `mode` is `configured`, `development`, or `unconfigured`, `permission_mode` (`read_only`, `workspace_write`, or `full_access`), and `workspace_root` (canonical absolute folder path). |
| `choose_workspace_folder` | — | Opens the native folder picker; returns the selected absolute path or `null` when cancelled. |
| `set_workspace_root` | `path` | Validates an existing absolute folder, persists `workspace_root`, rebuilds the runtime with the current provider, and returns a fresh `Bootstrap`; rejected while a turn is active. |
| `workspace_list` | `path?`, `sessionId?`, `projectId?` | Lazy read-only listing of the target Session/Project workspace root or a relative directory; stable workspace errors; excludes symlinks and escapes. |
| `workspace_read` | `path`, `sessionId?`, `projectId?` | Bounded read-only UTF-8 text preview (128 KiB cap) or binary metadata for a workspace-relative file in the target Session/Project workspace. |
| `open_workspace_file` | `path`, `sessionId?`, `projectId?` | Resolves a workspace file in the target Session/Project workspace and opens it with the macOS default application through `/usr/bin/open`; stable workspace errors. |
| `open_workspace_file_with` | `path`, `application`, `sessionId?`, `projectId?` | Validates an absolute `.app` bundle and opens the target workspace file with it; stable workspace errors. |
| `projects_overview` | — | Lists Projects with name, summary, aliases, workspace root, status, default flag, timestamps, plus the default Project id; archived Projects remain visible for management. |
| `project_session` | `projectId?` | Returns/creates the Lead Session for a Project, or an Inbox Lead Session when `projectId` is omitted; archived Projects reject new sessions. |
| `create_project` | `name`, `summary?`, `aliases?` | Creates an active Project with a host-managed unique workspace folder and returns its view. |
| `update_project` | `projectId`, `name`, `summary?`, `aliases?`, `status?` | Renames, edits aliases/summary, or archives/restores a Project; archiving cancels pending/undelivered questions. |
| `delete_project` | `projectId` | Deletes a Project, moves its Sessions to Inbox, cancels questions, and keeps workspace files. |
| `duplicate_project` | `projectId` | Creates a copy with localized `{name} copy` name, same summary/aliases, and a new managed workspace. |
| `merge_projects` | `sourceId`, `targetId` | Moves source Sessions to target, archives source, cancels source questions, and keeps files in each workspace; the default Project cannot be the source. |
| `questions` | `sessionId?`, `projectId?`, `includeResolved?` | Lists session-scoped AskQuestion cards (prompt, options, flags, status, answer, timestamps); pending/resolved questions survive reload/restart. |
| `answer_question` | `questionId`, `optionId?`, `text?`, `sessionId?`, `projectId?` | Atomically saves the option or free-text reply and starts a streaming Turn in the same Session. Returns the correlated Turn view. |
| `decline_question` | `questionId`, `sessionId?`, `projectId?` | Atomically records Skip and starts the same Session continuation with a structured skip reply. Returns the correlated Turn view. |
| `question_batches` | `sessionId?`, `projectId?` | Lists batch definitions, origin, status, revision, and saved progress for the selected Session. |
| `save_question_batch` | `input { batch_id, revision, answers }`, `sessionId?`, `projectId?` | Replaces the draft snapshot if its revision is current. Returns the saved batch. |
| `submit_question_batch` | `input { batch_id, revision, answers }`, `sessionId?`, `projectId?` | Commits all item outcomes and starts a streaming continuation in the originating Lead Session. |
| `list_open_with_applications` | — | Lists installed `.app` bundles (Applications/System Applications/~/Applications), sorted, deduped and bounded. |
| `configure_provider` | `input: { endpoint, model_name, provider_id?, api_key }` | Fresh `Bootstrap`; validates input and stores the secret in the local credential file, non-secrets in `provider.json`, then replaces the runtime. |
| `use_development_provider` | — | Fresh `Bootstrap` with mode `development`; runtime-only. |
| `set_permission_mode` | `mode: "read_only" \| "workspace_write" \| "full_access"` | Persists **Permissions** mode, closes open terminals whose launch mode exceeds the new mode, and returns `Ok(())`; rejected while a turn is active. |
| `memory_search` | `query`, `limit?` | Matching agent-scoped `MemoryView` items, at most the requested limit. |
| `memory_scope_options` | — | Structured `{ scope_kind, scope_id, name }` options for all/global plus agent projects and trips. |
| `memory_capture` | `content`, `kind?`, `scopeKind?`, `scopeId?`, `sensitivity?`, `sourceRef?` | New `MemoryView` with structured kind/scope/sensitivity/reference and user-authored provenance. |
| `memory_inspect` | `memoryId` | The inspected `MemoryView` (Tauri camelCase argument). |
| `memory_update` | `memoryId`, `content`, `sensitivity?` | Updates an active or review entry after redaction and validation while preserving identity and scope. |
| `memory_delete` | `memoryId` | `Ok(())`; removes the item from the agent-scoped store. |
| `memory_candidates` | `limit?` | Pending candidate `MemoryView` items from model proposals, at most the requested limit. |
| `memory_confirm` | `memoryId` | Confirms a candidate, activating it and superseding any referenced older entry. |
| `memory_dismiss` | `memoryId` | Archives a candidate so it leaves the suggestion list without becoming active. |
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

Session-targeted IPC (#219 backend): `send_message`, `retry_turn`, `cancel_turn`, `history`,
`context_checkpoint`, terminal commands, workspace file commands, MCP reads, and dispatch commands
accept optional `sessionId`/`projectId`; omitted targets keep the default Session. `projectId`, when
supplied, must match the stored Session assignment; final `TurnView` responses include
`request_id`, `session_id`, and `project_id` (null for Inbox).

Events:

- `model-stream` payload: `request_id`, `session_id`, `project_id` (null for Inbox), plus `kind`
  (`reset`/`delta`/`reasoning_delta`/`tool_started`/`tool_finished`), optional display fields, and
  `text` for increments. Events are emitted only to the originating window; the UI filters by the
  active Session/Project target and active stream `request_id`. Final `TurnView` responses are
  filtered by target correlation so late responses cannot overwrite another Session. Per-Session
  drafts, busy/stream state, and scroll position live in `ui/session-state.js`; the Project
  switcher that changes the active focus UI is #221.

The UI registers the `model-stream` listener before calling `bootstrap`. The Tauri capability
grants `core:default` and `core:event:default`; the Rust-side `tauri-plugin-dialog` registration is
used only by the `choose_workspace_folder` command (no frontend dialog permission is exposed), and
no shell, filesystem, or network plugin is installed for the webview.

## Presentation rules

- Every application-authored string is a catalog key rendered through `bootstrap.messages` or
  the `translate` command; dynamic sentences use named arguments (for example
  `ui.provider.configured` and `ui.turn.stats`). Action ids, tool names, endpoints,
  resources, and digests are structured values, not catalog text.
- Model output, tool bodies, user text, and structured facts are inserted with `textContent`
  (or DOM text nodes); only fixed icon markup is assigned as HTML. No inline script is used.
- Interface icons are vendor-selected **Lucide** 1.96.0 (ISC) line SVGs with **Phosphor** 2.1.1 (MIT)
  filled folder/file glyphs, stored in `ui/icons.js` and static header/setup markup; see
  [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md). The app/Dock icon is unchanged.
- Project chip/switcher: the conversation header shows the active Project or Inbox in a compact chip; clicking opens a dialog popover with search, pinned/recent Projects, Inbox entry, and New Project. Search and arrow-key navigation work with the keyboard; Escape closes and returns focus to the chip; each Project can be pinned. Switching activates that Project's Lead Session, restores drafts, scroll, questions, and its Workbench dock layout, and leaves background Sessions running. Control Center → Projects provides rename, aliases/summary editing, archive/restore, duplicate, merge-into, pin, and delete with inline errors and confirmations. Project switching remains explicit; no permanent project sidebar or automatic routing is added.
- AskQuestion cards appear beside the original tool step and stay visible outside folded process details. Single questions offer Answer, Skip, and Later. Batch cards support individual inputs, multi-select, explicit skips, and Save progress. Continue requires each required item to be answered or skipped and skips blank optional items. Submitting either kind of card starts a new Turn in the same Session. The original card becomes read-only with the submitted answers, and the continuation renders below it. Saved progress and resolved cards survive restart. All labels come from the catalog.
- Accessibility: labelled composer, send, Stop, Artifacts toggle/drawer, Memory/Skills/MCP drawers,
  preview dialog, and setup dialog; focus returns to the preview trigger when it closes;
  `Escape` closes preview then the active
  drawer; status regions announce provider and error states; reduced-motion disables animations.
- Keyboard: Enter in the composer submits; form controls are reachable in order; the preview
  closes with its button, backdrop, or `Escape`.
- Layout: designed for the default 1100×760 window and verified in browser mocks at 1100×760 and
  1440×900; the Workbench auto-presents fullscreen below 768px, the Control Center nav narrows at
  ≤980px, and the setup card stacks at ≤760px. Minimum window is 720×600.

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
  setup and validation, empty state, offline error + retry, Stop, echo provider, and Artifacts shelf
  (the result preview modal mentioned in older probes was removed in #244). No console errors or
  horizontal overflow were reported. Approval-card and
  session-chip screenshots from before 2026-12-27 are historical; that UI was removed.
- A temporary process-only browser mock for the turn-stop path exercised **Stop** during
  `model-stream` deltas, an initial `cancel_turn` miss followed by a successful retry, suppression
  of further deltas, the stopped note with `Rounds`/`Tool calls`/`Time`, and composer re-enable.
  The agent-loop tests also cancel a blocking streaming provider and assert its future is dropped
  and its stats recorded.
- `node scripts/test-ui-icons.mjs` checks the required icon keys, Lucide/Phosphor source
  viewBoxes, inline index icon markup, referenced icon names, and license notices.
- `node scripts/test-markdown.mjs` covers the supported GFM subset, raw HTML literal rendering,
  URL sanitization, link/image restrictions, event/style-attribute avoidance, CJK/entities,
  malformed input and nesting bounds, and settled-block reuse during streaming; a browser mock
  verifies rendered Markdown, copy feedback, and no unsafe markup in the real page.
- `node scripts/test-conversation-model.mjs` covers legacy/optional block projection, malformed
  records, tool states/durations/paths, final-answer selection, and turn metadata overrides.
  `node scripts/test-conversation.mjs` covers fold/expand behavior, failed turns, reasoning
  disclosures/lazy Markdown, tool details/file links, state reuse across updates, live reasoning/
  tool lifecycle rows, and Activity locate expansion; browser mock probes verify the same
  structure, keyboard clicks, copy/open actions, and live-event streaming in the real page. Host/
  infra tests verify schema v4 migration, legacy block synthesis, reasoning persistence, tool
  durations, and live lifecycle event ordering.
- The DOM-free Workbench model and geometry are covered by `node scripts/test-workbench.mjs`
  (12 checks: width clamping, center protection, fullscreen thresholds, guide seeding/replacement,
  split/close/move/drop/floating, preview dedupe, legacy P1/P2 migration, and malformed-state
  repair). The script runs in CI.
- A process-only browser mock of the new shell exercised the expand button, Guide entries, Files
  expansion, file preview tabs, tab context menu, split, seam drag, fullscreen toggle, collapse,
  persisted dock state, workspace folder change with Files refresh, Control Center, floating
  panels, and edge-drop split, and screenshotted hero, active chat, Files, Preview, split, full-
  screen, and Control Center states at 1100×760.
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
