# Agent application contracts

The first conversation workflow calls `generate_reply` using an injected `agent_core::model::ModelProvider`. The host supplies the agent, device, and task references in `ModelContext`. The context is an internal domain value and has no wire representation. The host authorizes the outbound action before entering the use case. The adapter selects what is sent to a provider and maps transport or credential failures to the public errors. [Desktop security decisions](../../docs/desktop-security.md)

`ModelRequest` carries ordered `messages` and the request-scoped `tools` available for this turn. The application supplies the trusted conversation history. A message has a provider-neutral `role` (`system`, `user`, `assistant`, or `tool`), `text`, an optional `tool_call_id`, and zero or more structured `tool_calls`. An assistant message that carries tool calls may have empty text. A tool result must correlate to a tool call from an earlier assistant message. A successful `ModelResponse` carries `text`, zero or more tool calls, and a stop reason.

`generate_reply` validates message roles, tool definitions, and call/result correlation before invoking the provider. When the request offers tools but the provider does not report support through `supports_tool_calls`, it returns `unsupported_capability` without calling the provider. It also validates responses: call IDs and names must be non-empty and unique, arguments must be JSON objects, and the stop reason must agree with the calls, so truncated or incomplete call sets are rejected. Assistant text is never parsed into arguments. Requests with no messages or a whitespace-only message return `invalid_request` without calling the provider.

| Error code | Details |
| --- | --- |
| `invalid_request` | `reason` is `missing_messages`, `empty_message`, `empty_tool_name`, `duplicate_tool_name`, `invalid_tool_schema`, `missing_tool_call_id`, `unexpected_tool_call_id`, or `uncorrelated_tool_result`. All reasons except `missing_messages` include a zero-based `index`. |
| `invalid_response` | `reason` is `malformed_protocol`, `unsupported_stop_reason`, `empty_call_id`, `empty_tool_name`, `malformed_arguments`, `non_object_arguments`, `duplicate_call_id`, `missing_tool_calls`, `unexpected_tool_calls`, or `truncated_tool_calls`. Indexed reasons include a zero-based `index`. |
| `provider_unavailable` | Omitted |
| `credential_unavailable` | Omitted |
| `unsupported_capability` | Omitted. Returned before calling a provider that does not support the offered tools. |

Treat these JSON shapes, role names, and error codes as compatibility boundaries. Preserve them for existing callers and add compatibility coverage before changing the contract. UI copy is localized using codes and safe structured details. Transport status text, secrets, and provider payloads remain outside the error.

The application memory service accepts an injected `MemoryStore`. It performs explicit capture, agent-scoped search, inspection, and deletion. It does not promote ordinary prompts, model responses, Skill content, or tool results to durable memory without an explicit provenance decision. See [`docs/memory-contract.md`](../../docs/memory-contract.md).

`prepare_action` checks the proposal against the trusted route and binds the host's validated parameter object. Validate raw input in the operation's schema before passing it as a JSON value. Reject duplicate fields and invalid or ambiguous values during decoding, before conversion to a JSON object can lose that information. The schema should represent values requiring exact precision in a lossless form and resolve any execution defaults before binding. Approval previews and adapters use the prepared facts and parameters. If the operation changes, prepare it again and obtain a fresh decision and any required approval. [Security action contract](../core/README.md#security-action-contract)

The application flow verifies an approval before passing its private, non-cloneable issuance value to `issue_grant`. The use case matches that value to the same prepared action and current policy. `consume_grant` then performs a new policy check and atomically reserves one permitted execution against that action. The dispatcher may execute a side effect only after consumption returns success. Treat an uncertain or failed consume as denied, including after process restart.

Credentialed outbound requests go through `execute_credentialed_action`. The application provides a scoped opaque reference and the same prepared action, current policy, and local grant. It never receives secret material from the vault. A failed credential lookup consumes the single-use grant, so retrying needs a new approval. Provider-specific parsing and the OS-protected vault remain M2 integrations.
