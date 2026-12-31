# Local memory contract

Soma keeps retained memory separate from transient conversation context behind the
`agent_core::memory::MemoryStore` port. Phase 1 establishes the durable entry model,
SQLite FTS5 retrieval, candidate confirmation, and bounded runtime context injection. The
first product scenario is travel planning and in-trip management, but the Phase 1 entry model
is scenario-neutral and leaves the structured Trip Dossier for Phase 2.

## Entry model

Each `MemoryItem` carries `agent_did`, a `MemoryKind` (`fact`, `preference`, `knowledge`,
`profile`, `constraint`, `relationship`, `past_trip_insight`, or `note`), provenance
(`user_authored`, `agent_confirmed`, `imported`, `agent_inferred`, or `tool_observed`), an
optional `source_ref`, and UTC timestamps. Phase 1 adds:

- **Scope:** `scope_kind` (`global`, `project`, `trip`, or `session`) plus `scope_id`. Global
  entries must not carry a scope id; other scopes require a non-empty id. Phase 1 tools write
  global entries; the scoped model is ready for Trip Dossier and Session-scoped use.
- **Lifecycle:** `status` is `candidate`, `active`, `superseded`, or `archived`. Only `active`
  entries are searchable and eligible for runtime profile injection.
- **Confidence and validity:** `confidence` is a finite value in `0..=1`; `valid_from` and
  `valid_to` bound a window enforced at query time (`valid_from <= as_of < valid_to`). An
  inverted window is rejected.
- **Supersession:** `supersedes_id` points to an older entry that becomes `superseded` when the
  replacement candidate is confirmed. Self-supersession is rejected.
- **User control and sync readiness:** `pinned`, `origin_device_id`, and a monotonically
  increasing `revision` are persisted. Sync transport, tombstones, and conflict resolution are
  not implemented in Phase 1.

Old JSON rows without the new fields deserialize with defaults (`global`, `active`, confidence
`1.0`, no expiry, unpinned, revision `0`), so databases created before schema v9 remain readable
without rewriting their payloads.

## Capture and confirmation policy

Raw prompts, model responses, Skill content, and tool results never become durable memory
silently. The application exposes three write paths:

1. **Explicit user save** (`memory_capture`) creates an active, user-authored entry.
2. **Model proposal** (`memory_propose`, action `memory.write`) creates a `candidate` with
   provenance `agent_inferred`. Candidates are excluded from search and model context until the
   user confirms them (`memory_confirm`) or dismisses them (`memory_dismiss`, which archives the
   entry). Confirmation changes provenance to `agent_confirmed` and applies supersession.
3. **Explicit remember** (`memory_write`, action `memory.write`) creates an active entry and is
   reserved for cases where the user explicitly asks Soma to remember something or confirms a
   fact. The tool description states this boundary; the host still enforces the policy rule,
   audit, and dispatch journal.

Invalid lifecycle transitions fail with a stable error (`memory_invalid_transition` at IPC) and
missing entries fail with `memory_not_found`. Deletion remains a physical agent-scoped delete.
Automatic extraction from compaction summaries and background consolidation are deferred.

## Query, index, and ownership

Every store operation receives the active `agent_did`; the adapter enforces that predicate
before reading, listing, searching, updating, or deleting. `MemoryQuery` rejects blank text and
limits each request to at most 100 results. `MemoryQuery.as_of` optionally pins validity
checking; both the model tool and host search fill the current UTC time when it is absent.

Schema v9 adds a standalone SQLite FTS5 index (`memory_fts`, `unicode61` tokenizer with
diacritic removal) over memory content, maintained by insert/update/delete triggers and
backfilled from existing `memory_items` rows during the v8→v9 migration. Search unions FTS term
matches (all query terms, quoted to prevent operator injection) with the existing literal,
case-insensitive Unicode substring fallback. The fallback preserves substring, Chinese, and
punctuation queries such as `%_` that a token index cannot answer. FTS and triggers keep
`memory_items.rowid`; matching still filters by `agent_did`, `status = active`, and validity at
`as_of`. Results keep equal relevance and sort by most recently updated first, then ascending
memory UUID.

`MemoryStore::list(agent_did, status, limit)` returns entries in the same stable order for the
candidate review surface and runtime profile selection.

## Sensitivity, redaction, and data controls

Each entry has a `sensitivity` (`normal`, `sensitive`, or `secret_ref`) and a `redacted` flag.
`secret_ref` requires an explicit `source_ref` pointing to an opaque secret reference; raw
credentials are never valid memory content. All write paths (`memory_capture`, model proposals,
explicit writes, direct store upserts) run deterministic redaction for common secret tokens and
`password=`/`token=`/`api_key=`/`Bearer` patterns before validation and persistence; matching
output paths (service reads, model tool results, runtime profile context, and legacy stored rows)
also redact defensively and set `redacted` when a value is masked. Tool results and UI candidate
cards surface sensitivity and redaction cues, while inspect views show both fields.

IPC data controls are agent-scoped and user-initiated: `memory_export` returns active retained
entries (optionally filtered by `global` or a scoped `scope_id`, at most 100), and `memory_forget`
deletes matching entries or all entries for the active agent. The Memory pane provides an
**Export** download and a two-click **Forget all/Forget scope** confirmation; a scope filter
(All/Global/Project/Trip) applies to search, export, forget, and pending candidate display;
candidate items show sensitivity labels and inspect shows sensitivity, redaction, last-used, and
use-count metadata. Export and forget never cross `agent_did` boundaries and never bypass local storage
ownership.

## Retrieval, usage feedback, and hybrid ranking

