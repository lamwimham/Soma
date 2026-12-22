# Wasm network outbound (design)

Status: implemented (#37 closed). Host-mediated HTTPS transport, destination binding, L2 approval and journaling are in place.

## Problem

`wasm.network_outbound` is an L2 action in the policy catalog (HTTPS destination, plugin
capability `NetworkOutbound`). The Wasm runtime intentionally has no ambient imports, so a module
cannot open sockets itself. The host must provide a narrow, policy-controlled operation.

## Decision

Use a host-mediated HTTP transport, not ambient Wasm networking:

```text
Wasm module -> host function (bounded request bytes)
            -> host transport (HTTPS only, redirects denied, timeout)
            -> policy action wasm.network_outbound
               (destination + plugin artifact; L2 approval + single-use grant)
            -> bounded, redacted response bytes back into Wasm memory
```

- The module never sees credentials or unrestricted sockets; only the approved destination.
- The transport is injected into the host (`HttpTransport`) so tests use a fake and no real
  network is required; a configured network tool without a transport fails closed at open.
- Request/response sizes, timeout, and redirect policy are host-owned; errors map to stable tool
  codes (`timeout`, `unknown_outcome`, `tool_failed`).
- The action facts carry the resolved HTTPS destination and verified plugin artifact; a changed
  target or artifact fails policy before dispatch.

## Test plan

1. Fake transport records one call; approved L2 action executes once; output returns to the module.
2. Missing/different destination rule: policy denies, zero transport calls.
3. Cancelled approval: zero transport calls and no grant.
4. Output size/control-character normalization at the boundary.
5. Unconfirmed response (transport error after send) records `unknown_outcome` and is not retried.

## Non-goals

- No general-purpose proxy for arbitrary hosts.
- No credentials in this path; credential-bearing requests stay in `HostCredentialBoundary`.
- No Wasm WASI socket imports.
