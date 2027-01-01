# Tool registry

`agent-app::tools` owns the model-visible tool catalog and the registered executors behind it.

## Contract

- Each entry has a stable name, description, JSON-object input schema, a policy **action
  identity**, a **resource reference**, an **effect class** (`ReadOnly` / `SideEffecting`), and a
  `ToolExecutor`. Built-ins declare `memory.read` / `memory/query` for `memory_search`,
  `memory.write` / `memory/entries` for `memory_propose` and `memory_write`, and
  `skill.load` / `skill/catalog` for `load_skill`.
- Names are lowercase ASCII, digits, `_`, with at most one `namespace/tool` slash; invalid names
  and non-object schemas are rejected at registration.
- Duplicate names fail registration; the registry keeps registration order because definition
  order is part of the model-visible contract.
- `prepare` validates arguments and returns a typed invocation; the loop authorizes the call
  between `prepare` and `execute`. Built-in and host-local tools return `Invocation::Local`,
  whose payload is the already-parsed typed arguments and is consumed directly by `execute`
  without a second JSON parse. Unknown tools and invalid arguments never reach an executor.
- `remove` is the catalog-removal seam used by the host's MCP catalogue synchronization
  (`DesktopHost::sync_mcp_tools`): connect, disconnect, enable, disable, remove, shutdown, and
  credential-change paths remove previously registered MCP tools and re-register tools for ready
  servers, so the next turn snapshots a refreshed registry. Registration order remains part of the
  model-visible contract for the tools that remain.
- Effect class controls interruption semantics: a read-only tool records `timeout`/`cancelled`;
  a side-effecting tool whose result is not confirmed records `unknown_outcome` and is never
  retried automatically. Attempts are persisted in the dispatch journal; a restart interrupts stale
  running executions.
- The loop passes the declared action identity and resource in the tool-call authorization facts;
  the host builds the action from those facts instead of matching tool names. Tools without a
  declared identity fail closed.
- Built-in `memory_search`, `memory_propose`, `memory_write`, `load_skill`, and the host-registered
  `trip_list`/`trip_get`/`trip_update` tools use the same API as external executors, so the loop
  has one dispatch path. `memory_search` is read-only and returns active, valid entries with
  status, scope, confidence, pinned, and validity fields; optional `scope_kind` (`global`/`trip`)
  and `scope_id` narrow results. `memory_propose` and `memory_write` are side-effecting tools:
  propose activates clear low-risk preferences, constraints, and past-trip insights automatically;
  uncertain or sensitive proposals remain optional review entries. Write saves an active entry for
  explicit user remember requests; both accept the same optional trip
  scope, validated against the active agent's trip store. Both require a `memory.write` policy
  rule and are recorded through the dispatch journal. `trip_list` and `trip_get` are read-only
  tools with action `trip.read` and resources `trip/list` / `trip/dossier`; `trip_update` is
  side-effecting with action `trip.write` and resource `trip/dossier`, accepting only explicit
  typed operations (`create_trip`, `update_trip`, child saves, `append_event`) with bounded
  RFC3339/timezone/currency/reference validation. All trip calls are audited through the M1
  gateway; missing policy rules deny before execution. See
  [local memory contract](memory-contract.md) and [trip dossier](trip-dossier.md).
- Host registers read-only `session_search` and `session_get` under action `session.read` /
  resource `session/history` for bounded episodic recall over committed conversation messages and
  compaction checkpoints; see [episodic recall](episodic-recall.md). `ToolContext` carries the target
  `ConversationScope`; when `HostConfig.workspace_root` is set, the desktop host registers
  `write_file` with action `workspace.write` and macOS `run_script` with action
  `workspace.script`. `write_file` accepts script extensions only under the workspace `scripts/`
  directory and rejects other script paths with `script_outside_scripts_dir`. Both are
  side-effecting and resolve the Session/Project workspace at
  execution: each turn pins a snapshot of the Session's assignment and root at start and binds
  the workspace executors to it, and every call rechecks the assignment before using the pinned
  root. Project Sessions use their validated Project root and Inbox Sessions use the configured
  default root. A missing Project root fails with `workspace_unavailable` (including a root that
  was missing at turn start and reappears mid-turn); assignment or root drift during the turn
  fails with `workspace_changed`. Registration and per-turn rebinding share one tool manifest
  (`WorkspaceToolKind`), and a missing registered tool rejects the turn with `InvalidConfig`
  rather than running an unbound executor. The same turn binding covers `list_scripts` and the
  read-only workspace tools. The `ask_question` tool (action `question.ask`, resource
  `question/pending`) is registered as a side-effecting local tool that persists a
  session-scoped question; see [project/session architecture](project-session-architecture.md).
