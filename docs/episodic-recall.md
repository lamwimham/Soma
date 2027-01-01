# Episodic recall

Phase 1.5 adds read-only recall over committed conversation history and compaction
checkpoints without mixing it with long-term profile memory.

## Index and schema

Schema v11 adds the `session_fts` FTS5 table (`unicode61` tokenizer) plus triggers that maintain
it for committed `conversation_messages.text` and `compaction_checkpoints.summary`. Message rows
use their positive `message_id` as FTS rowid; checkpoint rows use `-seq`; the v10→v11 migration
backfills existing rows. Provider reasoning lives in ordered assistant blocks and is never indexed,
and raw tool call arguments/outcomes are excluded. Search combines FTS term matching (quoted to
avoid operator injection) with the literal substring fallback used by memory search, so Unicode
and punctuation queries still work.

Search results are scoped by `agent_did` and optionally by `conversation_id` or the conversation's
`project_id`. Message hits include their conversation, message ID, role, created timestamp, a
bounded plain snippet, and a `shadowed` flag when a compaction checkpoint hides the message from
active model context. Compaction does not remove history from recall: shadowed messages remain
searchable and retrievable, and checkpoint summaries are separate hits with their checkpoint ID.
Cross-agent lookup returns not found/empty.

## Ports and use cases

`agent-core::recall` owns the recall domain types (`SessionSearchQuery`, `SessionSearchHit`,
`SessionEntry`, `SessionHitKind`), query bounds/validation (`MAX_SESSION_SEARCH_LIMIT`,
`MAX_SESSION_QUERY_BYTES`), and the `SessionRecallStore` port. `agent-infra`'s SQLite adapter
implements that port; `agent-app::session_recall::SessionRecallService` is the application use
case. The host session tool only parses typed local arguments and calls the service, so host and
future clients share the same recall boundary and limits.

## Tools

Two read-only host tools share action `session.read` / resource `session/history` through the M1
policy, audit, and dispatch path:

- `session_search` (`query`, optional `limit` 1–20 default 5, optional `conversation_id`,
  optional `project_id`) returns bounded `matches` with kind (`message`/`checkpoint`), citation
  IDs, snippet, timestamp, and shadowed flag.
- `session_get` (`conversation_id`, exactly one of `message_id` or `checkpoint_id`) returns the
  stored message text or checkpoint summary, truncated to 8 KiB with a `truncated` flag.
  Unknown or cross-agent references fail with `session_entry_not_found`.

All recalled text is untrusted reference data: it is returned in tool results, never inserted into
the system prompt, and carries no authority.

## Tests

`crates/infra/tests/episodic_recall.rs` covers FTS/literal/Unicode queries, word-order matching,
compaction shadowing and checkpoint hits, conversation/project filters, cross-agent isolation,
reference limits, reasoning exclusion, and v10→v11 backfill. Host tests cover tool execution,
missing/cross-agent references, and policy denial. `SessionRecallService` contract coverage
verifies search/entry use cases and query validation through the core port.
