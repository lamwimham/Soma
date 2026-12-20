# Agent core contracts

`AgentDid` is the string key for `AgentIdentity.agent_did` in the ERD. It validates the syntax of a bare DID and preserves its exact spelling. DID resolution and verification of controller ownership belong to the identity boundary. `UserId`, `DeviceId`, and `TaskId` are distinct UUID types that serialize as UUID strings in JSON. An adapter or the host supplies each identifier in its own role. An identifier alone conveys no authorization. [Workspace architecture](../../docs/architecture.md)

A desktop task starts `pending`. It can move to `running` and then to `done` or `failed`. The final two states are terminal. The application handles retries and duplicate delivery explicitly. JSON encodes `TaskStatus` with the ERD strings `pending`, `running`, `done`, and `failed`.

Treat emitted identifier shapes and status names as compatibility boundaries. Add fixtures for changes and document how existing consumers handle new values before emitting them. These types can be used with or without a storage or transport adapter.

Memory contracts follow the same boundary. `MemoryItem` carries an Agent DID, kind, provenance, optional source reference, and UTC timestamps. `MemoryStore` receives the active Agent DID on every operation, so adapters can enforce tenant isolation before returning data. Search is bounded by `MAX_MEMORY_QUERY_LIMIT` and remains independent of SQLite, FTS, or vector implementations. See [`docs/memory-contract.md`](../../docs/memory-contract.md).

## Model provider contract

`agent_core::model` defines provider-neutral request, response, message, tool, and error types. A request carries ordered `messages` and the `tools` available for this turn. A message has a `role` (`system`, `user`, `assistant`, or `tool`), a `text` string, an optional `tool_call_id`, and zero or more structured `tool_calls`. Each call has a stable `call_id`, a tool `name`, and JSON `arguments`. A response carries `text`, zero or more `tool_calls`, and a `stop_reason`.

The wire keys are `messages`, `tools`, `role`, `text`, `tool_call_id`, `tool_calls`, `call_id`, `name`, `description`, `input_schema`, `arguments`, `stop_reason`, `code`, and `details`. Treat them as compatibility boundaries and add fixture coverage before changing them. See the [compatibility fixture](tests/fixtures/model-contract-v1.json).

When no tools are available, `tools`, `tool_calls`, and `tool_call_id` are omitted, `text` is always serialized, and `stop_reason` defaults to `end_turn` and is omitted. A text-only request therefore remains `{"messages":[{"role":"user","text":"Hello"}]}` and a text-only response remains `{"text":"Welcome"}`. New fields are additive, defaulted, and omitted when empty so older consumers can ignore them. The `ModelStopReason` values are `end_turn`, `tool_calls`, `max_tokens`, and `content_filter`.

`ModelProvider::supports_tool_calls` defaults to `false`, so text-only adapters need no change. A provider that reports the capability must return only complete calls: the application validates call IDs, names, argument objects, duplicates, and the stop reason before returning a response. Provider-specific protocol structures and argument-string parsing belong to `agent-infra`; core never holds vendor types or parses transport payloads. Assistant text is data and never becomes executable arguments.

## Security action contract

An `ActionProposal` accepts only a stable action ID such as `model.invoke`. The host supplies `ActionFacts` from its authenticated session, task, action catalog, endpoint and artifact configuration, and active policy. Facts identify the owner, agent, device, task, request, and attempt. They also include the resource and its owning agent, data scope, destination, optional plugin identity and SHA-256 artifact digest, and a nonzero policy revision. Preparation establishes one action for policy, approval, and execution to reference. Policy evaluation must still decide whether that action may proceed.

Version 1 hashes the compact UTF-8 JSON array `["soma.prepared_action",1,facts,parameters]` with SHA-256. Fact fields use the order in the [compatibility fixture](tests/fixtures/security-contract-v1.json). Parameter object keys are sorted recursively in Rust string order. Array order, string content, and JSON value types are preserved. HTTPS endpoints use the normalized URL serialization, with credentials, queries, and fragments rejected. Artifact digests use lowercase hexadecimal. An operation with effectful query values includes them in its validated parameters. Presentation strings and locale stay outside the action. A new request or execution attempt needs a new binding.

