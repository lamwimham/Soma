# Agent core contracts

`AgentDid` is the string key for `AgentIdentity.agent_did` in the ERD. It validates the syntax of a bare DID and preserves its exact spelling. DID resolution and verification of controller ownership belong to the identity boundary. `UserId`, `DeviceId`, and `TaskId` are distinct UUID types that serialize as UUID strings in JSON. An adapter or the host supplies each identifier in its own role. An identifier alone conveys no authorization. [Workspace architecture](../../docs/architecture.md)

A desktop task starts `pending`. It can move to `running` and then to `done` or `failed`. The final two states are terminal. The application handles retries and duplicate delivery explicitly. JSON encodes `TaskStatus` with the ERD strings `pending`, `running`, `done`, and `failed`.

Treat emitted identifier shapes and status names as compatibility boundaries. Add fixtures for changes and document how existing consumers handle new values before emitting them. These types can be used with or without a storage or transport adapter.

Memory contracts follow the same boundary. `MemoryItem` carries an Agent DID, kind, provenance, optional source reference, and UTC timestamps. `MemoryStore` receives the active Agent DID on every operation, so adapters can enforce tenant isolation before returning data. Search is bounded by `MAX_MEMORY_QUERY_LIMIT` and remains independent of SQLite, FTS, or vector implementations. See [`docs/memory-contract.md`](../../docs/memory-contract.md).

## Security action contract

An `ActionProposal` accepts only a stable action ID such as `model.invoke`. The host supplies `ActionFacts` from its authenticated session, task, action catalog, endpoint and artifact configuration, and active policy. Facts identify the owner, agent, device, task, request, and attempt. They also include the resource and its owning agent, data scope, destination, optional plugin identity and SHA-256 artifact digest, and a nonzero policy revision. Preparation establishes one action for policy, approval, and execution to reference. Policy evaluation must still decide whether that action may proceed.

Version 1 hashes the compact UTF-8 JSON array `["soma.prepared_action",1,facts,parameters]` with SHA-256. Fact fields use the order in the [compatibility fixture](tests/fixtures/security-contract-v1.json). Parameter object keys are sorted recursively in Rust string order. Array order, string content, and JSON value types are preserved. HTTPS endpoints use the normalized URL serialization, with credentials, queries, and fragments rejected. Artifact digests use lowercase hexadecimal. An operation with effectful query values includes them in its validated parameters. Presentation strings and locale stay outside the action. A new request or execution attempt needs a new binding.

`ActionBinding` serializes as an object with numeric `version` and lowercase hexadecimal `sha256`. Approval and execution share the same immutable `PreparedAction`. An incompatible change to the encoded input or to its normalization needs a new binding version. Consumers must reject binding versions they do not support. Facts and parameters may contain private data. Keep them out of general diagnostic and audit output. Audit code should select the permitted identifiers and structured outcome fields.

The stable decision codes are `allow`, `require_approval`, and `deny`. `PolicyReason` codes describe the policy outcome, including `allowed_by_policy`, `approval_required_by_policy`, `cross_agent_resource`, `destination_not_allowed`, `explicit_deny`, and `user_operation_required`. The fixture lists the full initial vocabulary. The policy evaluator assigns these reasons when it makes a decision.

`ActionPreparationError` uses `invalid_action_id`, `route_mismatch`, `invalid_resource`, `invalid_destination`, `invalid_plugin`, `invalid_parameters`, or `encoding_failed`. Use these codes to select localized copy. Keep provider diagnostics, private payloads, and credentials out of error details. Preserve published code meanings and use an explicit compatibility update before emitting codes an existing consumer cannot read.
