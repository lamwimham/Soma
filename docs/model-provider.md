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

## Configured path

`agent-host` implements `ModelTransport` over the credential proxy: it builds the
`model.invoke` action with the encoded payload and credential reference, evaluates the
policy, obtains approval, issues the grant, calls `execute_authorized`, and audits the
decision, approval, issuance, and use. The desktop shell builds this configured provider
when `SOMA_MODEL_ENDPOINT` and `SOMA_MODEL_API_KEY` are present. In the desktop, a
user-initiated model send is auto-approved internally by `ApprovalRouter` (app-key evidence)
without an approval card or OS presence check; the credential/grant/audit path is unchanged.
See [desktop approval experience](desktop-approval-ux.md).

## Remaining integration (#36)

1. ~~Replace `StaticCredentialStore` with the platform secret store.~~ The desktop host now
   uses `LocalCredentialStore` with a 0600 app-data file; the OS Keychain and in-process store
   are not used for desktop credentials. The in-process store remains only for tests and
   development examples.
2. Use the platform approval adapter for interactive external-L2 actions; user-initiated model
   sends are auto-approved by the desktop with app-key evidence (no card or OS prompt).
3. Record the configured-provider and approval acceptance evidence against the #36
   criteria.

Until those steps land, no release may claim a configured provider or platform approval.
Data localization, minimization, and redaction are a separate follow-up:
[data localization and redaction](backlog/data-localization-and-redaction.md).


## Model authorization boundary

The loop asks the authorizer for a model precheck before calling a provider. In the desktop host
this is deliberately a non-decision check: it evaluates policy but writes no decision, approval,
grant, or outcome audit. The single authorized model action is built by `HostModelTransport` after
the request body is serialized (resource, provider destination, payload, credential reference) and
goes through the shared host authorization path, which writes the decision, approval, grant, and
execution-outcome audit. On the desktop, `ApprovalRouter` auto-approves user-initiated
`model.invoke` requests with app-key evidence (no approval card or OS presence check); other
approval-gated L2 actions keep the interactive flow in **Read Only** and **Workspace Write** and
auto-approve in **Full Access**. Provider transports that bypass `HostModelTransport` (for
example the development echo provider) therefore enforce only the precheck; they are
development-only.


## Host model composition

`agent-host::assemble_model` owns model composition so the desktop shell only reads environment
configuration and supplies platform adapters:

- `ModelSetup::Development` selects the local echo provider and the development policy
  (`crates/host/src/dev-policy.json`); no network access.
- `ModelSetup::Configured { provider_id, model_name, destination, api_key, catalog, secrets,
  transport }` derives the stable UUIDv5 credential reference, registers it through
  `CredentialCatalog::register`, optionally provisions the API key through
  `CredentialSecretStore::store_secret`, and enables the configured provider only when the secret
  can be resolved (`provisioned || load_secret`). The development policy is rewritten to the
  configured destination; the credential proxy (`HostCredentialBoundary`) is built in the host.
- If a configured endpoint has no usable credential, `ModelAssembly::fell_back_to_development`
  reports the explicit fallback to the development provider instead of silently failing.
- `DEFAULT_INSTRUCTIONS` now lives in the host. The shell keeps local credential and approval
  platform adapters and passes `ModelAssembly` fields into `HostConfig`.

`CredentialCatalog` gains a `register` method (default unavailable) and `CredentialSecretStore`
gains optional `store_secret`/`load_secret` methods so platform adapters can expose provisioning
without leaking secrets to workflows.