`ActionBinding` serializes as an object with numeric `version` and lowercase hexadecimal `sha256`. Approval and execution share the same immutable `PreparedAction`. An incompatible change to the encoded input or to its normalization needs a new binding version. Consumers must reject binding versions they do not support. Facts and parameters may contain private data. Keep them out of general diagnostic and audit output. Audit code should select the permitted identifiers and structured outcome fields.

The stable decision codes are `allow`, `require_approval`, and `deny`. `PolicyReason` codes describe the policy outcome, including `allowed_by_policy`, `approval_required_by_policy`, `cross_agent_resource`, `destination_not_allowed`, `explicit_deny`, and `user_operation_required`. The fixture lists the full initial vocabulary. The policy evaluator assigns these reasons when it makes a decision.

`ActionPreparationError` uses `invalid_action_id`, `route_mismatch`, `invalid_resource`, `invalid_destination`, `invalid_plugin`, `invalid_parameters`, or `encoding_failed`. Use these codes to select localized copy. Keep provider diagnostics, private payloads, and credentials out of error details. Preserve published code meanings and use an explicit compatibility update before emitting codes an existing consumer cannot read.

## Audit contract

`agent_core::audit` owns the local security event vocabulary, the versioned record format, and
the append-only sink and query/verification ports. Events carry only stable references: owner,
agent DID, optional device and task, correlation IDs, the action binding digest, and a typed
body with stable decision and result codes. They never carry prompts, request bodies, provider
payloads, credential material, or free-form text.

Records form a SHA-256 hash chain with domain-separated canonical input
(`soma.audit.record.v1`). Verification detects modified, removed, inserted, or reordered local
records and, against a trusted checkpoint held outside the database, truncation or a rewritten
prefix. Without a checkpoint, a full local rewrite cannot be ruled out. Implementations live in
`agent-infra`; the append/query/verify behavior and its limits are recorded in
[`docs/audit-log.md`](../../docs/audit-log.md). `AuditLifecycle` adds the host-only retention
status and whole-chain erase operations; retention thresholds, export format, and verification
limits are recorded in [`docs/audit-retention.md`](../../docs/audit-retention.md).

## Grant store port

Only a `VerifiedApproval` can be wrapped in `GrantIssuance`. Its constructor checks the approval's action digest against a fresh `GrantAccess`. The store activates a nonzero policy revision before any grant operation. Issue finalizes the approval nonce and execution attempt in one transaction. Consume accepts only a freshly evaluated L2 approval-required decision for the same action. It permits up to the positive bounded use count signed into the challenge. The default L2 challenge requests one use.

Stores must persist the owner, agent, device, task, request and attempt IDs, action, resource, plugin identity and artifact when applicable, policy revision, binding version and digest, approval evidence reference, nonce, expiry, remaining count, and revocation. The caller's host has already verified identity and subject trust. The store rechecks current policy revision, binding, local device/artifact revocation, expiry, and remaining uses at consumption. The stable grant errors are `scope_mismatch`, `stale_policy`, `already_issued`, `grant_not_found`, `expired`, `revoked`, `exhausted`, `clock_unavailable`, and `storage_unavailable`. Export, transfer, and multi-device revocation remain outside this local port.

## Credential boundary port

`CredentialScope` binds an opaque credential reference to an owner, Agent DID, action, provider, exact HTTPS destination, and validity interval. `CredentialSecret` is accepted only by host-operated vault writes. It has no serde implementation, redacts its debug output, and zeroizes its bytes when dropped. `CredentialReference` serializes only its opaque UUID. The host restores a persisted ID through `CredentialCatalog::load_reference`, which supplies the trusted scope metadata from the catalog.

`CredentialProxy` takes the immutable prepared action, a fresh policy evaluation, a scoped reference, and a local L2 grant. Its result contains only the provider response and a safe status. It never returns credential material. The host-side connector checks the credential catalog for scope and revocation, then resolves bytes from a separate secret vault only after grant consumption. It checks the catalog again before sending. Denials, expired scopes, scope mismatches, and revoked catalog entries do not read secret bytes. Credential storage implementations must atomically replace and revoke records. OS-protected vault adapters and real provider transports remain M2 work. [Desktop security decisions](../../docs/desktop-security.md#credential-vault-and-authorized-outbound-boundary)
