# Agent application contracts

The agent loop calls a crate-private provider dispatch after the host authorizer permits the outbound request. Hosts must not call the provider seam directly; sensitive effects go through the authorization gateway below. The host supplies the agent, device, and task references in `ModelContext`. The context is an internal domain value and has no wire representation. The host authorizes the outbound action before entering the use case. The adapter selects what is sent to a provider and maps transport or credential failures to the public errors. [Desktop security decisions](../../docs/desktop-security.md)

`ModelRequest` carries ordered `messages` and the request-scoped `tools` available for this turn. The application supplies the trusted conversation history. A message has a provider-neutral `role` (`system`, `user`, `assistant`, or `tool`), `text`, an optional `tool_call_id`, and zero or more structured `tool_calls`. An assistant message that carries tool calls may have empty text. A tool result must correlate to a tool call from an earlier assistant message. A successful `ModelResponse` carries `text`, zero or more tool calls, and a stop reason.

The provider dispatch validates message roles, tool definitions, and call/result correlation before invoking the provider. When the request offers tools but the provider does not report support through `supports_tool_calls`, it returns `unsupported_capability` without calling the provider. It also validates responses: call IDs and names must be non-empty and unique, arguments must be JSON objects, and the stop reason must agree with the calls, so truncated or incomplete call sets are rejected. Assistant text is never parsed into arguments. Requests with no messages or a whitespace-only message return `invalid_request` without calling the provider.

| Error code | Details |
| --- | --- |
| `invalid_request` | `reason` is `missing_messages`, `empty_message`, `empty_tool_name`, `duplicate_tool_name`, `invalid_tool_schema`, `missing_tool_call_id`, `unexpected_tool_call_id`, or `uncorrelated_tool_result`. All reasons except `missing_messages` include a zero-based `index`. |
| `invalid_response` | `reason` is `malformed_protocol`, `unsupported_stop_reason`, `empty_call_id`, `empty_tool_name`, `malformed_arguments`, `non_object_arguments`, `duplicate_call_id`, `missing_tool_calls`, `unexpected_tool_calls`, or `truncated_tool_calls`. Indexed reasons include a zero-based `index`. |
| `provider_unavailable` | Omitted |
| `credential_unavailable` | Omitted |
| `unsupported_capability` | Omitted. Returned before calling a provider that does not support the offered tools. |

Treat these JSON shapes, role names, and error codes as compatibility boundaries. Preserve them for existing callers and add compatibility coverage before changing the contract. UI copy is localized using codes and safe structured details. Transport status text, secrets, and provider payloads remain outside the error.

## Agent loop

`AgentLoop::run_turn` drives one headless turn: it admits the request through `ConversationStore`, delegates request context assembly to `ContextManager`, asks `ModelProvider` for output, executes allowed read-only built-in tools, commits one atomic tool step, and repeats until the model replies. Every committed assistant call has a paired result, so a crash or retry resumes from committed state instead of replaying effects.

`ContextManager` in `context.rs` owns per-request context assembly. It reads scoped history, keeps the turn input and each assistant call/result group atomic, and composes the system message from host instructions, a short tool-use policy when tools are available, and optional Skill summaries. It only reads history; it does not write storage or grant authority. The effective tool schemas are sent only through the request's `tools` field; the system message does not duplicate the tool list. Both the host instructions and the tool-use policy enforce user-facing replies: answer in the user's language with outcomes, findings, recommendations, and next steps in natural language, without exposing tool or function names, internal identifiers, prompts, schemas, or implementation mechanics.

