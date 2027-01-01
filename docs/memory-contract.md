# Local memory contract

Soma keeps retained memory separate from transient conversation context behind the
`agent_core::memory::MemoryStore` port. Phase 1 establishes the durable entry model,
SQLite FTS5 retrieval, candidate confirmation, and bounded runtime context injection. The
first product scenario is travel planning and in-trip management, but the Phase 1 entry model
is scenario-neutral and leaves the structured Trip Dossier for Phase 2.

Conversation messages and compaction checkpoints are short-term context. They remain available
to the active Session and context governor. Long-term memory extraction runs as a durable,
asynchronous maintenance job after a checkpoint is committed, so the current turn does not wait
for extraction and does not use a memory created by that same job.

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
- **Supersession:** `supersedes_id` points to an older entry. A low-risk replacement marks that
  older entry `superseded` immediately, while an uncertain replacement does so when confirmed.
  Self-supersession is rejected.
- **User control and sync readiness:** `pinned`, `origin_device_id`, and a monotonically
  increasing `revision` are persisted. Schema v14 adds the gated outbox, change log, tombstone,
  and conflict-resolution foundation described under [Multi-device sync](#multi-device-sync);
  schema v15 adds the durable memory maintenance queue with idempotent Agent/checkpoint keys,
  retry state, and bounded summary snapshots.

Old JSON rows without the new fields deserialize with defaults (`global`, `active`, confidence
`1.0`, no expiry, unpinned, revision `0`), so databases created before schema v9 remain readable
without rewriting their payloads.

## Capture and confirmation policy

Raw prompts, model responses, Skill content, and tool results are not stored verbatim as durable
memory. The application exposes explicit saves plus bounded, policy-limited inference:

All three write paths share `MemoryDraft` (`agent_did`, kind, content, provenance, source
reference, scope, sensitivity, timestamp) and a single `MemoryService::capture` / `propose` /
`write` API instead of combinatorial scoped/sensitivity methods. Public tools, IPC, and UI use
the addressable scopes `global`, `project`, and `trip` (`MemoryScopeKind::is_addressable`);
`session` remains internal/local-only storage vocabulary and is rejected by public entry points.

1. **Explicit user save** (`memory_capture`) creates an active, user-authored entry; Tauri/UI
   accept structured kind, scope, sensitivity (`normal`/`sensitive`/`secret_ref`), and opaque
   `source_ref` fields (required by core for `secret_ref`).
2. **Model proposal** (`memory_propose`, action `memory.write`) automatically activates clear,
   low-risk preference, constraint, and past-trip-insight entries with provenance
   `agent_inferred`. Uncertain, sensitive, and higher-impact proposals remain `candidate` entries
   for the optional `memory_confirm`/`memory_dismiss` review surface. Candidates are excluded
   from search and model context until confirmed (`memory_confirm`) or dismissed
   (`memory_dismiss`, which archives the entry). Confirmation changes provenance to
   `agent_confirmed` and applies supersession.
3. **Explicit remember** (`memory_write`, action `memory.write`) creates an active entry and is
   reserved for cases where the user explicitly asks Soma to remember something or confirms a
   fact. The tool description states this boundary; the host still enforces the policy rule,
   audit, and dispatch journal.

Invalid lifecycle transitions fail with a stable error (`memory_invalid_transition` at IPC) and
missing entries fail with `memory_not_found`. Deletion remains a physical agent-scoped delete.
Automatic extraction from compaction summaries activates the same low-risk categories and leaves
uncertain facts in the review state. Background consolidation runs automatically within its
bounded item budget.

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
candidate review surface and runtime profile selection. `MemoryRetrievalService` is the shared
application retrieval entry point: query paths share query bounds/embedder behavior, and
`select_profile_items` owns the deterministic profile filter/order used by the service and
context assembly.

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
deletes matching entries or all entries for the active agent. The Memory pane provides structured
scope options from `memory_scope_options` (all/global plus the agent's projects and trips, without
client-side `kind:id` parsing or a 50-trip truncation), an **Export** download, and a two-click
**Forget all/Forget scope** confirmation; the selected scope applies to search, export, forget,
capture, and pending candidate display. Capture exposes kind, scope, sensitivity, and secret
reference fields. Candidate items show sensitivity labels and inspect shows sensitivity,
redaction, last-used, and use-count metadata. Export and forget never cross `agent_did` boundaries
and never bypass local storage ownership.

## Retrieval, usage feedback, and hybrid ranking

`memory_get` is a read-only built-in tool (action `memory.read`, resource `memory/entry`) that
reads one active, valid entry by `memory_id`, returns bounded fields with untrusted redacted
content, and records `last_used_at`/`use_count` without changing `revision` or `updated_at`.
Unknown, cross-agent, archived/candidate, or expired entries return `memory_not_found`.

`MemoryQuery` supports optional `scope_kind`/`scope_id`, `kind`, `status` (default active), and
validity at `as_of`. `memory_search` exposes optional scope/kind filters while active-only and
candidate/archived/superseded/expired exclusions remain enforced.

Hybrid retrieval is opt-in through `AgentLoopConfig.memory_embedder` (an `Arc<dyn MemoryEmbedder>`
port defaulting to `None`) and is applied consistently by `MemoryRetrievalService` for tools, the
query-recall hook, and host search. The local SQLite adapter stores per-entry vectors in the schema v12
`memory_embeddings` table (cascade-deleted with the entry) and falls back to FTS5/literal search
when no embedder is configured or embedding fails. When embeddings succeed, results rank by a
weighted blend of lexical match, cosine similarity, confidence, recency, and pinning with stable
tie-breaking; without embeddings the existing lexical ordering is preserved.

## Automatic candidate extraction and consolidation

When `AgentLoopConfig.memory_extraction_enabled` is enabled (desktop host enables it; default
`false` for deterministic headless callers), a committed compaction checkpoint runs a bounded
extraction pass over its summary. Low-risk preference, constraint, and past-trip-insight results
become active after redaction and validation. Uncertain facts remain candidates for the optional
review surface. An optional `memory_extractor` port is used when configured;
an unavailable/failing extractor falls back to deterministic offline extraction. The extractor
recognizes durable preference/constraint/fact/past-trip-insight cues (English and Chinese),
strips leading user prefixes, parses optional `until YYYY-MM-DD` validity hints, and creates at
most `max_extracted_memory_candidates` (default 5, range 1–10) entries with `agent_inferred`
provenance, source reference `compaction:<checkpoint_id>`, confidence 0.55, and secret redaction.
Low-risk entries activate automatically. Uncertain facts remain candidates. An identical
active/candidate content is skipped idempotently, while high token similarity (Jaccard ≥ 0.6)
against an active entry produces a replacement referencing `supersedes_id`. When the replacement
passes the low-risk automatic-memory policy, it becomes active and the older entry is marked
`superseded` in the same maintenance pass. Entries that remain uncertain or sensitive stay
candidates and only supersede the older entry after confirmation.

After extraction, bounded `MemoryService::consolidate` maintenance archives expired entries and
lower-ranked duplicate entries (same scope and normalized content), keeps pinned/higher-confidence
user-authored entries, and applies a one-time confidence floor of 0.7 to stale (>90 days)
unpinned active entries. Runs are idempotent within the configured item budget.

## Multi-device sync

Memory is shared across devices under one `agent_did`; each device is a local SQLite replica and
the relay only stores opaque ciphertext envelopes. The memory-side protocol lives in
`agent_core::memory` ports and `agent_app::memory_sync::MemorySyncService`:

- **Selective sync:** only `user_authored` and `agent_confirmed` entries in `global` scope,
  status `active`/`archived`/`superseded`, and sensitivity `normal`/`sensitive` are eligible.
  Candidates, `project`/`trip`/`session`-scoped entries, `secret_ref` entries,
  imported/tool/inferred provenance, and local `last_used_at`/`use_count` updates never enter
  the change log or outbox. Project and trip containers do not have a sync model yet, so their
  scoped memories stay local until containers sync. When an eligible entry leaves the sync set
  (for example sensitivity becomes `secret_ref`), a tombstone change withdraws the remote copy
  while the local entry remains.
- **Gated outbox and activation:** SQLite schema v14 keeps the v13 `memory_sync_changes`,
  `memory_sync_outbox`, `memory_sync_state`, and `memory_sync_tombstones` tables, adds
  `memory_sync_enabled`, and derives `memory_items.sync_eligible` as a virtual generated column.
  Triggers check that column and the per-agent enabled row, so ordinary writes do not accumulate
  unreachable sync logs before the M4 runtime is wired. `MemorySyncStore::enable_sync` (called
  by `MemorySyncService`) enables the agent once and backfills current eligible entries; the v14
  migration drops the old ungated triggers and clears unreachable v13 logs/state. Pending outbox
  rows are only marked acknowledged after transport push succeeds, so failed pushes retry on the
  next bounded sync pass (`SYNC_BATCH_LIMIT` = 100).
- **Conflict resolution:** each `MemorySyncDocument` carries `memory_id`, `agent_did`,
  `revision`, `origin_device_id`, `updated_at`, an optional `deleted_at`, and either the full
  item or no item for a tombstone. Replicas keep the deterministic total-order winner
  `(updated_at, deleted_at.is_some(), revision, origin_device_id, memory_id)`: newer timestamps
  win, deletions win same-timestamp ties, then revision/device/ID break ties. The policy is
  symmetric and idempotent, so duplicate delivery and replay never resurrect a deleted entry;
  no automatic merge is unsafe for an individual memory entry.
- **Encryption and revocation:** `MemorySyncCipher` and `MemorySyncTransport` are injected
  ports. `MemorySyncEnvelope` carries only `agent_did`, `origin_device_id`, and ciphertext;
  `MemorySyncDocument.validate()` and service checks reject mismatched IDs, ineligible entries,
  and malformed payloads. `DeviceRevoked` fails closed for push/pull; a missing device key fails
  before any item is stored or cursor advanced. Applying a remote document removes only the
  local trigger rows created by that transaction (echo rows), never advancing the local
  `last_change_seq` watermark; the pull cursor advances once only after the entire pulled batch
  is processed, so partial failures retry from the previous cursor.
- **Agent isolation:** change logs, outbox rows, cursors, tombstones, and conflict lookups are
  keyed by `agent_did`; cross-agent envelopes are skipped or rejected and cannot mutate another
  agent's replica.

The deterministic integration tests use two or more SQLite replicas, a fake relay, and a fake
test cipher with fixed clocks; no network, real credentials, or production cryptography are
involved. Production device pairing, key exchange, E2EE relay transport, revocation grants, and
background scheduling remain the M4 (#50) boundary and plug into these ports. See
[memory-sync tests](../crates/infra/tests/memory_sync.rs).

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
excluded. Profile injection is controlled independently by
`AgentLoopConfig.memory_profile_enabled` (default `false`; desktop enables it). Query recall is
controlled by `AgentLoopConfig.memory_recall_enabled` (default `false`; desktop enables it).

`memory_recall_enabled` registers the built-in `memory-context` hook at `ContextAssemble`, which
searches active memory for the current user message (same 512-byte query bound as
`memory_search`, up to `max_memory_results` hits) and appends them as a separate
`<hook-context source="memory">` tagged user message placed after `<runtime-context>` and before
the conversation messages. The two blocks are distinct: `<memory-profile>` is the stable profile
of confirmed facts, `<hook-context>` is query-relevant retrieval that may also surface notes and
knowledge entries. Search failures are fail-open: the turn proceeds without the block and records
a failed hook run (`hook_failed`). Hits are bounded to 400 bytes per item and 2048 bytes total and
never enter the system prompt, tool list, or skill summaries. See [hook system](hook-system.md).

## User boundary and migration

The desktop Memory pane keeps the review surface optional. It lists only uncertain or sensitive
entries with Confirm and Dismiss actions (`memory_candidates`, `memory_confirm`,
`memory_dismiss`), searches active entries, and shows
status, scope, confidence, validity, source, and timestamps on inspect. All memory surfaces are
scoped by `agent_did`; cross-agent search, inspect, confirmation, and deletion return not found.

Memory and conversation storage share the [local database lifecycle](architecture.md#local-conversation-and-execution-storage).
Schema migrations are additive: v9 retains `memory_items` and backfills `memory_fts`, v12 adds
`memory_embeddings`, v13 adds the memory sync tables/triggers and backfills existing eligible
entries, v14 adds the generated eligibility column, enabled switch, and gated triggers, and v15
adds the durable maintenance queue. Each migration runs atomically with schema version
advancement. Maintenance jobs resume from the same database after a host restart.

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
- **Phase 3:** production embedding configuration and richer freshness/conflict workflows.
- **Phase 4:** memory-side sync outbox, tombstones, selective sync, and deterministic conflict
  resolution are delivered in schema v14 (#282/#317); production device pairing, E2EE key
  exchange, relay transport, and background scheduling depend on M4 device pairing and
  encrypted sync
  foundation (#50). The shared memory model remains keyed by `agent_did` with no PC/mobile store
  split.
