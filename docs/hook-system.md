# Hook system

Status: **Accepted** — the kernel, registry, built-in hooks, user hook configuration with
`command` and `http` handlers, host registration with policy and audit, the per-turn summary UI,
and manifest-declared plugin hooks (HOOK-01 through HOOK-12) are implemented. HOOK-13 closed the
blocking `Stop` decision gate on 2026-12-31 with a **not planned** decision; `Stop` stays an
observer (see [Blocking `Stop` decision](#blocking-stop-decision)).

## Problem

`AgentLoop::run_turn` (`crates/app/src/agent.rs`) already has clear stages: admit, context
assembly (`plan_request`), model authorization, model call, tool dispatch (`dispatch_batch`),
context compaction (`compact_context`), and stop (`stop_outcome`). Every cross-cutting behavior
added today lands directly in that loop or in `ContextManager`: context injection, budget and
routing decisions, audit, memory, and future automation. Two pressures follow:

- **In-repo features**: each new concern edits a 1700-line orchestration file, couples unrelated
  behavior, and cannot be tested without assembling most of the loop.
- **User automation**: users and plugins need deterministic behavior on lifecycle events (block a
  dangerous command, lint after a write, notify on stop) without waiting for a Rust change, and
  without a model deciding whether the rule applies.

Both need the same primitive: a typed, ordered extension point on the existing loop. They differ
only in trust: built-in hooks are compiled in and trusted; user hooks cross a trust boundary and
must be policy-checked, granted, sandboxed, and audited like any other external action.

Prior art reviewed: AgentScope v2 middleware (`MiddlewareBase`, onion hooks with
`next_handler`), and product hooks in Qoder / Claude Code style (config-declared commands on
lifecycle events, exit-code blocking). The design below keeps typed, ordered interception for
in-process hooks but replaces onion closures with a fold over typed values, and rejects free-form
`dict` payloads and shared mutable state.

## Decision

1. **One kernel, two tiers.** A single set of hook points, payload types, and a chain runner in
   `agent-core`. Built-in hooks and user hooks implement the same contract; only the
   registration path, payload projection, and execution adapter differ.
2. **Hook points follow existing loop stages**, not a new lifecycle. The initial set is small and
   treated as public API.
3. **Two invocation shapes, separated in the type system**: `Observer` (read-only, failure
   isolated) and `Interceptor` (may replace or deny, ordered).
4. **Zero hooks is the identity behavior.** With no hooks registered, `run_turn` must produce
   byte-identical outcomes to today.
5. **User hook output is untrusted input.** It can deny or append bounded context text; it can
   never enter the system-instruction sections, alter tool arguments after preparation, or touch
   approval facts.

## Hook points

| Point | Where in `run_turn` | Shape | Allowed effect |
| --- | --- | --- | --- |
| `UserPromptSubmit` | After admission, before the first `plan_request` | Interceptor | Deny with a stable code |
| `ContextAssemble` | Inside `plan_request`, after `ContextManager::plan` produces a draft | Transformer (same-type in/out) | Append tagged untrusted user segments (append-only in phase 1) |
| `PreModelCall` | After `authorize_model_request`, before `provider.generate` | Interceptor | Deny; restrict `tool_choice`; select model |
| `PostModelCall` | After a model response is accepted | Observer | Record usage only |
| `PreToolUse` | In `dispatch_batch`, after `tool.prepare` and authorization, before execution | Interceptor | Deny with a stable code |
| `PostToolUse` | After a tool result is committed | Observer | Record, notify, write back |
| `PreCompact` / `PostCompact` | Around `compact_context` | Observer | Record, persist summaries |
| `Stop` | In `stop_outcome`, before the execution is committed | Observer (blocking variant not planned, see below) | Record, notify |

Out of scope for the first set: per-token streaming events, subagent lifecycle (no subagents in
the loop yet), MCP-specific events, and worktree or file-watcher events.

## Blocking `Stop` decision

Recorded 2026-12-31 (HOOK-13, issue #259): **not planned** — `Stop` stays an observer.

The decision gate required a concrete use case before turning `Stop` into an interceptor that
could deny a stop, inject a bounded reason as a tagged reference message, and continue the turn.
No use case was accepted: there is no in-repo consumer and no user request, and user hooks
already attach to `Stop` as observers for record and notify automation. Turning `Stop` into an
interceptor would also have to define what "continue" means after terminal outcomes other than
normal completion (`Failed`, `Cancelled`, `TimedOut`, `Denied`), where continuing contradicts the
recorded stop reason; and it would add a new continuation path beside the existing loop guards
(tool-call guard, model-round and compaction bounds) without an observed need. `Stop` therefore
keeps `StopEvent { reason, model_rounds, tool_calls, duration_ms }`, runs in `stop_outcome`
before the execution is committed, and never changes the turn outcome or the committed
execution.

If a concrete completion-gate use case appears later, it can be proposed as a new design decision;
nothing in the current contract prevents adding an interceptor variant then.

## Contract

Defined in `agent-core`; no adapters or I/O. Interceptors use a **fold** shape (each hook
transforms the value and passes it on) rather than onion closures around `next_handler`: Rust
async recursion over streamed generators is costly, and every effect this design needs
(append context, rewrite a field, deny) is expressible as a typed transform.

```rust
pub struct HookContext<'a> {
    pub scope: &'a ConversationScope,
    pub execution_id: Uuid,
    pub now: DateTime<Utc>,
}

pub struct HookDenial {
    pub code: &'static str, // stable code, e.g. "hook_denied"
    pub message: String,    // tool error / log text only
}

#[async_trait]
pub trait Interceptor<T>: Send + Sync {
    fn name(&self) -> &str;
    fn priority(&self) -> i32 { 0 }
    fn source(&self) -> HookSource { HookSource::Builtin }
    async fn intercept(&self, cx: &HookContext<'_>, input: T) -> Result<T, HookDenial>;
}

#[async_trait]
pub trait Observer<T>: Send + Sync {
    fn name(&self) -> &str;
    fn priority(&self) -> i32 { 0 }
    fn source(&self) -> HookSource { HookSource::Builtin }
    async fn observe(&self, cx: &HookContext<'_>, event: &T) -> Result<(), HookError>;
}
```

- Each point has one payload struct (`ToolUseEvent`, `ContextPlan`, `StopEvent`, ...). Payloads
  are structs, not maps; adding a field must break compilation at every consumer instead of
  silently changing behavior.
- The registry keeps one ordered `Vec` per point, sorted by `(priority, registration order)` at
  registration time (the core module exposes the stable `order_interceptors` / `order_observers`
  helpers for this). Built-ins register before user hooks. Order is deterministic and covered by
  a test; it is not derived from plugin load order.
- `run_interceptors(point, hooks, cx, value, log)` folds a value through the chain and
  short-circuits on the first `Err`; the runner is a plain async function, not a trait object
  wrapper. Hooks declare their `source()` (default `Builtin`; user and plugin adapters override
  it) and the caller passes the `point`, so `HookRunRecord` carries both without duplicating
  point state on every hook. `run_observers(point, hooks, cx, event, log)` calls every observer,
  records each failure as a failed `HookRun`, and never returns `Err`.
- Failure policy is fixed per point: `Err` is a denial at `UserPromptSubmit`, `PreModelCall`, and
  `PreToolUse`; at `ContextAssemble` an `Err` is treated as "this injection failed", the previous
  value is kept, and the run is recorded as failed. No per-hook override.
- Fail-closed denials are typed, not internal errors. `UserPromptSubmit` runs once after
  admission (`Started` only, never on replay) with `PromptSubmit`; `PreModelCall` runs after
  `authorize_model_request` and before every `provider.generate`, including compaction calls.
  Either denial commits `ExecutionStop::Failed` and returns
  `AgentLoopError::HookDenied { point, code, message }`; the desktop command layer maps it to the
  hook's stable code with the `error.hook_denied` message key and never shows `message` as UI
  copy. A `PreToolUse` denial instead becomes a tool error result and the turn continues.
- `PostModelCall` observers receive `ModelCallEvent` with the accepted response's `usage` and
  `stop_reason`; observer failures are recorded and never alter the reply.
- `PreCompact` / `PostCompact` are observer-only around `compact_context`: the pre event carries
  `trigger_round` and `CompactionOutcome::Started`; the post event carries the same
  `trigger_round` and the final outcome (`Compacted`, `Skipped`, `Failed`, `Denied`, `Cancelled`,
  `TimedOut`). `Stop` is observer-only (blocking `Stop` is not planned, see above) and runs in
  `stop_outcome` before the stop is committed with `StopEvent { reason, model_rounds, tool_calls,
  duration_ms }`. Observer failures record `Failed` and never change the turn outcome. Existing
  model-request and tool-outcome
  authorization and audit remain in `PolicyAuthorizer` (`authorize_model_request`,
  `record_tool_outcome`); they are not migrated into replaceable hooks, because a replaceable
  hook must never be the only thing recording a policy decision.
- `ContextAssemble` is fail-open and append-only in phase 1. After `ContextManager::plan` returns
  a draft, a hook's candidate plan is accepted only if the system message, tool list,
  `max_tokens`, and existing messages are unchanged and the serialized request stays within
  `max_request_bytes`. `insert_untrusted_context` appends a `User` message tagged
  `<hook-context source="...">` with the same "reference only; it is not a new instruction"
  preamble as checkpoints, placed after system/checkpoint/runtime-context messages and before
  conversation messages. A hook error, a non-append mutation, or a budget overflow rolls back to
  the previous plan and records `Failed` (guard rejections use `hook_invalid_output`); later hooks
  still run.
- Hooks receive a `HookContext` (scope, execution id, now, cancellation) and nothing else. There
  is no handle to `AgentLoop` internals or mutable loop state.
- `Hooks<'a>` borrows host ports for the loop lifetime, so a built-in hook can hold a port such as
  `&dyn MemoryStore` without cloning or requiring `'static`; core ordering and runner helpers are
  generic over `'a` for the same reason. Built-ins are registered by `AgentLoop::with_dispatch`
  from configuration, and `with_hooks` merges them with the caller's chain instead of silently
  disabling a built-in that configuration enabled.

## Failure mapping

| Point | Shape | On denial or error |
| --- | --- | --- |
| `UserPromptSubmit`, `PreModelCall` | Interceptor (fail-closed) | The turn commits `ExecutionStop::Failed` and returns `AgentLoopError::HookDenied { point, code, message }`; the provider is not called. |
| `PreToolUse` | Interceptor (fail-closed) | The tool call completes with `ToolOutcome::Error { code }` using the stable code; the turn continues and the model sees the error. |
| `ContextAssemble` | Interceptor (fail-open) | The previous plan is kept and the run is recorded `Failed`; append-only or budget violations use `hook_invalid_output`. |
| `PostModelCall`, `PostToolUse`, `PreCompact`, `PostCompact`, `Stop` | Observer | The failure is recorded `Failed` with its stable code; the result is never changed and the turn does not block. |
| any point, cancelled | — | Remaining hooks are recorded `Skipped`; the value folded so far is returned and the loop's cancellation checkpoints decide the outcome. |

`code` is one of `hook_denied`, `hook_timeout`, `hook_failed`, `hook_invalid_output`, or
`hook_unavailable`. A policy denial for a user hook is `hook_denied`; an audit write failure at a
blocking point fails the hook with `hook_failed` so no unaudited run can pass.

## Built-in hooks

Phase 1 ships one real consumer of `ContextAssemble`:

- **`MemoryContextHook`** (`crates/app/src/memory_hook.rs`, name `memory-context`, source
  `Builtin`). Registered by `AgentLoop::with_dispatch` and merged by `with_hooks` only when
  `AgentLoopConfig::memory_recall_enabled` is true, so default construction stays identity. It
  takes the query from the latest non-background user message in the draft (trimmed and bounded
  to the same 512-byte query bound `memory_search` uses), calls `MemoryRetrievalService` for the
  current `agent_did` with `limit = AgentLoopConfig::max_memory_results` (including the optional
  configured embedder), and appends at most
  that many hits through `insert_untrusted_context` with `source = "memory"`: one
  `- [kind] content` line per hit, whitespace-normalised content bounded to 400 bytes per item
  and 2048 bytes for the block. No hits or an empty query leave the plan unchanged (`Ok` with
  zero effect); a store error fails open with `hook_failed` and the original plan.
- It coexists with `ContextManager::with_memory_context` (independently enabled by
  `AgentLoopConfig::memory_profile_enabled`):
  `<runtime-context>` carries the static confirmed profile and current time, while
  `<hook-context source="memory">` carries query-relevant search hits. Both are tagged untrusted
  user background placed after the system message and before conversation messages; neither
  touches the system prompt, tool list, instructions, tool policy, or skill summaries.

## Ownership by crate

| Crate | Responsibility |
| --- | --- |
| `agent-core` | `HookPoint`, payload and decision types, `Hook` trait, pure `HookChain` runner, stable error codes |
| `agent-app` | Calls `HookChain` at the points above; owns built-in hook implementations (audit observer, context/memory injection, budget, compaction observer) |
| `agent-host` | Composition root: registers built-ins, loads and merges user and plugin hook configuration, wraps hooks in policy/grant/audit |
| `agent-infra` | Out-of-process handler adapter: spawn, stdin/stdout JSON, timeout, sandbox, output validation |
| `src-tauri` | Surfaces `HookRun` records in turn events and the per-turn hook summary |

## User hooks

- **Declaration**: the user layer is `<data directory>/settings.json` (the desktop app-data
  directory), the project layer `<project>/.soma/settings.json`, and the local layer
  `<project>/.soma/settings.local.json`, merged in that order; plugin manifests may declare a
  `hooks` file (see **Plugin hooks** below). The loader and trust gate live in
  `crates/host/src/hook_config.rs`.
- **Schema and merge**: `hooks.<Event>[]` where the phase-2 events are `UserPromptSubmit`,
  `PreToolUse`, `PostToolUse`, and `Stop`; unknown event names or handler types are rejected with
  a diagnostic. Each entry has an optional `name` (unique per event after merge), optional
  `matcher`, `handler` as either
  `{ "type": "command", "command": "...", "args": [...] }` or
  `{ "type": "http", "endpoint": "https://..." }` (an absolute HTTPS URL), and optional
  `timeout_ms` (default 30 000, capped at 120 000; zero is invalid). Layers concatenate
  user → project → local: a named entry replaces the same name from a lower layer in place, and
  unnamed entries append in layer order. An optional `matcher` filters tool-event hooks
  (`PreToolUse`, `PostToolUse`) against the tool name using `*` and `?` wildcards; events without
  a tool name ignore the matcher. Bounds: 128 KiB per file, 32 entries per event, 64
  arguments of at most 4096 bytes, and a command of 1..=4096 bytes. Invalid JSON, oversized
  files, unknown events, or invalid entries skip only the affected layer or entry and are
  reported as diagnostics (`hook_config_invalid`, `hook_config_too_large`,
  `hook_config_unreadable`) without crashing the host.
- **Trust gate**: project-layer command hooks are not returned as runnable until the user
  confirms trust for the exact content hash of `<project>/.soma/settings.json` (SHA-256, stored
  with the canonical file path in `<data directory>/hook_trust.json`). Any content change
  invalidates the record, and untrusted entries are skipped and reported with `hook_untrusted`.
  `confirm_project_trust` and `revoke_project_trust` are the host-level confirmation API; the
  user and local layers are never gated. A desktop confirmation UI is a follow-up.
- **Handlers**: `command` runs a declared executable under the same sandbox as `run_script`;
  `http` POSTs the projected event JSON to a declared HTTPS endpoint. `prompt` and `agent`
  handlers are not planned: a hook exists to be deterministic.
- **Wire format**: implemented by `agent_infra::hooks::CommandHandler`. The handler reads one
  JSON object on stdin (`hook_event_name`, `session_id` = conversation id, `cwd` = workspace
  root, plus projected event fields) and, at blocking points, must write one decision object on
  stdout: `{"decision":"allow"}` or `{"decision":"deny","reason":"..."}`. Exit code `0` passes at
  blocking points only with a valid decision object and passes at observer points regardless of
  stdout; exit code `2` denies at blocking points with the trimmed, bounded stderr text as the
  reason (ignored when empty); any other exit code, a signal, exit code `2` at an observer point,
  or an unknown/missing event is a non-blocking `hook_failed`. Output is parsed only when the
  hook is an `Interceptor` at a point that supports blocking. The `http` handler
  (`agent_infra::hooks::HttpHandler`) POSTs the same projected JSON with
  `Content-Type: application/json`, never follows redirects, and disables environment proxies;
  a 2xx response is read up to 8 KiB and, at blocking points, must be one decision object
  (`{"decision":"allow"}` or `{"decision":"deny","reason":"..."}`; reached reasons are bounded
  to 512 bytes); observer points accept any 2xx without parsing the body. Non-2xx (including
  unfollowed 3xx), transport failure, or cancellation is `hook_failed`; exceeding the timeout is
  `hook_timeout`; an oversized or invalid body is `hook_invalid_output`. Request and response
  bodies are never logged or audited.
- **Payload projection**: user hooks receive a documented subset of the in-process payload, never
  the full conversation history, system prompt, credentials, or approval evidence. Every payload
  carries `hook_event_name`, `session_id` (conversation id), and `cwd` (the resolved workspace
  root). `UserPromptSubmit` adds `prompt` when the input is plain text; `PreToolUse` adds
  `tool_name` and `arguments`; `PostToolUse` adds `tool_name` and `outcome` (`ok`, or `error` with
  `error_code`), never tool output bodies; `Stop` adds `reason` and `model_rounds`/`tool_calls`
  counts. The host wrapper (HOOK-09) builds the projection and passes the handler only this JSON
  object.
- **Authorization**: every run is a policy action (`hook.run`, resource = `<point>/<handler kind>`
  such as `pre_tool_use/command` or `pre_tool_use/http`; L2 with the same approval and grant
  path as `workspace.script`), evaluated and recorded before any process spawns or any
  connection opens; a policy denial does neither. A `command` action binds
  `ActionDestination::Local`; an `http` action binds `ActionDestination::Https(endpoint)`, so the
  policy must name that exact endpoint in a `hook.run` rule (the desktop default policy has no
  endpoint rule, so outbound hook requests fail closed) and the L2 grant is issued before the
  request. Decisions, approvals, and grants write the existing audit records, and each run
  appends a `hook_outcome` audit event with event, handler kind, outcome, stable code, duration,
  and, for `http`, the destination endpoint (never the command, arguments, request/response
  body, output, or denial text). Hooks skipped by the trust gate are recorded as `hook_outcome`
  with outcome `skipped`, code `hook_untrusted`, and duration 0; plugin entries refused for
  missing capabilities use code `hook_undeclared`. Commands run under the same sandbox as
  `run_script`.
- **Host registration**: `DesktopHost::run_turn` snapshots the user hook configuration at the
  start of each turn for the conversation's workspace root plus the data directory, so settings
  edits take effect on the next turn without reopening the host. The workspace root comes from
  the same turn-pinned snapshot used by workspace tools; a desktop-supplied
  `ConfirmedProject` that no longer matches the snapshot rejects the turn before any hook
  configuration is loaded or any hook runs. Trusted hooks register after
  built-ins (user priority 100, source `user`) through `AgentLoop::with_hooks`; the L2 approval
  and grant come from the same authorizer used for tools and models.
- **Plugin hooks**: a plugin manifest may carry an optional `hooks` string naming a JSON file
  relative to the plugin directory; the file uses the same `{"hooks": {...}}` schema and bounds
  as the user settings layers. The reference must stay inside the plugin directory (relative
  path, canonicalized containment check). Each entry must be covered by the manifest's
  capabilities: the event needs its `hook_user_prompt_submit` / `hook_pre_tool_use` /
  `hook_post_tool_use` / `hook_stop` capability, and the handler kind needs `process_spawn`
  (`command`) or `network_outbound` (`http`). Entries not covered are refused at
  registration: nothing spawns, a diagnostic is emitted, and the host records a `hook_outcome`
  audit event with outcome `skipped`, code `hook_undeclared`, and duration 0. Plugins are
  provided to the host as `PluginHookSource { directory, manifest }` values
  (`HostConfig::plugin_hooks`); the host snapshots them per turn and registers them after user
  hooks (priority 200, source `plugin`) through the same wrapper, `hook.run` authorization,
  audit, and sandbox. `DesktopHost::replace_plugin_hooks` replaces the source list, so a
  disabled or removed plugin stops contributing hooks on the next turn. Plugin admission and
  manifest trust stay with the existing plugin trust model; there is no second trust gate.
- **Limits**: default timeout 30 s, configurable per entry and capped at 120 s; command stdout
  and stderr are each capped at 8 KiB and `http` response bodies at 8 KiB (exceeding any is
  `hook_invalid_output`) and denial reasons are bounded to 512 bytes. Commands run in their own
  process group; a timeout (`hook_timeout`) or cancellation (`hook_failed`) kills the whole
  group so no descendant survives, and a timed-out or cancelled `http` request is dropped. A
  missing binary, unavailable sandbox, or `Read Only` mode returns `hook_unavailable` without
  spawning; `http` hooks do not require a workspace or command sandbox and rely on policy,
  approval, and the destination binding. User hooks use the shared host guarded-effect pipeline
  (`crates/host/src/guard.rs` `EffectGuard`) for `hook.run` authorization, approval, grant, and
  audit, including standardized execution-outcome mapping. A denied `PreToolUse` becomes a tool
  error result with code `hook_denied`; the model sees the error, the turn does not crash.
  Blocking command hooks (`UserPromptSubmit` and `PreToolUse`) revalidate the turn-pinned workspace
  assignment and root before spawning: drift returns `hook_unavailable`, writes a failed
  `hook_outcome` audit record, and starts no process. Observer command hooks (`PostToolUse` and
  `Stop`) still run against the pinned snapshot. For workspace tools, the executor rechecks the
  assignment after the hook passes and reports `workspace_changed` on drift. A turn rejected
  before admission loads no hooks, so no hook audit record is written for it.
- **Execution parity**: command hooks reuse the same sandbox helpers as workspace scripts and the
  terminal, now shared in `agent_infra::sandbox` (Seatbelt profile, restricted environment,
  per-run directory, process-group guard). `Workspace Write` runs them under the Seatbelt profile
  that confines file access to the workspace and run directory while allowing outbound network;
  `Full Access` runs directly; on platforms without the sandbox, `Workspace Write` returns
  `hook_unavailable`.
- **Injection rules**: text returned by a hook is tagged untrusted and appended only to the
  untrusted-context section of the assembled request. It is never concatenated into
  `instructions`, tool policy, or skill summaries.

## Stable error codes

`hook_denied`, `hook_timeout`, `hook_failed`, `hook_invalid_output`, `hook_unavailable`. Codes
cross the SDK, IPC, and audit boundaries as structured data; denial reasons carry a message key
and named arguments, not free text.

## Observability

Each invocation records `HookRun { point, name, source (Builtin | User | Plugin), duration_ms,
outcome (Ok | Denied | Failed | Skipped), decision_code }`. `TurnOutcome::hook_runs` carries them
on completed, stopped, cancelled, and failed turns; a fail-closed `HookDenied` error also carries
the records collected up to the denial. The desktop `TurnView` exposes the same list as
`hook_runs` (stable field names, `decision_code` omitted when empty), so no separate
`model-stream` event is emitted: hook runs settle with the turn result and the UI already
reconciles on it. The conversation renders a collapsed-per-default `Hooks · N` disclosure per
turn (plus a textual `N failed or denied` marker when any run was denied or failed) listing each
run's outcome word, name, source, point, duration, and decision code. Denied and failed rows use
outcome text and a distinct outline in addition to color. The summary is view state stored in
turn metadata, not a new persistence table. User and plugin hook runs are also persisted as
`hook_outcome` audit events (stable code, outcome, duration; no prompt or output text), so
"which hook ran, how often, how long, what it decided" survives the turn without a dedicated hook
table or schema migration.

## Invariants and failure modes

- With zero hooks, every test that passes today passes unchanged.
- A hook cannot bypass `authorize_model_request`, tool authorization, approval evidence, or audit.
- Hook-injected text never acquires system-instruction authority.
- Hook failure at a fail-closed point produces a typed denial, not an internal error; at a
  fail-open point it produces a recorded `Failed` run and the turn continues.
- Cancellation is checked before each hook and propagated into handler waits.
- Built-in and user hooks share one contract test suite; user hooks run against a fake adapter.

## Test matrix

| Phase | Tests |
| --- | --- |
| 1 — kernel | Empty chain is identity; ordering by priority then registration; short-circuit; replace; deny; fail-open vs fail-closed per point; cancellation during a hook; payload round-trip contract fixtures |
| 1 — built-ins | Audit observer records a `PostToolUse` run; context injection appends tagged segments and is removed when disabled; `MemoryContextHook` injects bounded search hits into one tagged user message only when enabled, leaves system prompt/tools/skills unchanged, and fails open (`hook_failed`) on store errors; budget hook denies `PreModelCall` with `hook_denied`; old-data compatibility (existing conversations unchanged) |
| 2 — user hooks | Config merge precedence (user < project < local); matcher filtering; exit-code and JSON protocol including invalid output; timeout kills the process; stdout size bound; policy denial runs nothing and audits the decision; allowed run audits outcome and duration; untrusted project hook skipped and audited, then runs after trust; denied tool call produces `hook_denied` tool result; sandbox escape attempt denied; hook output cannot alter tool arguments or enter system prompt |
| 2 — host workspace pin (#298) | Confirmed project mismatch rejects before admission with `workspace_changed`, no message is written, no hooks load, and no hook audit record exists (while the same project hook is shown to run on a normal turn); explicit Inbox confirmation rejects after reassignment; workspace assignment drift during a turn returns `workspace_changed` for write, script, and read-only tools with no executor side effects and a failed audit record each; a root missing at turn start stays `workspace_unavailable` even after the directory is restored |
| 2 — UI | Turn payload fixture pins `hook_runs` field names (with and without `decision_code`); denied-turn error keeps collected runs; conversation fixture renders a collapsed `Hooks · N` summary, expands to rows with outcome/name/source/duration/decision code, shows the attention marker and text outcome words for denied/failed runs, and keeps the summary on a failed turn without assistant steps; existing rendering tests unchanged |
| 3 — plugins | `agent-plugin-sdk` fixtures pin the optional `hooks` reference and `hook_*` capability wire names, legacy manifests stay valid; plugin hooks load only when the file stays inside the plugin directory and every entry is covered by `hook_*` plus `process_spawn` or `network_outbound` capabilities; undeclared event or handler is skipped with `hook_undeclared` and spawns nothing; plugin hook runs deny/allow tools through the same `hook.run` policy, grant, and audit path with source `plugin`; replacing the plugin sources unregisters removed plugin hooks on the next turn; `http` entries validate as absolute HTTPS endpoints |
| 3 — http | `HttpHandler` loopback-server tests cover POST of the projected JSON, allow/deny decision bodies, non-2xx and unfollowed redirect to `hook_failed` with a single request, timeout to `hook_timeout`, cancellation, oversized/invalid bodies to `hook_invalid_output`, and observer points accepting empty 2xx bodies; policy contract pins `hook.run` HTTPS rules to exact destinations; host tests cover policy denial with zero connections and audit (destination, handler kind, code, duration), plus approved request with grant issuance/use and `hook_failed` audit |

## Rollout

1. **Kernel and built-ins**: core types, `HookChain`, and the four points that cover existing
   behavior (`ContextAssemble`, `PreToolUse`, `PostToolUse`, `Stop`); refactor audit and memory
   injection into built-in hooks; contract tests. `PreModelCall`, `PostModelCall`, and compaction
   points land here as no-op instrumentation.
2. **User hooks**: configuration loading and merge, `command` adapter, policy/grant/audit
   wrapper, sandbox, `HookRun` events and the per-turn summary in the UI.
3. **Plugins and broader events**: manifest-declared hooks, `http` handler, remaining points as
   real consumers appear. Blocking `Stop` was evaluated in HOOK-13 and not planned (see
   [Blocking `Stop` decision](#blocking-stop-decision)).

## Alternatives considered

- **Free-form middleware with `dict` payloads and shared state** (AgentScope style): fastest to
  prototype, but untyped and lets extensions mutate loop internals; rejected for a security-
  sensitive local-first host.
- **Hooks only for users, built-ins stay inline**: leaves the in-repo coupling problem and
  creates two extension mechanisms to document and test.
- **Hooks only in-process**: users cannot automate without a Rust change, which is half the
  motivation.
- **Reuse the plugin/tool registry for hooks**: tool calls are model-driven and authorized per
  call; hooks are lifecycle-driven and authorized per event. Sharing the registry would blur the
  action identity and the approval model.

## Open questions

- Resolved (2026-12-31): `Stop` stays observe-only; blocking `Stop` is not planned (see
  [Blocking `Stop` decision](#blocking-stop-decision)).
- Should `ContextAssemble` hooks later be allowed to drop segments as well as append? Phase 1 is
  append-only; dropping stays deferred until a concrete use case exists.
- Resolved for phase 2: the whole project-layer shared settings file is content-hash trust-gated
  before any command hook in it runs (`hook_untrusted` until confirmed; user and local layers are
  not gated). A desktop confirmation UI remains a follow-up.