`AgentLoopConfig` names every budget: model rounds (4), tool calls (8), duplicate-tool retries (3), request bytes (64 KiB), response bytes (32 KiB), tool output bytes (16 KiB), history messages (32), Skill bytes (64 KiB), memory results (5), model call time (30 s), and tool call time (10 s). `validate` rejects zero or out-of-range values. Consecutive identical tool calls (same tool name and canonical JSON arguments) within one Execution are allowed to retry after a retryable error (including non-zero script exit codes and MCP `isError`) up to `max_duplicate_tool_retries` times, then rejected with `duplicate_tool_call`; after a successful result, the immediate same call is rejected. Any intervening different tool call resets the consecutive guard because it may change state; `unknown_outcome` is never retried. The desktop host sets the model-round budget to 100 while this anti-repeat guard remains in force. `ContextManager` measures serialized request bytes deterministically: it drops the Skill summary block first, then the oldest unprotected history segment, always keeping the turn input and the final segment. When tools are available, the short tool-use policy remains part of the system message; the tool schemas themselves are never dropped. If the base request still exceeds the budget, the turn fails closed with `context_budget`.

`AgentAuthorizer` is the narrow outbound port: it is asked once before each model request and once before each tool call. Denied, expired, or revoked tool authorization becomes `permission_denied`; an unavailable authorizer becomes `authorization_unavailable`; neither reaches a handler. A denied model request stops the turn with `model_denied`.

Typed lifecycle hooks attach to `AgentLoop` through `with_hooks`; an empty registry is identity behavior. A hook denial at `UserPromptSubmit` (after admission) or `PreModelCall` (after model authorization, before every provider call including compaction) commits a failed stop and returns `HookDenied { point, code, message, hook_runs }`; hosts map it to the hook's stable code with the `error.hook_denied` message key instead of showing the message. `PreToolUse` denials become a tool error result (`hook_denied` or the hook's stable code) and the turn continues. Observers (`PostToolUse`, `PostModelCall`) record `HookRun` entries and never change outcomes. `ContextAssemble` hooks run after `ContextManager::plan`; they are fail-open and append-only: `insert_untrusted_context` adds a tagged `<hook-context>` user message after background messages and before conversation messages, and any hook error, mutation of the system message/tools/existing messages, or request exceeding `max_request_bytes` is rolled back and recorded as failed. The first built-in `ContextAssemble` consumer is `MemoryContextHook` (`memory-context`), registered only when `AgentLoopConfig::memory_context_enabled` is true (default `false`): it searches memory for the latest non-background user message and appends bounded hits as one `<hook-context source="memory">` message, failing open with `hook_failed` on store errors; `with_hooks` merges it with the caller's chain rather than replacing it. [Hook system](../../docs/hook-system.md)

Built-in tools in this crate are `memory_search` (agent-scoped read) and `load_skill` (lazy Skill body read); the host can register additional tools through the same API, including the desktop workspace-scoped `write_file`. Argument validation follows the advertised JSON schema and rejects unknown keys. Stable tool result codes are `unknown_tool`, `invalid_arguments`, `duplicate_call_id`, `tool_call_limit`, `permission_denied`, `authorization_unavailable`, `hook_denied`, `timeout`, `cancelled`, `not_executed`, `output_too_large`, `tool_failed`, `skill_not_found`, `skill_ambiguous`, `skill_changed`, `skill_too_large`, and `skill_invalid`. Tool result values use snake_case fields. A result larger than the tool output budget is replaced by `output_too_large` without returning the body.

Turn lifecycle: a duplicate request ID replays the existing execution; the same ID with different input returns `request_conflict`; an execution still running returns `execution_in_progress`. Cancellation commits `cancelled`. A model call timeout commits `timed_out` and is terminal. A tool timeout is model-visible instead: the timed-out call records `timeout`, the remaining calls record `not_executed`, the batch is committed, and one final round advertises no tools. Skill bodies are untrusted data: loading a Skill never grants a capability, changes policy, or turns its text into executable code. [M2 runtime baseline](../../docs/m2-performance-baseline.md)

The application memory service accepts an injected `MemoryStore`. It performs explicit capture, agent-scoped search, inspection, and deletion. It does not promote ordinary prompts, model responses, Skill content, or tool results to durable memory without an explicit provenance decision. See [`docs/memory-contract.md`](../../docs/memory-contract.md).

