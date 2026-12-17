# Local memory contract

M2 starts with explicit local memory behind a storage/search port. This contract keeps memory separate from transient conversation context and leaves SQLite FTS, vector search, or another local index replaceable.

## Capture policy

Only `user_authored`, `agent_confirmed`, or `imported` items become durable memory. Raw prompts, model responses, Skill content, and tool results remain transient unless a user-facing flow explicitly confirms them. Each item carries `agent_did`, a `MemoryKind` (`fact`, `preference`, or `knowledge`), provenance, an optional source reference, and UTC timestamps.

## Query and ownership

Every store operation receives the active `agent_did`. The adapter must enforce this predicate before returning, updating, or deleting a row. `MemoryQuery` rejects blank text and limits each request to at most 100 results. `MemoryMatch` includes the stored item and a backend-provided relevance score.

The built-in `SqliteAgentStore` adapter in `agent-infra` implements `MemoryStore`. It trims the query and matches a literal substring within the active Agent's retained content. Matching ignores ASCII letter case and preserves other Unicode characters. Matches have equal relevance and sort by most recently updated first, then ascending memory UUID. A scoped index supplies that order. Text matching can scan the active Agent's retained items. Search results preserve the source reference for inspection.

## User boundary and migration

The application exposes inspect and delete operations for user-confirmed memory. The SQLite key includes `agent_did` and the memory UUID. The stored payload preserves provenance, source references, and UTC timestamps. Memory and conversation storage share the [local database lifecycle](architecture.md#local-conversation-and-execution-storage).
