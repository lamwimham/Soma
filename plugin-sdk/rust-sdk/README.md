# Agent plugin SDK

## Plugin manifest compatibility

`schemaVersion` is a JSON integer that identifies the manifest format. Write `1` for the current schema. The separate `version` string identifies the plugin release. Existing unversioned manifests use the same v1 fields and defaults. Add `"schemaVersion": 1` when migrating or serialize the decoded manifest to write it explicitly. A supplied unsupported, null, or non-integer schema version causes decoding to fail.

The top-level fields `id`, `version`, `name`, and `runtime` are required. `description` is optional, `capabilities` defaults to `[]`, and `dependencies` defaults to `{}`. `schemaVersion` and the other top-level field names use camel case where applicable. Runtime-specific field names use snake case.

| `runtime.type` | Required values | Default |
| --- | --- | --- |
| `native` | Integer `abi_version` and string `entry_path` | |
| `wasm` | String `module_path` | `entry_func` defaults to `_start` |
| `mcp` | Strings `transport` and `endpoint` | |

The capability names are `memory_read`, `memory_write`, `llm_invoke`, `network_outbound`, `filesystem_read_write`, and `process_spawn`. Unknown capability names, unknown runtime tags, and missing required fields cause decoding to fail. Unrecognized object fields are ignored under v1. Publishers changing the meaning of a field or capability should introduce a new schema version so existing readers reject it.

Successful parsing describes a plugin's requested capabilities. The host must independently check runtime eligibility, platform policy, and the grant for the specific action before execution. A malformed or unsupported manifest is ineligible for admission. [Workspace architecture](../../docs/architecture.md)