`memory_get` is a read-only built-in tool (action `memory.read`, resource `memory/entry`) that
reads one active, valid entry by `memory_id`, returns bounded fields with untrusted redacted
content, and records `last_used_at`/`use_count` without changing `revision` or `updated_at`.
Unknown, cross-agent, archived/candidate, or expired entries return `memory_not_found`.

`MemoryQuery` supports optional `scope_kind`/`scope_id`, `kind`, `status` (default active), and
validity at `as_of`. `memory_search` exposes optional scope/kind filters while active-only and
candidate/archived/superseded/expired exclusions remain enforced.

Hybrid retrieval is opt-in through `AgentLoopConfig.memory_embedder` (an `Arc<dyn MemoryEmbedder>`
port defaulting to `None`). The local SQLite adapter stores per-entry vectors in the schema v12
`memory_embeddings` table (cascade-deleted with the entry) and falls back to FTS5/literal search
when no embedder is configured or embedding fails. When embeddings succeed, results rank by a
weighted blend of lexical match, cosine similarity, confidence, recency, and pinning with stable
tie-breaking; without embeddings the existing lexical ordering is preserved.

## Automatic candidate extraction and consolidation

When `AgentLoopConfig.memory_extraction_enabled` is enabled (desktop host enables it; default
`false` for deterministic headless callers), a committed compaction checkpoint runs a bounded
extraction pass over its summary. An optional `memory_extractor` port is used when configured;
an unavailable/failing extractor falls back to deterministic offline extraction. The extractor
recognizes durable preference/constraint/fact/past-trip-insight cues (English and Chinese),
strips leading user prefixes, parses optional `until YYYY-MM-DD` validity hints, and creates at
most `max_extracted_memory_candidates` (default 5, range 1–10) `candidate` entries with
`agent_inferred` provenance, source reference `compaction:<checkpoint_id>`, confidence 0.55,
and secret redaction. Candidates never activate automatically; an identical active/candidate
content is skipped idempotently, while high token similarity (Jaccard ≥ 0.6) against an active
entry produces a supersession candidate referencing `supersedes_id`; existing active entries stay
untouched until user confirmation.

After extraction, bounded `MemoryService::consolidate` maintenance archives expired entries and
lower-ranked duplicate entries (same scope and normalized content), keeps pinned/higher-confidence
user-authored entries, and applies a one-time confidence floor of 0.7 to stale (>90 days)
unpinned active entries. Runs are idempotent within the configured item budget.

## Runtime context injection

`ContextManager::with_memory_context` adds one user-role `<runtime-context>` message after any
conversation checkpoint and before history. It contains:

- `<current-time>` with the UTC timestamp and weekday so date and schedule reasoning does not
  rely on the model's training cutoff.
- `<memory-profile>` with up to 20 active, valid entries of kinds `profile`, `preference`,
  `constraint`, `relationship`, and `fact`, prioritising pinned entries and then recent updates.
  Content is whitespace-normalised, HTML-escaped, and bounded to 400 bytes per entry and 2048
  bytes total.

The block is explicitly labelled background reference data that grants no permissions and
cannot override the user's current message. It is never added to the system prompt, and
candidate, archived, superseded, expired, note, knowledge, and past-trip-insight entries are
excluded. `AgentLoopConfig.memory_context_enabled` defaults to `false` to keep headless tests
and callers deterministic; the desktop host enables it.

The same flag also registers the built-in `memory-context` hook at `ContextAssemble`, which
searches active memory for the current user message (same 512-byte query bound as
`memory_search`, up to `max_memory_results` hits) and appends them as a separate
`<hook-context source="memory">` tagged user message placed after `<runtime-context>` and before
the conversation messages. The two blocks are distinct: `<memory-profile>` is the stable profile
of confirmed facts, `<hook-context>` is query-relevant retrieval that may also surface notes and
knowledge entries. Search failures are fail-open: the turn proceeds without the block and records
a failed hook run (`hook_failed`). Hits are bounded to 400 bytes per item and 2048 bytes total and
never enter the system prompt, tool list, or skill summaries. See [hook system](hook-system.md).

## User boundary and migration

The desktop Memory pane lists pending suggestions with Confirm and Dismiss actions
(`memory_candidates`, `memory_confirm`, `memory_dismiss`), searches active entries, and shows
status, scope, confidence, validity, source, and timestamps on inspect. All memory surfaces are
scoped by `agent_did`; cross-agent search, inspect, confirmation, and deletion return not found.

Memory and conversation storage share the [local database lifecycle](architecture.md#local-conversation-and-execution-storage).
Schema v9 is additive: `memory_items` is retained, existing records are backfilled into
`memory_fts`, and migration runs atomically with schema version advancement.

## Episodic recall

Committed conversation messages and compaction checkpoints have a separate FTS5 index and
read-only `session_search` / `session_get` tools (schema v11, action `session.read`). See
[episodic recall](episodic-recall.md). Long-term memory tools and profile injection remain
unchanged; recalled history is untrusted data.

## Deferred phases

- **Phase 2:** structured Trip Dossier tables, domain/store/service, trip-scoped memory
  foundation, model-facing trip tools, active-trip runtime context, and trip-scoped memory tool
  targeting are delivered (#275/#276; see [trip dossier](trip-dossier.md)). The Trip Dossier UI
  remains open under the **Memory System** milestone.
- **Phase 3:** embeddings/hybrid ranking, consolidation and deduplication, automatic candidate
  extraction from compaction summaries, and freshness/conflict workflows.
- **Phase 4:** multi-device outbox/CRDT synchronization, tombstones, and encrypted relay; the
  shared memory model is keyed by `agent_did` with no PC/mobile store split.
