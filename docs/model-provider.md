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

## Credential boundary adapters

`agent-infra::credentials` now exposes the pieces the configured path needs:

- `HostCredentialBoundary::new` and the `CredentialSecretStore` / `CredentialTransport`
  seams, so a host can construct the proxy without exposing secrets to callers.
- `StaticCredentialStore` for development and tests: an in-process catalog plus secret
  store that still validates scopes before use. It is not a platform secret store.
- `ReqwestCredentialTransport`: one outbound POST, no redirects, 60-second timeout, and
  no body logging. Credential material stays inside the boundary.

## Remaining integration (#36)

The desktop shell still runs the development echo provider. To finish the configured
provider path:

1. Implement `ModelTransport` in `agent-host` over the credential proxy: build the
   `model.invoke` action with the encoded payload and credential reference, evaluate
   policy, obtain approval, issue the grant, call `execute_authorized`, and audit the
   decision/approval/grant/use.
2. Wire the configured provider in the shell (endpoint, model, credential reference) and
   replace the development provider/approver.
3. Replace `StaticCredentialStore` with the platform secret store (macOS Keychain /
   Windows credential protector) and record the configured-provider acceptance evidence
   against the #36 criteria.

Until those steps land, no release may claim a configured provider.
