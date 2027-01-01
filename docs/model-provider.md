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
- Failures cross the seam as
  `ModelTransportError::{Unavailable, CredentialUnavailable, ContextOverflow}` and become the
  stable neutral errors; provider bodies, credentials, and transport details never appear in
  errors, logs, or audit. A 413 response or a 400 response whose (redacted) body names a
  context-length condition maps to `ModelProviderError::ContextOverflow`; the body is inspected
  only for classification and never logged or returned.
- `ModelRequest.max_tokens` and `ModelResponse.usage` (matching OpenAI-compatible
  `prompt_tokens` / `completion_tokens`) are optional neutral fields. They serialize only when
  present, so text-only request/response wire shapes remain unchanged. Streaming responses may
  report usage in a final chunk.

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

## Configured path

`agent-host` implements `ModelTransport` over the credential proxy: it builds the
`model.invoke` action with the encoded payload and credential reference, evaluates the
policy, obtains app-signed approval evidence, issues the grant, calls `execute_authorized`, and
audits the decision, approval, issuance, and use. The desktop shell builds this configured
provider when `SOMA_MODEL_ENDPOINT` and `SOMA_MODEL_API_KEY` are present. In the desktop, every
policy-gated L2 action uses the automatic `AutoApprover` with app-key evidence and no approval
card or OS presence check; the credential/grant/audit path is unchanged.

## M2 integration (complete, #36 closed)

1. The desktop host uses `LocalCredentialStore` with a 0600 app-data file; the OS Keychain and
   in-process store are not used for desktop credentials. The in-process store remains only for
   tests and development examples.
2. Desktop model sends, external tools, and MCP actions use app-key `AutoApprover` evidence with
   no card or OS prompt; no interactive platform approval adapter remains.
3. Configured-provider and automatic-approval acceptance evidence is recorded in
   [desktop acceptance](desktop-acceptance.md). The local macOS M2 acceptance is complete.

Windows and notarization are post-MVP. Data localization, minimization, and redaction are a
separate follow-up: [data localization and redaction](backlog/data-localization-and-redaction.md).


## Model authorization boundary

The loop asks the authorizer for a model precheck before calling a provider. In the desktop host
this is deliberately a non-decision check: it evaluates policy but writes no decision, approval,
grant, or outcome audit. The single authorized model action is built by `HostModelTransport` after
the request body is serialized (resource, provider destination, payload, credential reference) and
goes through the shared host authorization path, which writes the decision, approval, grant, and
execution-outcome audit. On the desktop, `AutoApprover` supplies app-key evidence for
user-initiated `model.invoke` and every other policy-gated L2 action; no approval card, session
choice, or OS presence check is shown in any permission mode. Provider transports that bypass
`HostModelTransport` (for
example the development echo provider) therefore enforce only the precheck; they are
development-only.


## Host model composition

`agent-host::assemble_model` owns model composition so the desktop shell only reads environment
configuration and supplies platform adapters:

- `ModelSetup::Development` selects the local echo provider and the development policy generated
  by `DesktopPolicyBuilder::base()`; no network access.
- `ModelSetup::Configured { provider_id, model_name, destination, api_key, catalog, secrets,
  transport, context_window_tokens, max_output_tokens }` derives the stable UUIDv5 credential
  reference, registers it through
  `CredentialCatalog::register`, optionally provisions the API key through
  `CredentialSecretStore::store_secret`, and enables the configured provider only when the secret
  can be resolved (`provisioned || load_secret`). The builder applies the configured
  destination and increments the policy revision; the credential proxy (`HostCredentialBoundary`) is built in the host.
- `ModelAssembly` carries the optional model limits (`context_window_tokens`,
  `max_output_tokens`) so the shell can seed the context budget without duplicating provider
  knowledge. Invalid limits (zero, out of range, or a window that leaves no room beyond the
  reserved output) are rejected as `HostError::InvalidConfig`.
- If a configured endpoint has no usable credential, `ModelAssembly::fell_back_to_development`
  reports the explicit fallback to the development provider instead of silently failing.
- `DEFAULT_INSTRUCTIONS` now lives in the host. The shell keeps local credential and approval
  platform adapters and passes `ModelAssembly` fields into `HostConfig`.

`CredentialCatalog` gains a `register` method (default unavailable) and `CredentialSecretStore`
gains optional `store_secret`/`load_secret` methods so platform adapters can expose provisioning
without leaking secrets to workflows.
