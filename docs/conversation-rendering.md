# Conversation rendering model

Status: proposal (2026-12-28) derived from the DSH, OpenCode, and Codex frontends. It defines how Soma
should render assistant Markdown, reasoning, tool calls, and turn progress without trusting model
output. Implementation is tracked separately.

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
- `ui-primitives/MarkdownText` parses GFM incrementally while streaming (`IncrementalMarkdownParser`
  freezes settled top-level blocks by source offset and re-renders only the tail), then swaps to a
  settled GFM+math parse when final. Raw HTML never renders as markup, unsafe protocols are stripped,
  remote images require HTTP(S), local links resolve through an opener, code fences get toolbars/copy
  and highlighting, and CJK-friendly strong emphasis is handled.
- Tool rows (`ui-tool/ToolRow`) have a variant (`search`, `read`, `bash`, `write`, `edit`, `code`,
  `others`), a lifecycle state (`preparing`, `running`, `ok`, `error`, `stopped`), a one-line title +
  summary (file targets/URLs are clickable after success), a trailing diff/exit/duration cue, and a
  lazily mounted expanded body: JSON arguments/output, terminal card, diff/read/search/web/image/ask
  cards, or Inspect link to the trajectory. Errors keep the first failure line; stopped rows use a
  muted cue; screen readers get status text.
- Turn chrome: a compact `turn-process` disclosure above content shows "Worked/Took ... · N tool
  calls", folds completed process rows behind it (modes compact/standard/detailed/verbose), and
  leaves the final answer visible. A live `RunningStatus` shows an elapsed-time shimmer. User and
  assistant messages get copy/branch/usage actions; the chat flow preserves optimistic submissions
  until authoritative records arrive, with steering/queued items outside the transcript.

### OpenCode (`reference_repos/opencode`)

- The browser UI uses `marked` for GFM, a lightweight fast path for short plain paragraphs, KaTeX
  for math, and highlighted code blocks with a shared theme token layer (`markdown-*` tokens) so
  Markdown follows the same light/dark surface tokens as the rest of the app.
- `marked` rendering delegates external links to `target="_blank" rel="noopener noreferrer"` and
  keeps fragment links in-page. Think/TUI and desktop views separate markdown parsing from terminal
  cell layout; the desktop Rust session view contains markdown parsing/caching/virtualization for
  tall documents.

### Codex TUI (`reference_repos/codex`)

- The TUI has a dedicated Markdown viewport renderer with width-dependent render caches for finalized
  history cells, table support, link destination hiding, and plain-text copy behavior. The main
  transferable lesson is caching by `(source version, width)` for stable finalized output while
  streaming uses a temporary tail render.

## Soma rendering model

### 1. Conversation data model

Render from a normalized view model, not ad-hoc DOM appends:

```text
Conversation
  Turn[]                       # one user prompt -> process -> answer
    input: Text + optional attachments
    process: ProcessItem[]     # collapsible when the turn settles
      ReasoningItem            # ordered markdown text, state running/done, timestamp
      ToolCallItem             # call id, tool key, title/summary, state, args, result,
                               # duration/exit, file/url targets, detail payload
      NoticeItem               # retry, compaction, context injection, interrupt
    answer: MarkdownText       # final response blocks (text/image)
    status: running | stopped | failed | timed_out | completed
    timing: started_at, ended_at, tool_count, stats
```

- Keep model text, reasoning, and tool payloads as untrusted literal data. Node identity uses stable
  turn/step/call IDs so streaming updates never remount settled content or lose scroll position.
- Current Soma `history` messages map to a minimal version: user messages, assistant text, and tool
  records. Extend the projection with ordered assistant blocks, turn/step boundaries, reasoning
  blocks, tool lifecycle/duration, and stream events (`turn-start`, `reasoning-delta`, `text-delta`,
  `tool-call-start`, `tool-call-result`, `turn-end`) before implementing the full process UI.
  Reuse the #179 optional duration/turn fields and the #155 checkpoint metadata instead of adding
  parallel payloads.
- Local optimistic user/assistant placeholders stay in their surface until the committed turn
  arrives; queued/steering input lives outside the finalized turn, matching DSH.

### 2. Turn presentation states

| Turn state | Process rows | Answer | Chrome |
| --- | --- | --- | --- |
| Running (waiting/streaming/tool) | Visible; current reasoning/tool row shows shimmer or spinner with elapsed time | Streams Markdown incrementally; partial reasoning preview precedes answer | Live "Working…" status; Stop stays in composer |
| Completed | Folded by default behind "Worked for {duration} · {tools} tool calls" disclosure; current turn can stay expanded until next input if desired | Always visible, final Markdown body | Copy action, optional stats/timing |
| Stopped / interrupted | Visible; incomplete tool/reasoning rows marked stopped, never shown as success | Frozen partial as plain body with "Stopped" cue; no fake completion | Retry when supported |
| Failed | Error/retry notice rows visible; tool rows keep error state | Error card with stable code/retry | Deep links to Model/Connections when applicable |

Presentation modes can be deferred; start with a `standard` policy (live process visible, completed
process folded, final answer visible) and keep the disclosure state independent per turn.

### 3. Markdown rendering pipeline

Soma currently renders assistant text as a plain `<p>` via `textContent`; Markdown syntax therefore
appears literally. Introduce a dedicated, DOM-safe Markdown module:

