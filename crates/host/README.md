# Agent host composition root

`agent-host` wires the application use cases to local adapters for a desktop host. It owns no
Tauri or webview code; the desktop shell depends on it.

## What it composes

- `SqliteAgentStore` for scoped conversation history and retained memory.
- `SqliteAuditLog` for the append-only audit chain and `SqliteGrantStore` for single-use grants,
  each in its own database file.
- `SkillCatalog` over host-supplied user and project roots.
- `LocalPolicy` from the host policy document.
- Hook configuration (`hook_config`): loads the user, project, and local settings layers,
  validates and merges command hook entries, and content-hash gates project-layer hooks until
  trust for that exact file content is confirmed. It also loads a plugin manifest's optional
  `hooks` file inside the plugin directory and drops entries not covered by the manifest
  capabilities (`hook_*` event capabilities plus `process_spawn` for `command` or
  `network_outbound` for `http`), and validates that `http` endpoints are absolute HTTPS URLs.
  Config problems become diagnostics rather than errors. See [hook system](../../docs/hook-system.md).
- User and plugin hook registration (`user_hooks`): snapshots the hook configuration and
  `PluginHookSource` list per turn, wraps `command` and `http` hooks as
  `Interceptor`/`Observer` values after built-ins (user priority 100 with source `user`, plugin
  priority 200 with source `plugin`), authorizes each run as the L2 `hook.run` action before
  spawning a process or opening a connection (local destination for `command`, the declared
  HTTPS endpoint for `http`), projects only the documented payload fields, and appends a
  `hook_outcome` audit event (with the endpoint for `http`; untrusted project hooks and
  undeclared plugin hooks are audited as `skipped`). `replace_plugin_hooks` swaps the plugin
  sources for later turns.
- The optional `workspace_root` configuration, which registers the workspace-scoped
  `write_file`, `list_scripts`, and `run_script` tools and confines them to that directory.
- The injected `ModelProvider` adapter.
- `AgentLoop` and `PolicyAuthorizer` for the bounded turn.

## Turn flow

`DesktopHost::run_turn` admits the input through the conversation store, builds the scoped
history, and runs the agent loop. Every model request and tool call passes through
`PolicyAuthorizer`, which:

1. Builds a prepared action for `model.invoke`, `memory.read`, `skill.load`, `workspace.write`, or
   `workspace.script`
   with host-owned facts and the current policy revision.
2. Evaluates the local policy and appends the decision to the audit chain (a failed audit
   denies the request).
3. For L2 model requests, asks the `ActionApprover` port for a `VerifiedApproval`, then issues
   and consumes a single-use grant before continuing. L1 tool calls proceed without a grant;
   denied actions never reach the provider or tool handler.

`ActionApprover` is the only approval adapter piece. The desktop shell implements it with
`AutoApprover`, which issues app-signed approval evidence for every policy-gated L2 action
— model sends, external tools, and MCP calls/reads — without an approval card, session choice,
or OS presence prompt. Tests implement the port with a local fake. Every route still produces
the same challenge, grant, credential, and audit records.

`HostConfig.permission_mode` is shared with the workspace `write_file` and `run_script`
executors. **Read Only** returns `permission_denied` for workspace writes and scripts;
**Workspace Write** allows workspace writes and runs scripts under a macOS Seatbelt profile with
network access disabled; **Full Access** runs scripts directly. Script execution is an L2
`workspace.script` action with automatic signed evidence, grant, dispatch journal, and audit.
The execution environment is scrubbed, output is bounded, and the process group is killed when a
turn times out or is cancelled. See [script execution](../docs/script-execution.md).

## Host operations

- `run_turn`, `history`, `latest_execution` for the conversation workflow.
- `capture_memory`, `search_memory`, `inspect_memory`, `delete_memory` for retained memory; all
  operations are scoped to the host agent DID.
- `skill_summaries` for the catalog. Skill bodies load only through the `load_skill` tool.
- `write_file` for workspace-scoped UTF-8 text writes, `list_scripts` for read-only discovery
  of runnable `.py`, `.sh`, and `.bash` files under the workspace `scripts/` directory, and
  `run_script` for executing those files with explicit arguments. `write_file` and `run_script`
  reject script extensions outside `scripts/` with `script_outside_scripts_dir`. The desktop host
  defaults the workspace to `~/SomaWorkspace`; an absolute `workspace_root` in `settings.json`
  overrides it.

## Boundaries

- No credentials, HTTP transports, Tauri commands, or UI copy live here. The desktop shell
  supplies the provider adapter, the platform approver, the message catalog rendering, and the
  presentation.
- The policy document is host configuration. Production must ship a reviewed document; tests
  use a local fixture.
- `docs/m2-runtime-plan.md` and the desktop roadmap describe the remaining M2 integration.