- The same workspace configuration also registers two read-only L1 tools that remain available in
  **Read Only** mode: `workspace_list` (`workspace.list`, resource `workspace/tree`) and
  `workspace_read` (`workspace.read`, resource `workspace/file`). `workspace_list` accepts an
  optional relative `path` and `depth` 1–3, returns sorted root-relative entries with
  `type`/`bytes`, skips symlinks and `.git`, and caps at 200 entries with `truncated`.
  `workspace_read` accepts `path`, optional 1-based `offset` and `limit` (1–200, default 80), returns
  `content` with `lines`/`total_lines`/`truncated`/`next_offset`, and fails with stable
  `file_not_found`, `file_not_text` (binary, NUL, or non-UTF-8), `file_too_large` (over 128 KiB), or
  `invalid_arguments` (bad path or offset past the last line). Both trim returned entries or lines to
  fit `loop_config.max_tool_output_bytes` instead of returning `output_too_large`, and both describe
  workspace content as untrusted data that must not be treated as instructions.
- The same registration adds `workspace_glob` (`workspace.glob`) and `workspace_grep`
  (`workspace.grep`), both read-only L1 tools with resource `workspace/search`. `workspace_glob`
  accepts `pattern` (segments with `*`, `?`, and whole-segment `**`) and optional `path`, returns up
  to 200 sorted root-relative matches with `truncated`, and rejects `..`, absolute paths, character
  classes, and braces with `invalid_arguments`. `workspace_grep` searches literal text per line
  (`case_sensitive` defaults to true), accepts optional `glob` and `path` filters, returns up to 100
  matches with 1-based line numbers and line text clipped to 240 characters, and skips files over
  256 KiB, binary or non-UTF-8 files, symlinks, and `.git`. Both walk depth-first with a bounded
  visit budget (4,000 directory entries), trim their JSON result to the tool output budget with
  `truncated`, and stay available in **Read Only** mode.

## Current integration

The loop asks the registry for definitions, lookup, preparation, and execution, and
`AgentLoop::with_tools` accepts a registry that includes external executors. Host-local
executors (trips, session recall, workspace, scripts, questions) parse once in `prepare` into
`Invocation::Local` payloads and their `execute` downcasts the same validated request. External
MCP/Wasm/network executors validate their own JSON into `Invocation::External` and receive the
same `ToolContext`; the loop authorizes the call between preparation and execution, so a denied
call never reaches the executor. Integration tests cover allowed-once, denied-zero, and
invalid-arguments-zero dispatch. Wasm and MCP external executors use the same host
guarded-effect pipeline (`crates/host/src/guard.rs`): action preparation, policy, approval,
single-use grant consumption, decision/approval/grant/outcome audit, dispatch-before-persist
through `DispatchJournal`, and `unknown_outcome` recovery are wired in `agent-host`. A
side-effecting tool records a pending dispatch attempt before execution and never re-dispatches
an unconfirmed result; `HostWasmExecutor` and MCP server executors implement the same
`ToolExecutor` contract as built-in tools.

## Hook points on tool dispatch

