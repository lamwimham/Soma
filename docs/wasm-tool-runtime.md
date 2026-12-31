# Wasm tool runtime

`agent-infra::wasm` is the sandboxed runtime for M3 Wasm tools. It is wired into the host tool registry and shared guarded-effect pipeline through `WasmToolSetup` / `HostWasmExecutor` when the host `wasm-plugins` feature is enabled.

## Build feature

The runtime is optional behind the `wasm-runtime` feature of `agent-infra` (which gates the
`wasmtime` dependency). `agent-host` enables it by default through its `wasm-plugins` feature so
workspace tests keep covering Wasm tools; the desktop `src-tauri` crate depends on `agent-host`
with default features disabled, so the shipped app does not link wasmtime. Opening a host with
configured Wasm tools while `wasm-plugins` is off fails closed with `HostError::InvalidConfig`.
Still available without the feature are `WasmError`, `WasmLimits`, and `normalize_output`.

## Isolation

- The engine enables fuel and epoch interruption; each call uses a fresh `Store`.
- Modules are instantiated with **no imports**: no WASI, filesystem, network, process, secret or
  audit host functions. A module that requests an import fails instantiation.
- Store limits bound linear memory and instance count; fuel bounds computation; a wall-clock
  timeout interrupts runaway loops through the epoch mechanism; output bytes are bounded before
  they are copied out.

## ABI

A module exports:

- `memory`: linear memory.
- `run(input_ptr: i32, input_len: i32) -> i64`: the host writes the input at offset 0 before the
  call; the result packs `(output_ptr << 32) | output_len` into the returned `i64`.

Errors are stable `WasmError` variants (`InvalidModule`, `InstantiationFailed`, `MissingExport`,
`InputTooLarge`, `OutputTooLarge`, `OutputOutOfBounds`, `FuelExhausted`, `Timeout`, `Trapped`,
`Unavailable`). They never include module internals or input bytes.

## Tests

`crates/infra/src/wasm.rs` covers byte echo, ambient-import rejection, timeout vs fuel
exhaustion, memory/output limits, oversized input, and missing ABI exports.

## Remaining #37 work

1. Register the runtime in the [tool registry](tool-registry.md) as an external executor with a
   stable name/namespace, schema, origin, artifact digest, capability requirement, and effect
   classification.
2. Route the call through action preparation, policy, approval, grant consumption, audit, and
   dispatch; persist the side-effecting attempt before dispatch.
3. Add output normalization/redaction and catalog removal invalidation at the registry boundary.