1. **Parse** GFM (paragraphs, headings, emphasis/strong including CJK, lists/task lists, blockquotes,
   fenced/indented code, code spans, links/autolinks, tables, horizontal rules, footnotes if needed).
   Raw HTML is escaped or dropped, never inserted as markup. Tables scroll horizontally with bounded
   width; code blocks get a language label and Copy button through catalog strings.
2. **Render to DOM nodes** (no unsanitized `innerHTML`): text via `textContent`, create only an
   allowlisted element set (`p`, `h1`–`h6`, `ul/ol/li`, `blockquote`, `pre/code`, `table` family,
   `a`, `strong`, `em`, `del`, `hr`, `img` only for safe remote URLs), code text literal. Links:
   `https://`/`http://` open externally through the native host bridge (never navigate the webview),
   workspace file links open Files/Preview, other schemes render as text. No `javascript:`, `data:`,
   `vbscript:`, inline HTML attributes, event handlers, or style injection.
3. **Streaming**: parse the accumulated source incrementally, freezing completed top-level blocks by
   source offset and re-rendering only the growing tail (DSH pattern); keep fenced code and tables
   stable while growing. Settle with the final parser pass (footnotes/math swap only when complete).
   Cache finalized turn HTML/DOM by `(source hash, width bucket)` for repaint-free history scrolling.
4. **Safety and accessibility**: preserve existing literal-text guarantees with a Markdown XSS
   regression corpus; announce streaming status separately from content; copy actions copy the raw
   Markdown or rendered text as catalogued; icons come from the existing Lucide set.
5. **Dependencies**: either vendor a small parser (`marked` + token-to-DOM renderer and explicit
   sanitizer, like OpenCode) with license notice, or implement a bounded Soma parser for the subset
   above. Prefer token-to-DOM generation over HTML string sanitization to keep the no-trust model
   small and testable; syntax highlighting/math are later slices.

### 4. Reasoning rows

- Render each non-empty reasoning block as an independent disclosure before/within the turn process
  flow: think icon + "Thinking"/"Thought for {duration}" label; while running show the latest
  paragraph's first line with a subtle shimmer and `aria-live` status; when settled collapse to the
  first line (remove Markdown markers for the preview) or stay collapsed if empty.
- Expanded body renders compact Markdown with secondary typography and bounded scroll; the row is
  keyboard togglable (`aria-expanded`), and switching presentation mode never unmounts the body
  unnecessarily. Reasoning never grants instruction authority.

### 5. Tool call rows

- Map tool names to locale labels and icons; keep a generic row every tool can use:
  - **States**: `preparing` (args being validated), `running` (spinner/shimmer + live label),
    `ok` (default), `error` (error summary preserved, danger cue), `stopped` (muted stopped label).
  - **Collapsed line**: icon, localized tool title, one-line summary (file target/URL/command),
    optional trailing exit/duration/diff totals; file/URL targets become openable only when settled
    successfully; error/stopped rows omit misleading suffixes.
  - **Expanded body** (lazy, bounded): formatted arguments and result preview, plus specialized
    cards where useful: terminal output/exit card for `run_script`/terminal tools, diff card for
    edits, read/search/web cards for file and web tools, JSON/details card for generic/MCP tools.
    Large bodies stay behind the existing Results preview/detail modal; the row can deep-link to
    Results (already implemented) and to the matching Activity entry.
  - **Duration and output bounds**: show `duration_ms` when available (documented in #179);
    truncate large output with an explicit "show in Results" affordance; never render raw HTML.
- Tool execution stays event-driven: a running row updates in place by `call_id` as start/result
  events arrive, then moves to its settled state; it never reorders settled turns.

### 6. Process grouping and status

- While a turn runs, show the ordered process inline (reasoning, tool rows, notices) followed by the
  streamed answer. When the turn closes, fold the process items into one turn disclosure labelled
  with localized duration and counts ("Worked for 12s · 3 tool calls"), leaving the final answer
  visible; errors/stopped turns keep error rows discoverable and never pretend success.
- A live status line after the current turn shows elapsed time without announcing every tick; the
  composer keeps Stop/Cancel. Compaction/context/retry/interrupt notices are first-class notice rows
  in the turn process and link to Context/Control Center where appropriate.
- Independent of process folding, each tool row keeps its own disclosure state and the Results /
  Activity pages remain the full history views.

### 7. Delivery slices

1. **Markdown foundation**: `ui/markdown.js` token parser + DOM renderer for GFM subset, code blocks
   with copy, safe links/image rules, XSS/literal-text tests, catalog keys, streaming incremental
   update; replace plain assistant `<p>` and plain user/note text where appropriate.
2. **Structured turn model**: host/app projection and stream events for blocks, reasoning, tool
   lifecycle, timing; `ui/conversation-model.js` grouping; render turn process disclosure, reasoning
   rows, tool rows with states; keep history/restore/compaction/accessibility green.
3. **Tool cards and polish**: specialized read/search/diff/terminal/web cards, live status and
   elapsed time, file/URL gestures, copy/branch actions, truncation/deep links, optional verbose
   presentation mode.
4. **Deferred**: math/KaTeX, syntax highlighting, image galleries/attachments, trajectory inspect.

Each slice must land with fixtures/tests (streaming snapshots, malformed Markdown, XSS corpus,
tool-state transitions, turn fold/expand, stale/closed events) and English docs/acceptance notes.