`prepare_action` checks the proposal against the trusted route and binds the host's validated parameter object. Validate raw input in the operation's schema before passing it as a JSON value. Reject duplicate fields and invalid or ambiguous values during decoding, before conversion to a JSON object can lose that information. The schema should represent values requiring exact precision in a lossless form and resolve any execution defaults before binding. Approval previews and adapters use the prepared facts and parameters. If the operation changes, prepare it again and obtain a fresh decision and any required approval. [Security action contract](../core/README.md#security-action-contract)

The application flow verifies an approval before passing its private, non-cloneable issuance value to `issue_grant`. The use case matches that value to the same prepared action and current policy. `consume_grant` then performs a new policy check and atomically reserves one permitted execution against that action. The dispatcher may execute a side effect only after consumption returns success. Treat an uncertain or failed consume as denied, including after process restart.

Credentialed outbound requests go through `execute_credentialed_action`. The application provides a scoped opaque reference and the same prepared action, current policy, and local grant. It never receives secret material from the vault. A failed credential lookup consumes the single-use grant, so retrying needs a new approval. Provider-specific parsing and the OS-protected vault remain M2 integrations.

## Sensitive execution gateway

`AuthorizationGateway` is the single host-facing use case for an action with an external or
privileged effect. The host prepares the action, then calls `authorize` with the trusted subject
trust and any verified plugin facts. `authorize` evaluates the current local policy, appends the
policy-decision audit record, and either returns an `Allow` authorization, returns an
`Authorization` carrying an L2 approval challenge, or denies the action. Denied and L3 actions
never reach an executor.

After trusted user verification, the host calls `execute` with the evidence and an
`EffectExecutor`. `execute` re-evaluates the same action and policy, rejects binding or decision
changes, verifies the evidence against the same challenge, issues and consumes a single-use
grant, appends the mandatory pre-execution audit records, and only then calls the executor.
Approval, grant, or audit failures before dispatch return a typed error with zero executor
calls. A failed consume is terminal: retrying needs a new approval.

`EffectFailure::UnknownOutcome` and `ExecutionError::AuditUnavailableAfterDispatch` mean the
effect may have reached the target. The host must reconcile by request/attempt correlation and
must not automatically retry the side effect. Status, redacted response bytes, and stable error
codes are the only values returned to the host; provider bodies, credentials, and parameters
stay out of errors, diagnostics, and audit records.

### Call-site review

| Entry point | Enforcement | Notes |
| --- | --- | --- |
| Model request inside `AgentLoop` | `AgentAuthorizer::authorize_model_request` before every call; the provider dispatch is crate-private. | The desktop host implements the port with the policy engine and audit sink. The runtime hands this to the gateway/policy composition in #36. |
| Read-only built-in tools (`memory_search`, `load_skill`) | `AgentAuthorizer::authorize_tool_call` before each dispatch; `agent_did` scoping and Skill path/digest checks in the handlers. | No side effects; L1 only. |
| External or credentialed effects | `AuthorizationGateway::execute` plus an `EffectExecutor`. | `execute_credentialed_action` and the host credential boundary remain inner adapters: they recheck policy and consume the grant, and the desktop composition root wraps them as the gateway executor in #36. M3 Wasm/MCP executors implement the same `EffectExecutor` port. |

The desktop composition root (#36) supplies `SqliteGrantStore`, `SqliteAuditLog`, the platform
approval verifier, the current policy document, and the effect executors. No host surface should
call the grant store, credential boundary, or provider adapter directly.

## Audit maintenance

`audit_maintenance` exposes the host-only audit lifecycle: `retention_report` reads the local
record count, oldest timestamp, and storage size and reports whether the configured threshold is
exceeded without deleting anything; `export_audit` first verifies the whole chain, then returns
an Agent-scoped, versioned export document with a chain attestation, and fails closed when the
chain is broken or the export would exceed 10,000 records; `erase_audit` removes the whole local
chain in one transaction and restores the append-only triggers. None of these are Agent tools or
plugin capabilities. See [`docs/audit-retention.md`](../../docs/audit-retention.md).
