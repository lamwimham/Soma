# Conversation rendering model and implementation plan

Status: Slice 1 implemented (#197), Slice 2 implemented (#198), and Slice 3 implemented (#199);
Slice 4 is proposed (#200). Tracked by #187 in the Conversation Rendering milestone (#12).
Derived from the DSH, OpenCode, and Codex frontends and adapted to Soma's single conversation
column, local-first security model, and vanilla ES-module UI. This document is the source of truth
for the target behavior and data contracts.

## Goals and non-goals

Goals:

- Render assistant Markdown (GFM subset) safely, including during streaming, without ever treating
  model output as HTML or trusting its links.
- Render the full assistant process in order: reasoning, tool calls, intermediate narration, and the
  final answer, instead of flattening a turn to one text blob plus detached tool lines.
- Match DSH's information hierarchy: a live process while working, a foldable process summary when
  a turn settles, independently expandable reasoning/tool rows, and a visible final answer.
- Keep the conversation column as the canonical workspace: Workbench Artifacts (artifacts, #193) and
  Activity (complete trace, #193) remain shelves, not substitutes for in-turn rendering.
- Keep all existing invariants: local storage, UTC timestamps, catalog copy with stable keys,
  reduced-motion support, literal-text defaults for sensitive or failure data, and deterministic
  tests.

Non-goals for the first delivery slices:

- Rich chat features such as branching, regenerate/edit, attachments gallery, voice, or multi-agent
  Workers UI.
- Math/KaTeX, syntax highlighting, embedded HTML sandboxing, or automatic remote image loading.
- Replacing the Workbench Artifacts/Activity pages or the Context checkpoint surface.

## Reference observations

### DeepSeek Harness (`reference_repos/deepseek-harness`)

- `ui-chat` projects a Session into ordered `ChatNode`s: user messages, `assistant-step` nodes with
  ordered blocks (`text`, `reasoning`, `tool-call`, `image`), tool rows, `turn-process` controls,
  retry/compaction/context-injection rows, and pending echoes. A Turn owns Steps and is open until
  closed; a Turn-process projector derives foldable ranges and counts from node anchors.
- `ui-chat/AssistantMarkdown` renders blocks in order. Text uses streaming Markdown; reasoning uses
  an independent `ReasoningRow` disclosure ("Think", first-line/paragraph preview with shimmer while
  running, compact Markdown when expanded, hidden when empty); tool-call blocks are intentionally
  skipped there and rendered by the chat grouping pass as tool rows; images form galleries.
- `ui-primitives/MarkdownText` parses GFM incrementally while streaming, freezing settled top-level
  blocks and re-rendering only the tail, then settles with a final parse. Raw HTML never renders as
  markup, unsafe protocols are stripped, code fences get toolbars/copy, and CJK-friendly strong
  emphasis is handled.
- Tool rows (`ui-tool/ToolRow`) have a variant (`search`, `read`, `bash`, `write`, `edit`, `code`,
  `others`), a lifecycle state (`preparing`, `running`, `ok`, `error`, `stopped`), a one-line title +
  summary (file targets/URLs are clickable after success), a trailing diff/exit/duration cue, and a
  lazily mounted expanded body: JSON arguments/output, terminal card, diff/read/search/web/image/ask
  cards, or Inspect link to the trajectory. Errors keep the first failure line; stopped rows use a
  muted cue; screen readers get status text.
- Turn chrome: a compact `turn-process` disclosure above content shows "Worked/Took ... · N tool
  calls", folds completed process rows behind it, and leaves the final answer visible. Presentation
  policies (`compact`, `standard`, `detailed`, `verbose`) control turn folding, settled reasoning
  previews, and process detail; a live `RunningStatus` shows elapsed-time shimmer. User and
  assistant messages get copy/usage actions; optimistic submissions stay until authoritative
  records arrive, with steering/queued items outside the transcript.

### OpenCode (`reference_repos/opencode`)

- The browser UI uses `marked` for GFM, KaTeX for math, and highlighted code blocks with a shared
  theme token layer (`markdown-*` tokens) so Markdown follows the same surface tokens as the rest of
  the app.
- `marked` rendering delegates external links to `target="_blank" rel="noopener noreferrer"` and
  keeps fragment links in-page. Think/TUI and desktop views separate markdown parsing from terminal
  cell layout; the desktop Rust view contains markdown parsing/caching/virtualization for tall
  documents.

### Codex TUI (`reference_repos/codex`)

- The TUI has a dedicated Markdown viewport renderer with width-dependent render caches for finalized
  history cells, table support, link destination hiding, and plain-text copy behavior. The main
  transferable lesson is caching by `(source version, width)` for stable finalized output while
  streaming uses a temporary tail render.

## 1. Conversation anatomy and visual contract

Soma keeps the existing 748px conversation column and right-aligned user bubble. Assistant content
is left-aligned full-width prose; the old `assistant-label` stays hidden so the transcript reads as
one continuous conversation. A user message opens a turn; all following assistant steps until the
next user message belong to that turn.

Settled completed turn (default `standard` presentation):

```text
User bubble
  Update the todo file and run the check script

[ Worked for 6.2s · 3 tool calls                  v ]   turn-process disclosure (expanded below)
  |- Think · "Checking the workspace first…"       v     reasoning row (collapsed by default)
  |- write_file · notes/todo.txt                    v     tool row (ok; file link)
  |- run_script · scripts/probe.py · exit 0 · 320ms v     tool row (ok; terminal card when expanded)
  \- intermediate narration (Markdown)                   only if the model emitted it mid-turn
Soma
  Done. I updated `notes/todo.txt` and the checks pass.   final answer (always visible Markdown)
```

Running turn:

- The user bubble appears optimistically; assistant process rows are visible inline as they arrive.
- The current reasoning/tool row shows a subtle spinner/shimmer and live label; a status line after
  the streamed body reports working state/elapsed time without announcing every tick in a live
  region. Stop stays in the composer.
- Streamed answer Markdown renders incrementally below process rows; the caret is separate from
  content so code blocks/tables are not re-created on every caret blink.

Collapsed settled turn:

- Only the turn-process disclosure (for example "Worked for 6.2s · 3 tool calls"), the final answer,
  and message actions remain visible.
- Expanded process rows preserve their own disclosure state until the turn is reset. Failed or
  stopped turns auto-expand the process and keep the error row discoverable instead of hiding failure
  behind a success-looking fold.
- A turn with no process rows hides the turn-process disclosure and renders only the answer.
- A turn with hook runs appends a collapsed-per-default `Hooks · N` disclosure at the end of the
  turn (a textual `N failed or denied` marker when any run was denied or failed). It lists each
  run's outcome, name, source, point, duration, and decision code, and stays visible on failed
  turns that have no assistant steps. See [hook-system.md](hook-system.md).

Visual tokens:

- Assistant prose: 14px/24px, block gap 16px, headings scaled from that ladder; process rows use
  12px/18px compact typography with 4px gaps; code uses monospace 12px/18px in a bordered surface.
- Reasoning and tool rows are full-width disclosure rows with a 16px leading icon, a title, a
  one-line ellipsized summary, and a trailing state/metadata cue. Expanded bodies are inset under
  the row, never full-screen overlays.
- Markdown blockquotes, tables, and code blocks get their own quiet surface tokens; tables scroll
  horizontally inside the prose column rather than widening the conversation.
- Motion is bounded: disclosure chevrons and shimmer respect `prefers-reduced-motion`; folding a
  completed turn never jumps the viewport when the user has scrolled back through history.

## 2. Conversation view model and backend contract

Render from a normalized, immutable view model rather than appending DOM ad hoc:

```text
Conversation
  Turn[]                         # user prompt -> assistant steps -> settled state
    id, userMessageId, status    # running | completed | stopped | failed | timed_out
    startedAt, endedAt, stats    # duration_ms, tool_calls, model_rounds
    steps: AssistantStep[]
      id, messageId, createdAt
      blocks: Block[]            # ordered as emitted/persisted
        TextBlock { text }
        ReasoningBlock { text }
        ToolCallBlock { callId, name, arguments?, outcome, summary, body,
                        durationMs?, startedAt?, finishedAt? }
        ImageBlock { reference } # later slice; no automatic remote loading
    finalAnswerStepId            # last non-empty text block of the last step
  PendingInput[]                 # optimistic/queued/steering outside settled turns
```

Current mapping (Slice 3 implemented in #199):

- `history` returns user messages and assistant messages with `text`, `tool_calls`, and persisted
  `blocks`. SQLite schema v4 stores `conversation_messages.blocks` (JSON array) and
  `tool_calls.duration_ms`; v1/v2/v3 databases migrate additively, and legacy rows without blocks
  synthesize `[Text?, ToolCall...]` from stored text/tool calls with `duration_ms: null`.
- `TurnUpdate::ToolStep`/`Complete` carry optional `reasoning` alongside existing text/calls;
  storage persists ordered blocks as `[Reasoning?, Text?, ToolCall...]` and `ToolCallRecord`
  carries optional measured `duration_ms` (None for validation/denial/skipped calls).
- The chat-completions adapter parses provider `reasoning_content` (alias `reasoning`) into
  `ModelResponse.reasoning` and emits `on_reasoning_delta` separately from answer deltas; never
  infers reasoning from text or tool names, and does not send reasoning back in model context.
  Non-streaming fallback streams reasoning before answer text; old `reset`/`delta` consumers remain
  compatible.
- Live UI events reuse the existing `model-stream` event channel. Every event carries the turn
  `request_id` and is emitted only to the originating window: `reset {request_id}` and
  `delta {request_id, text}`, `reasoning_delta {request_id, text}`,
  `tool_started {request_id, call_id, name, state: "running"}`,
  `tool_finished {request_id, call_id, name, state, outcome, summary, duration_ms?}`. The frontend
  records the active stream ID from `reset` and ignores events with a missing or mismatched
  `request_id`, preventing stale cancelled-turn events from polluting a later turn. Tool events never
  carry arguments or result bodies; summaries are bounded to 512 bytes and use catalog copy/stable
  codes. The active turn renders a lightweight live process strip (`live-process`) for ordered
  reasoning, intermediate process text, and running/finished tool rows, then swaps to the committed
  structured turn on `TurnView`. Streamed text moves into the process timeline when a tool or later
  process item starts so the final answer draft remains after process rows; reasoning settles to
  `done` when text streaming starts, when a tool starts, and on the next round `reset`. History
  `ToolView` exposes `outcome` and optional `duration_ms`; committed `state`
  (`ok`/`error`/`stopped`) is derived in the frontend from `outcome`/error body, while live events
  carry lifecycle `state` directly; `MessageView.blocks` matches the persisted shape.
- **Slice 2 frontend projection (#198):** `ui/conversation-model.js` consumes `history` and
  produces turns keyed by user `message_id` (`turn-{id}`; synthetic `turn-synthetic-{id}` for an
  assistant-only prefix), steps keyed by assistant `message_id`, and blocks with stable IDs. The
  optional additive message field is `blocks`: an ordered array of
  `{kind: "reasoning", text, state?: "running"|"done"}`,
  `{kind: "text", text}`, or `{kind: "tool_call", call_id}` referencing an entry in
  `message.tool_calls`. When `blocks` is absent/empty, legacy `text` followed by `tool_calls`
  projects identically. Empty reasoning/text blocks, malformed entries, and missing tool references
  are skipped; unreferenced tool calls are appended so history is never lost. Committed tool views
  derive `state` from `outcome` (`result` -> `ok`, `error` -> `error`, with `cancelled`/
  `not_executed` mapping to `stopped`); live tool events provide `preparing`/`running`/`ok`/`error`/
  `stopped` directly. Optional `duration_ms`/`elapsed_ms` remain supported. Optional live turn
  metadata (`status`, `durationMs`) is keyed by turn ID; historical duration is computed from
  message timestamps. Slice 3 (#199) persists these fields and streams the live events described
  next.
- Backward compatibility: old histories with only `text` + `tool_calls` project to steps with text
  and tool blocks; old `model-stream` events without a phase project to answer text. Unknown blocks
  render as bounded JSON details rather than being dropped.
- Node identity uses stable turn/step/call IDs, so updates reuse unchanged turn DOM and preserve
  disclosure state. Message text, reasoning, tool bodies, and arguments remain untrusted literal
  data.

## 3. Turn states and presentation policy

Start with a single `standard` policy and keep the model ready for DSH-style modes later:

| Turn state | Process rows | Answer | Chrome |
| --- | --- | --- | --- |
| Running (waiting/streaming/tool) | Visible inline; current reasoning/tool row shows spinner/shimmer with live label | Streams Markdown incrementally; partial reasoning preview precedes answer | Working/elapsed status; Stop stays in composer |
| Completed | Visible while live; folded behind "Worked for {duration} · {tools} tool calls" once settled | Always visible final Markdown | Copy action; optional stats/timing |
| Stopped / interrupted | Visible; incomplete rows marked stopped, never shown as success | Frozen partial body with a stopped cue; no fake completion | Retry when supported |
| Failed | Auto-expanded; error/retry notice rows visible; failed tool rows keep error state | Error card with stable code/retry | Deep links to Model/Connections when applicable |

Recommended defaults:

- Fold completed process on completion, keeping the final answer visible; do not wait for the next
  user input. Folding follows the same scroll-anchor rule as streaming.
- A turn starts with process rows visible; a manual expand/collapse of a turn is stored per turn in
  UI state and survives streaming updates to that turn. New sessions/turns collapse by default.
- `standard` uses settled reasoning previews and live details in row summaries. `compact`,
  `detailed`, and `verbose` can be introduced later from the same policy object (turn folding,
  history grouping, reasoning preview, program-call openness) without changing the data model.
- The composer keeps Stop/Cancel; queued/steering input and optimistic placeholders live outside the
  finalized turn and are replaced when the committed history arrives.

## 4. Markdown rendering pipeline (Slice 1 implemented, #197)

Soma previously rendered assistant text as a plain `<p>` via `textContent`, so Markdown syntax
appeared literally. `ui/markdown.js` now separates lexing, token mapping, and DOM creation;
assistant history messages and streaming drafts render through it while user messages remain
literal text.

1. **Lexer:** vendor `marked`'s lexer only (`marked` v18.4.4, `ui/vendor/marked.esm.js`, MIT notice
   in `THIRD_PARTY_NOTICES.md`) to tokenize GFM (paragraphs, headings, emphasis/strong including CJK
   boundaries, strikethrough, lists/task lists, blockquotes, fenced/indented code, code spans,
   links/autolinks, tables, horizontal rules) with `gfm: true` and `breaks: true` so single line
   breaks stay readable in chat. `marked.parse()`, HTML strings, and `innerHTML` are never used;
   tokens are the only lexer output we consume. If lexing throws, the source renders as literal text.
2. **DOM renderer:** map allowlisted tokens to DOM nodes created with `document.createElement` and
   `textContent`. Allowed elements: `p`, `h1`–`h6`, `ul/ol/li`, `blockquote`, `pre/code`, `table`
   family, `strong`, `em`, `del`, `hr`, `br`, `span`, and disabled task `input` checkboxes. Raw HTML
   tokens, including block HTML, render as literal text inside `.md-literal` and never become
   markup. Unknown tokens fall back to bounded literal text; block/inline recursion is depth-capped
   at 16/24. Code text is literal; code blocks get a language label and a Copy action through
   catalog strings. Tables are wrapped in a keyboard-focusable horizontal-scroll region.
   Entities in prose text are decoded once; code spans/blocks stay literal.
3. **Links and images:**
   - Only `http`/`https` URLs are recognized (`sanitizeMarkdownUrl` rejects other schemes,
     relative paths, whitespace/control-character obfuscation, and invalid URLs). Links never
     navigate the WebView and no `<a href>` is created: they render as non-navigating label text
     with a **Copy link** action that copies the URL. A future UI-initiated, validated host bridge
     (`open_external_url`, allowing only `http`/`https` and launching the OS opener with separate
     argv, not a model/plugin tool) can make links openable; until then copying is the only action.
   - No automatic remote images: images render as non-loading `.md-image-placeholder` spans with a
     user-facing label, no `<img>`, and no outbound fetch. Workspace-local image resolution can be
     added later through a validated host command.
4. **Streaming:** lex accumulated source on each update and compare top-level token signatures;
   reuse matching settled block nodes and re-render only the growing tail, then settle with a full
   comparison pass (unchanged blocks stay mounted, including copy handlers). Coalescing updates with
   `requestAnimationFrame` and a width-bucketed finalized cache remain later polish.
5. **Safety and accessibility:** `scripts/test-markdown.mjs` covers the supported GFM subset,
   malformed input, deep nesting bounds, CJK emphasis, entity decoding, raw HTML literal behavior,
   URL sanitization, link/image restrictions, streaming node reuse, and absence of HTML injection
   sinks. Copy feedback uses catalog labels; table regions and task checkboxes have accessible
   names; streaming status stays owned by the existing status line rather than every delta. Icons
   come from the existing icon set and headings keep a logical outline.

## 5. Reasoning rows

Implemented in #198 for projected blocks; live reasoning deltas arrive with #199 (streaming preview).

- Render each non-empty reasoning block as an independent disclosure before/in the turn process
  flow: localized "Thinking" while running or "Thought for {duration}" when settled.
- While running, show the latest completed paragraph's first line with a subtle shimmer and a
  visually hidden running status; strip Markdown emphasis markers from the preview.
- When settled, collapse by default to the first line (or omit the preview in compact mode); an
  expanded body renders compact Markdown with secondary typography and a bounded height.
- Empty or whitespace-only reasoning is hidden entirely. Disclosure is keyboard toggleable
  (`aria-expanded`/`aria-controls`), independent per block, and never grants instruction authority.
- Reasoning is displayed as untrusted content; it is never copied into system prompts or treated as
  tool results.

## 6. Tool call rows

Slice 2 (#198) renders the generic disclosure row, lifecycle states, localized titles, lazy
bounded inline body, file-open action, durations, and `.tool-line[data-call-id]` anchors. Slice 3
(#199) feeds live `tool_started`/`tool_finished` updates into a live process strip and persists
`duration_ms` into committed history. Slice 4 is split into #208 (specialized result cards
and bounded Artifacts/Preview links) and #209 (message actions and presentation polish);
Activity/Artifacts keep their existing formatting.

Every tool call becomes a disclosure row with a shared generic shape plus tool-specific expanded
cards. The conversation, Activity (#193), and later Artifacts links should share state/outcome
formatting where practical rather than reimplementing labels.

- **Lifecycle states:** `preparing` (arguments being validated), `running` (spinner/shimmer + live
  label), `ok` (default), `error` (first failure line preserved, danger cue), `stopped` (muted
  stopped label). Error and stopped rows omit misleading success suffixes; screen readers receive a
  visually hidden state label.
- **Collapsed line:** leading icon, localized tool title, one-line summary with target path/URL/
  command, and optional trailing exit code, duration, and diff totals. File targets become clickable
  only after `ok`; clicking opens Preview or the native app according to `fileOpenMode` (#175).
- **Expanded body (lazy, bounded):** mounted on first open. Generic fallback shows bounded
  formatted arguments/result details. Specialized cards for Soma tools:
  - `write_file` -> file card: path, bytes, open-file action; content stays in Preview/Artifacts.
  - `run_script` -> terminal card: script path/interpreter, exit-code badge, bounded stdout/stderr,
    duration; non-zero exits use error styling even if the tool envelope returned a result.
  - `memory_search` -> search card: match count and bounded literal matches.
  - `load_skill` -> read/skill card: skill id and bounded body metadata.
  - MCP and unknown tools -> generic details JSON card with tool name/summary; no raw HTML.
  - Specialized cards mount lazily, cap text at 1600 characters and match lists at 8 entries, and
    fall back to the generic bounded card when result JSON is missing, truncated, or malformed.
    Literal values are inserted with DOM text APIs; `.tool-card-open-file` reuses the validated
    workspace file-open boundary and `.tool-card-open-results` opens the Artifacts Workbench page and
    locates the produced entry for successful `write_file` / exit-0 `run_script` calls only (#244),
    without reintroducing the removed preview modal.
  - Future terminal/workspace tools extend the same variant map (`read`, `write`, `bash`, `search`,
    `web`, `others`).
- **Boundaries and navigation:** raw output respects the existing result body bound
  (`MAX_HISTORY_PAGE`/history body cap); larger content stays in Artifacts/Preview. The row keeps its
  `call_id` anchor so "Show in conversation" from Activity (#193) can locate and highlight it. A
  small Inspect/Artifacts affordance may deep-link to Workbench without making the row itself navigate
  away when clicked (click toggles inline details, matching DSH).
- Tool execution is event-driven: a running row updates in place by `call_id` as start/result
  events arrive, then settles; it never reorders settled turns.

## 7. Process grouping, notices, and live status

Slice 2 (#198) implements completed/failed/stopped/running turn folding for projected turns,
keeping the final answer visible and preserving disclosure state across updates. Slice 3 (#199)
adds live reasoning/tool lifecycle rows during the active turn; notice rows remain #200/follow-up.

- While a turn runs, show ordered process items inline (reasoning, tool rows, notices, intermediate
  narration) followed by the streamed answer. When the turn closes successfully, fold the process
  items into one turn disclosure labelled with localized duration and counts, keeping the final
  answer visible; errors/stopped turns keep error rows discoverable and never pretend success.
- A live status line after the current turn shows elapsed time/current activity without announcing
  every tick; the composer keeps Stop/Cancel.
- Compaction/context/retry/interrupt notices are first-class process rows and link to Context
  (#155) or Control Center where appropriate. The existing compacted-history divider stays in the
  thread and keeps working alongside turn folding.
- Scroll behavior: follow streaming only while the user is near the bottom; folding or expanding a
  turn preserves the visible anchor, and jumping to Activity/Artifacts lines uses the existing
  `revealConversation`/locate rules. Respect reduced motion for smooth scroll/folding.

## 8. Implementation architecture for Soma

Keep the vanilla ES-module structure and pure modules so behavior is testable in Node without a
browser:

- `ui/markdown.js`: lexer wrapper + token-to-DOM renderer + incremental block cache. Pure parse/token
  helpers exported for tests; DOM creation isolated behind a small factory.
- `ui/conversation-model.js`: pure projection from `history` messages plus optional turn metadata to
  `Turn[]`/`Step[]`/blocks, legacy fallback, tool state/path/duration normalization, and final-answer
  selection.
- `ui/conversation.js`: incremental renderer for turns in `#thread` (user bubble, foldable process
  disclosure, reasoning rows, tool rows, Markdown process/answer blocks, assistant reply copy
  action), preserving node identity by turn ID and disclosure state across updates, plus
  `createLiveProcess` for active-turn event-ordered process text, reasoning finalization, and tool
  lifecycle rows.
- `ui/app.js`: projects `state.serverMessages` with `turnMeta` from live turn results, renders turns,
  resets session state, routes Activity locate through `revealConversationTool`, filters
  `model-stream` events by the active `request_id`, flushes intermediate streaming text into the
  live process before tools/process items, and keeps streaming drafts, Artifacts/Activity, compaction
  boundary, and composer integration.
- `ui/style.css`: add a conversation/Markdown/process section using existing surface/typography
  tokens; avoid raw color literals or new design sprawl.
- Catalog (`crates/app/src/catalog.rs` + `UI_KEYS`): add all new copy keys (working/thought-for,
  tool state/title names, copy labels, Markdown table/code/Copy labels, notices) with English
  fallback and named arguments.

## 9. Delivery slices

Each slice lands with tests, English docs, and no regressions to existing history restore,
compaction divider, Artifacts/Activity, or terminal behavior.

1. **Markdown foundation (implemented #197):** vendor the `marked` lexer (or internal tokenizer
   behind the same interface), implement `ui/markdown.js`, safe DOM rendering, code-copy, link/image
   restrictions, streaming block stability, XSS/malformed/CJK fixtures, catalog keys; render
   assistant answers through it while keeping current tool lines and turn structure.
2. **Structured turn projection and tool rows (implemented #198):** add
   `ui/conversation-model.js`/`ui/conversation.js`; consume optional ordered blocks, tool
   state/duration, and live turn metadata with legacy fallback; group history into turns/steps;
   render reasoning/tool rows with lifecycle states and resettable disclosures; keep existing
   `model-stream` text streaming working.
3. **Live process and persistence (implemented #199):** provider/host stream support for reasoning
   deltas and tool lifecycle events; persisted reasoning/blocks and tool durations with old-data
   compatibility; live process rows during the active turn; running shimmer/elapsed status,
   turn fold-on-completion, failed/stopped behavior, and scroll anchoring.
4. **Tool cards and chrome (split):** #208 implements specialized cards for
   write/script/search/skill/MCP with bounded fallbacks and Artifacts/Preview links; #209 adds an
   assistant reply copy action with shared clipboard fallback/feedback, keeps wide Markdown
   tables/code and long threads bounded, and schedules optional presentation policy modes
   (`compact`/`detailed`/`verbose`) for a later explicit decision.
5. **Deferred:** math/KaTeX, syntax highlighting, local image gallery/attachment resolution,
   trajectory inspector extensions, and external URL/image bridges if not yet added.

Every slice adds deterministic fixtures for streaming snapshots, malformed Markdown, XSS/literal
text, tool-state transitions, turn fold/expand, stale/closed events, old-history compatibility, and
accessibility attributes (including `aria-expanded`/focus and reduced-motion behavior).