`agent-app::hooks::Hooks` attaches typed lifecycle hooks to `AgentLoop` via
`AgentLoop::with_hooks`; an empty registry is identity behavior. Each point keeps a list ordered
once at registration by `(priority, registration order)`. `PreToolUse` runs after preparation and
authorization and before dispatch: an interceptor denial is mapped to a stable tool error
(`hook_denied`, or the hook's stable code) and no executor, journal entry, or side effect occurs,
while the turn continues and the model sees the error. Command hooks run with their own policy,
sandbox, grant, and `hook_outcome` audit and may have independent side effects. Blocking command
hooks (`UserPromptSubmit` and `PreToolUse`) revalidate the turn-pinned workspace assignment and
root before spawning: drift returns `hook_unavailable`, writes a failed `hook_outcome` audit record,
and starts no process. Observer command hooks (`PostToolUse` and `Stop`) still run against the
pinned snapshot. For workspace tools, the executor rechecks the pinned assignment after the hook
passes and reports `workspace_changed` on drift. `PostToolUse` observers receive the
committed outcome (including the committed duration) after `record_tool_outcome`; observer
failures are recorded in `TurnOutcome.hook_runs` as `failed` and never change the tool result.
Hook contexts expose only the conversation scope, execution id, time, and cancellation port.

## Wasm host integration

`agent-host` accepts `WasmToolSetup` entries in `HostConfig`: a tool definition, policy action
identity/resource, `ActionPlugin` artifact, `PluginManifest`, and module bytes. At open it
compiles the module, registers a `HostWasmExecutor`, and records the plugin facts. Tool
authorization now evaluates the Wasm action with a `VerifiedPlugin` (artifact + manifest), so
`wasm.memory_read` follows the normal policy path (`plugin` rule, L1 risk) and a missing rule
denies without executing the module. Integration tests cover the allowed echo tool and the
denied-no-dispatch case.

## Workspace script execution

When `HostConfig.workspace_root` is set on macOS, `agent-host` registers `run_script` as a
side-effecting tool with the L2 action `workspace.script` and resource `workspace/script`, plus
the read-only `list_scripts` discovery tool with the L1 local action `workspace.list_scripts`
and resource `workspace/scripts`. Registration requires both the configured default root and
macOS; per-turn rebinding uses the same conditions. `run_script` and `list_scripts` use the
turn-pinned workspace binding and report assignment drift as `workspace_changed` instead of
collapsing resolution errors to `workspace_unavailable`. `list_scripts` reports only workspace-relative `.py`, `.sh`,
and `.bash` regular files under `scripts/` that `run_script` accepts, sorted and bounded, scans
the directory lazily within a shared 2000-entry budget, and remains available in Read Only mode.
`run_script` rejects paths outside `scripts/` with `script_outside_scripts_dir`.
`Read Only` rejects it; `Workspace Write` invokes the interpreter through the macOS Seatbelt
profile anchored at the target Session/Project root, allowing outbound network access while
keeping file writes confined; `Full Access` invokes it directly except
for Worker Sessions, which still force **Workspace Write** confinement. The tool rejects
absolute paths, traversal, symlinks, unknown extensions, and unbounded arguments. It returns the
exit code and bounded stdout/stderr, drains both streams concurrently against the output budget
(terminating the process group as soon as the combined limit is exceeded), and has a scrubbed
environment plus process-group cleanup.

## Permission mode in model context

When tools are available, `agent-app` appends the active permission mode to the system prompt on
every model request (`Current permission mode: Read Only`, `Workspace Write`, or `Full Access`)
together with what that mode blocks or allows for workspace writes, scripts/terminal commands,
and outbound network access. `AgentLoopConfig.permission_mode` carries the live
`PermissionModeHandle` that `agent-host` wires from `HostConfig.permission_mode`, so a mode
change is reflected on the next request. The `run_script` description points the model at that
active mode (covering Read Only refusal, Workspace Write's workspace-confined sandbox with
outbound network access, and Full Access direct execution) and tells it to attempt network
requests instead of assuming they are blocked. The mode statement is informational; the host
still enforces every action.
See [script execution](script-execution.md).

## Runtime memory context

When `AgentLoopConfig.memory_profile_enabled` is true, `ContextManager` appends a tagged
user-role `<runtime-context>` message containing the current UTC time and a bounded
`<memory-profile>` summary of confirmed active global profile/preference/constraint/relationship/
fact entries. When `AgentLoopConfig.trip_context_enabled` is true and a trip store is attached,
the same runtime message includes a bounded `<active-trip>` section for the deterministically
selected ongoing/upcoming trip. The desktop host enables both flags; defaults stay off for
deterministic headless callers. The blocks are untrusted reference data, never part of the system
prompt, and exclude candidates, expired/superseded entries, non-global profile entries, and
archived/far-future trips. When `AgentLoopConfig.memory_recall_enabled` is true, the loop registers the built-in
`memory-context` hook independently from profile injection; it appends query-relevant **global**
retrieval hits through `MemoryRetrievalService` as a separate `<hook-context source="memory">`
user message (bounded, fail-open, placed after `<runtime-context>`). See [local memory contract](memory-contract.md),
[trip dossier](trip-dossier.md), and [hook system](hook-system.md).

## Remaining #37 work

The L2 network-outbound design is recorded in [Wasm network outbound](wasm-network-outbound.md):
host-mediated HTTPS transport, `wasm.network_outbound` policy with destination and plugin facts,
L2 approval/grant, and an injectable transport for tests.


1. ~~Inject a non-builtin registry into the loop.~~ Done via `AgentLoop::with_tools`.
2. ~~Register the Wasm runtime and evaluate `wasm.memory_read` with plugin facts.~~ Done for the
   L1 read path; next add the L2 network-outbound action and effect classification.
3. Route external dispatches through the same authorization/audit path as sensitive execution.
   The durable `DispatchJournal` (schema v2) now persists attempts before dispatch and survives
   restart, and the loop calls it around side-effecting external tools: begin failure fails closed
   (`journal_unavailable`, no dispatch), finish failure records `unknown_outcome`, and a completed
   turn leaves no pending attempt. After a crash, the host marks stale running executions
   interrupted and `pending_dispatches` exposes unresolved attempts; a retry of that execution is
   rejected with `UnreconciledDispatch`, and `resolve_dispatch` records the user's confirmed
   outcome before the retry proceeds. `dispatches` and `resolve_dispatch` are exposed as Tauri
   commands (`DispatchView` / `DispatchResolution`); the desktop UI for reviewing and resolving
   pending attempts is still open.
4. Add output normalization/redaction and catalog-removal invalidation tests at the gateway
   boundary.
