# Agent core contracts

`AgentDid` is the string key for `AgentIdentity.agent_did` in the ERD. It validates the syntax of a bare DID and preserves its exact spelling. DID resolution and verification of controller ownership belong to the identity boundary. `UserId`, `DeviceId`, and `TaskId` are distinct UUID types that serialize as UUID strings in JSON. An adapter or the host supplies each identifier in its own role. An identifier alone conveys no authorization. [Workspace architecture](../../docs/architecture.md)

A desktop task starts `pending`. It can move to `running` and then to `done` or `failed`. The final two states are terminal. The application handles retries and duplicate delivery explicitly. JSON encodes `TaskStatus` with the ERD strings `pending`, `running`, `done`, and `failed`.

Treat emitted identifier shapes and status names as compatibility boundaries. Add fixtures for changes and document how existing consumers handle new values before emitting them. These types can be used with or without a storage or transport adapter.

Memory contracts follow the same boundary. `MemoryItem` carries an Agent DID, kind, provenance, optional source reference, and UTC timestamps. `MemoryStore` receives the active Agent DID on every operation, so adapters can enforce tenant isolation before returning data. Search is bounded by `MAX_MEMORY_QUERY_LIMIT` and remains independent of SQLite, FTS, or vector implementations. See [`docs/memory-contract.md`](../../docs/memory-contract.md).
