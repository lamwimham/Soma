# Agent plugin SDK

## Plugin manifest compatibility

`schemaVersion` is a JSON integer that identifies the manifest format. Write `1` for the current schema. The separate `version` string identifies the plugin release. Existing unversioned manifests use the same v1 fields and defaults. Add `"schemaVersion": 1` when migrating or serialize the decoded manifest to write it explicitly. A supplied unsupported, null, or non-integer schema version causes decoding to fail.

The top-level fields `id`, `version`, `name`, and `runtime` are required. `description` is optional, `capabilities` defaults to `[]`, and `dependencies` defaults to `{}`. `schemaVersion` and the other top-level field names use camel case where applicable. Runtime-specific field names use snake case.

| `runtime.type` | Required values | Default |
| --- | --- | --- |
| `native` | Integer `abi_version` and string `entry_path` | |
| `wasm` | String `module_path` | `entry_func` defaults to `_start` |
| `mcp` | Strings `transport` and `endpoint` | |

The capability names are `memory_read`, `memory_write`, `llm_invoke`, `network_outbound`, `filesystem_read_write`, `process_spawn`, and the hook event capabilities `hook_user_prompt_submit`, `hook_pre_tool_use`, `hook_post_tool_use`, and `hook_stop`. Unknown capability names, unknown runtime tags, and missing required fields cause decoding to fail.

The optional top-level `hooks` string names a hooks declaration file relative to the plugin directory. The file uses the same `{"hooks": {...}}` structure and bounds as Soma hook settings; the host loads it only when the resolved path stays inside the plugin directory. Every declared hook must be covered by the manifest capabilities: its event needs the matching `hook_*` capability, and its handler kind needs `process_spawn` (`command`) or `network_outbound` (`http`). Uncovered entries never run. Older manifests without `hooks` stay valid and serialize without the field; see [hook system](../../docs/hook-system.md). Unrecognized object fields are ignored under v1. Publishers changing the meaning of a field or capability should introduce a new schema version so existing readers reject it.

Successful parsing describes a plugin's requested capabilities. The host must independently check runtime eligibility, platform policy, and the grant for the specific action before execution. A malformed or unsupported manifest is ineligible for admission. [Workspace architecture](../../docs/architecture.md)
