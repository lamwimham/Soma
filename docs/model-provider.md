# Model provider adapter

The first built-in provider adapter lives in `agent-infra::model`. It is a
chat-completions-compatible wire adapter; the transport is injected.

## Layers

```text
agent loop
  -> agent_core::model::ModelProvider (neutral contract)
     -> ChatCompletionsProvider<T> (request encoding + response normalization)
        -> T: ModelTransport (authorized outbound bytes)
           -> M1 credential proxy (grant, scope, secret store, redirect denial)
```

- `ChatCompletionsProvider` owns the provider wire shape: messages, tool definitions,
  assistant tool calls, correlated tool results, and the `finish_reason` mapping. It
  performs request validation before any transport call and never sees credentials.
- `ModelTransport` owns the outbound execution. The production implementation must run
  through the M1 credential boundary: it executes only an authorized endpoint, disables
  redirects, injects the credential inside the proxy, and returns only the response body.
- Failures cross the seam as `ModelTransportError::{Unavailable, CredentialUnavailable}`
  and become the stable neutral errors; provider bodies, credentials, and transport
  details never appear in errors, logs, or audit.

## Invariants

- The adapter is a pure protocol layer: no network, no secret reads, no persistence.
- Multi-turn tool traffic keeps call IDs and structured arguments intact; arguments are
  serialized as JSON, never inferred from text.
- Empty assistant text is valid when the message carries tool calls; other empty
  messages and uncorrelated tool results are rejected before sending.
- Tool definitions require non-empty unique names and JSON-object schemas.

## Remaining integration (#36)

The desktop shell still runs the development echo provider. To finish the configured
provider path:

1. Implement `ModelTransport` over the M1 credential proxy. The host builds the
   `model.invoke` action with the encoded payload and credential reference, evaluates
   policy, obtains approval, issues the grant, and calls
   `HostCredentialBoundary::execute_authorized`.
2. Add the platform secret store and the real outbound transport behind that boundary
   (macOS Keychain / Windows credential protector; redirects disabled), and make the
   boundary constructible from the host.
3. Replace the development provider/approver in the shell and record the configured
   provider evidence against the #36 acceptance criteria.

Until those steps land, no release may claim a configured provider.
