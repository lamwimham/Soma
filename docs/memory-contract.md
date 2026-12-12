# Local memory contract

M2 starts with explicit local memory behind a storage/search port. This contract keeps memory separate from transient conversation context and leaves SQLite FTS, vector search, or another local index replaceable.

## Capture policy

Only `user_authored`, `agent_confirmed`, or `imported` items become durable memory. Raw prompts, model responses, Skill content, and tool results remain transient unless a user-facing flow explicitly confirms them. Each item carries `agent_did`, a `MemoryKind` (`fact`, `preference`, or `knowledge`), provenance, an optional source reference, and UTC timestamps.

## Query and ownership

Every store operation receives the active `agent_did`. The adapter must enforce this predicate before returning, updating, or deleting a row. `MemoryQuery` rejects blank text and limits each request to at most 100 results. `MemoryMatch` includes the stored item and a backend-provided relevance score.

The first M2 implementation will use a local SQLite adapter with a deterministic text-search path. The `MemoryStore` port remains independent of that choice so a later vector or embedding index can replace the retrieval backend without changing application contracts. Search results retain source references for inspection and explanation.

## User boundary and migration

The application exposes inspect and delete operations for user-confirmed memory. Deletion is agent-scoped and must not affect another Agent identity. Schema migrations preserve `agent_did`, provenance, source references, and UTC timestamps. Interrupted migrations or writes fail without exposing partial memory to a query.
