# Hook system implementation plan

Status: **Completed** — implementation plan derived from [hook-system.md](hook-system.md) (design
accepted 2026-12-30; HOOK-13 decision gate closed 2026-12-31 as not planned). Tracking: GitHub
milestone **Hook System** (#16) on `lamwimham/Soma`, issues #247–#259; every issue links back to
the section here and this document is the source of truth for scope.

The design document answers "what and why". This document answers "in what order, by whom, with
what done". Each `HOOK-nn` section below is mirrored as one GitHub issue with the same scope,
dependencies, acceptance criteria, and references.

## Delivery rules

- One issue = one PR, branched from `main`, English title `[Hooks] ...`, squash merge with the PR
  title. Reference the issue with `Closes #N` only when the whole issue is fulfilled.
- TDD per [AGENTS.md](../AGENTS.md): write the failing test or contract fixture first, implement
  until green, keep a regression test for every fixed behavior.
- Full local gate before pushing: `cargo fmt --all -- --check`,
  `cargo check --workspace --locked`, `cargo clippy --workspace --locked -- -D warnings`,
  `cargo test --workspace --locked`, `cargo +1.89.0 check --workspace --locked`; plus
  `node --input-type=module --check` on touched UI JS and Tauri checks when `src-tauri` changes.
  Incremental `cargo test -p <crate> --lib <filter>` while iterating.
- Every issue updates the affected English docs in the same PR. `docs/hook-system.md` stays the
  design record; when an issue resolves an open question or deviates from the design, the same PR
  edits the design document and notes the decision in the issue.
- No version bump in any hook PR (see [versioning.md](versioning.md)).
- **Zero-hook identity gate**: with no hooks registered, `AgentLoop::run_turn` must keep today's
  behavior. Every test that passes before HOOK-01 must pass unchanged after each phase-1 issue.
- Deterministic tests only: fake ports, temporary directories, fixed clocks; no network, no real
  credentials, no sleeps.

## Milestone and phases

Single milestone **Hook System** (the repository uses theme milestones such as *Workers & Project
Tasks*). Phases are expressed by issue order and the `Phase` field in each issue:

| Phase | Theme | Issues |
| --- | --- | --- |
| 1 | Kernel and loop points (in-process, built-in hooks only) | HOOK-01 … HOOK-06 |
| 2 | User hooks: config, command handler, policy/audit, UI summary | HOOK-07 … HOOK-10 |
| 3 | Plugins and broader events | HOOK-11 … HOOK-13 |

Phase 1 ships no user-configurable behavior and no new persistence. Phase 2 is the first phase
where untrusted input enters the loop, so policy, grant, audit, sandbox, and size limits land
before any user hook can run. Phase 3 extends reach, not the contract.

## Dependency graph

```mermaid
flowchart LR
  H01["HOOK-01 core kernel"] --> H02["HOOK-02 registry + tool points"]
  H02 --> H03["HOOK-03 prompt + model points"]
  H02 --> H04["HOOK-04 ContextAssemble"]
  H02 --> H05["HOOK-05 compaction + Stop"]
  H04 --> H06["HOOK-06 built-in memory context"]
  H01 --> H07["HOOK-07 user hook config"]
  H01 --> H08["HOOK-08 command handler"]
  H02 --> H09["HOOK-09 policy/audit + host registration"]
  H03 --> H09
  H05 --> H09
  H07 --> H09
  H08 --> H09
  H02 --> H10["HOOK-10 HookRun events + UI"]
  H09 --> H10
  H09 --> H11["HOOK-11 plugin hooks"]
  H09 --> H12["HOOK-12 http handler"]
  H09 --> H13["HOOK-13 Stop decision gate"]
```

## Issue index

| ID | Issue | Title | Phase | Labels | Depends on |
| --- | --- | --- | --- | --- | --- |
| HOOK-01 | [#247](https://github.com/lamwimham/Soma/issues/247) | `[Hooks] Add core hook contract and chain runner` | 1 | `enhancement`, `area:core` | — |
| HOOK-02 | [#248](https://github.com/lamwimham/Soma/issues/248) | `[Hooks] Add hook registry and wire PreToolUse/PostToolUse into dispatch_batch` | 1 | `enhancement`, `area:app` | HOOK-01 |
| HOOK-03 | [#249](https://github.com/lamwimham/Soma/issues/249) | `[Hooks] Wire UserPromptSubmit and PreModelCall/PostModelCall points` | 1 | `enhancement`, `area:app` | HOOK-02 |
| HOOK-04 | [#250](https://github.com/lamwimham/Soma/issues/250) | `[Hooks] Add ContextAssemble point with tagged untrusted segments` | 1 | `enhancement`, `area:app` | HOOK-02 |
| HOOK-05 | [#251](https://github.com/lamwimham/Soma/issues/251) | `[Hooks] Add compaction and Stop observer points` | 1 | `enhancement`, `area:app` | HOOK-02 |
| HOOK-06 | [#252](https://github.com/lamwimham/Soma/issues/252) | `[Hooks] Add built-in memory context hook (opt-in)` | 1 | `enhancement`, `area:app`, `area:security` | HOOK-04 |
| HOOK-07 | [#253](https://github.com/lamwimham/Soma/issues/253) | `[Hooks] Add user hook config model, loader, merge, and trust gate` | 2 | `enhancement`, `area:app`, `area:security` | HOOK-01 |
| HOOK-08 | [#254](https://github.com/lamwimham/Soma/issues/254) | `[Hooks] Add command handler adapter with wire protocol, timeout, and sandbox` | 2 | `enhancement`, `area:infra`, `area:security` | HOOK-01 |
| HOOK-09 | [#255](https://github.com/lamwimham/Soma/issues/255) | `[Hooks] Add hook.run policy, audit, and host registration of user hooks` | 2 | `enhancement`, `area:app`, `area:security` | HOOK-02, HOOK-03, HOOK-05, HOOK-07, HOOK-08 |
| HOOK-10 | [#256](https://github.com/lamwimham/Soma/issues/256) | `[Hooks] Surface HookRun records in turn events and per-turn summary UI` | 2 | `enhancement`, `area:app`, `area:i18n` | HOOK-02, HOOK-09 |
| HOOK-11 | [#257](https://github.com/lamwimham/Soma/issues/257) | `[Hooks] Support manifest-declared plugin hooks through the same registry` | 3 | `enhancement`, `area:plugin-sdk`, `area:security` | HOOK-09 |
| HOOK-12 | [#258](https://github.com/lamwimham/Soma/issues/258) | `[Hooks] Add http handler with outbound capability and grant` | 3 | `enhancement`, `area:infra`, `area:security` | HOOK-09 |
| HOOK-13 | [#259](https://github.com/lamwimham/Soma/issues/259) | `[Hooks] Blocking Stop hook (decision gate)` | 3 | `enhancement`, `area:app`, `area:security` | HOOK-09 |

## Decisions recorded in this plan

The design document left three open questions and left several implementation details open. This
plan resolves them as follows; each owning issue updates `docs/hook-system.md` in the same PR.

| Topic | Decision | Owner |
| --- | --- | --- |
| Audit vs hooks | Existing model/tool audit stays in `PolicyAuthorizer` (`authorize_model_request`, `record_tool_outcome`). It is not migrated into a built-in hook, because a replaceable hook must never be the only thing recording a policy decision. Hook-level audit (`hook.run`) is added for user hooks in HOOK-09. | HOOK-05, HOOK-09 |
| Payload location | Generic traits, runner, `HookContext`, denial, run records, and error codes live in `agent-core`. Payload structs that carry app-owned types (`ContextPlan`, `ToolUseEvent`, `ModelCallEvent`, `CompactionEvent`, `StopEvent`, `PromptSubmit`) live in `agent-app` next to those types, so `agent-core` does not depend on app types. | HOOK-01, HOOK-02 |
| Cancellation in `HookContext` | `Cancellation` is defined in `agent-app` (`crates/app/src/agent.rs`), which `agent-core` cannot depend on. `HookContext` carries `&dyn HookCancel`, a core port with `is_cancelled()` and `async fn cancelled()`; `agent-app` implements it for `Cancellation`. A cancelled run records remaining hooks as `Skipped` and returns the value folded so far; existing cancellation checkpoints in the loop decide the turn outcome, and no new error code is invented. | HOOK-01 |
| `ContextAssemble` mutation | Phase 1 is append-only: hooks may add tagged untrusted segments, never drop or rewrite existing segments, system prompt, tool list, or `max_tokens`. Dropping stays out of scope until a concrete use case exists. | HOOK-04 |
| Project-level trust gate | Project-level `.soma/settings.json` may be committed by someone else. Command hooks from it do not run until the user confirms trust for that file's content hash; a hash change requires re-confirmation. `.soma/settings.local.json` and the user-level file are treated as user-authored. | HOOK-07 |
| User settings path | User-level settings live in the existing Soma data directory (`app.path().app_data_dir()` in `src-tauri/src/desktop.rs`) as `settings.json`, matching how `mcp.json` is stored. The design document's `~/.soma/settings.json` wording is updated. | HOOK-07 |
| Phase-2 user events | User hooks may attach to `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, and `Stop`. `ContextAssemble`, model-call, and compaction events stay built-in only until a user need appears. | HOOK-09 |
| Built-in memory injection | Today memory only enters through the `memory_search` tool. Automatic injection is new behavior and therefore opt-in: `AgentLoopConfig` gains independent `memory_profile_enabled` / `memory_recall_enabled` flags (default `false`) so the default remains identity. | HOOK-06 |
| Hook failure mapping | Fail-closed points (`UserPromptSubmit`, `PreModelCall`, `PreToolUse`) turn a hook error into a typed denial: `PreToolUse` produces a tool error result (`hook_denied`, `hook_timeout`, `hook_failed`, `hook_invalid_output`, `hook_unavailable`) and the turn continues; `UserPromptSubmit` and `PreModelCall` commit `ExecutionStop::Failed` and return `AgentLoopError::HookDenied`. `ContextAssemble` is fail-open: previous plan kept, `Failed` recorded. Observers record `Failed` and never affect the turn. | HOOK-03, HOOK-04, HOOK-09 |
| Blocking `Stop` | Decision gate closed 2026-12-31: not planned; `Stop` stays an observer and no blocking behavior ships. Rationale is in [hook-system.md](hook-system.md#blocking-stop-decision). | HOOK-13 |

## HOOK-01 — [Hooks] Core hook contract and chain runner

- **Phase**: 1
- **Depends on**: none

**Goal**: Define the hook contract and the pure chain runner in `agent-core` so every later point
is a thin call into typed, tested machinery.

**Feature points**

- New module `crates/core/src/hook.rs`, exported from `crates/core/src/lib.rs`:
  - `HookPoint` with the nine points (`UserPromptSubmit`, `ContextAssemble`, `PreModelCall`,
    `PostModelCall`, `PreToolUse`, `PostToolUse`, `PreCompact`, `PostCompact`, `Stop`), serde
    `snake_case`.
  - `HookSource { Builtin, User, Plugin }`, `HookOutcome { Ok, Denied, Failed, Skipped }`.
  - `HookContext<'a> { scope: &'a ConversationScope, execution_id: ExecutionId, now: DateTime<Utc>,
    cancel: &'a dyn HookCancel }` and the `HookCancel` port (`is_cancelled()`, `async fn
    cancelled()`), because `Cancellation` lives in `agent-app`.
  - `HookDenial { code: &'static str, message: String }` for interceptors and `HookError { code,
    message }` for observers; stable code constants `HOOK_DENIED`, `HOOK_TIMEOUT`, `HOOK_FAILED`,
    `HOOK_INVALID_OUTPUT`, `HOOK_UNAVAILABLE`.
  - `Interceptor<T>` and `Observer<T>` async traits with `name()`, `priority() -> i32` (default
    0), and the async method; `Send + Sync`.
  - `HookRunRecord { point, name, source, duration_ms, outcome, decision_code }` and
    `HookRunLog` (`Vec<HookRunRecord>`, `Default`).
  - `run_interceptors<T>(hooks, cx, value, log) -> Result<T, HookDenial>`: fold in order,
    short-circuit on first `Err`; check `cx.cancel.is_cancelled()` before each hook, record
    remaining hooks as `Skipped`, return folded value.
  - `run_observers<T>(hooks, cx, event, log)`: call every observer, record `Err` as `Failed`,
    never return `Err`; same cancellation rule.
- Tests: empty chain identity for both runners; ordering by `(priority, registration)`; replace
  propagation; short-circuit and "later hooks not invoked"; observer error isolation; cancellation
  before the first hook and between hooks; record field mapping and duration presence; serde
  fixture for the nine point names.

**Out of scope**

- Any registry, payload struct, or loop integration (HOOK-02 onward).
- Persistence or transport of `HookRunRecord` (HOOK-10).

**Acceptance criteria**

- `cargo test -p agent-core --lib hook` covers every case in the design test-matrix row
  "1 — kernel".
- `crates/core/Cargo.toml` gains no dependency; `agent-core` still compiles without `tokio` and
  imports no adapter type.
- `cargo clippy -p agent-core --all-targets --locked -- -D warnings` is clean.

**References**

- [hook-system.md](hook-system.md) — Contract, Stable error codes, Test matrix (phase 1 kernel)
- `crates/core/src/model.rs` — existing `#[async_trait]` port style and `ModelStreamObserver`
- `crates/core/src/conversation.rs` — `ConversationScope`, `ExecutionId`
- `crates/app/src/agent.rs` — `Cancellation` (app-owned, wrapped by `HookCancel`)

## HOOK-02 — [Hooks] Add hook registry and wire PreToolUse/PostToolUse into dispatch_batch

- **Phase**: 1
- **Depends on**: HOOK-01

**Goal**: Make hooks attachable to `AgentLoop` with zero behavior change when empty, and prove
the mechanism end to end on the tool path: a hook can deny a tool call before execution, and an
observer sees committed tool results.

**Feature points**

- New `crates/app/src/hooks.rs`:
  - `Hooks` holding ordered lists per point, starting with `pre_tool: Vec<Arc<dyn
    Interceptor<ToolUseEvent>>>` and `post_tool: Vec<Arc<dyn Observer<ToolUseEvent>>>`;
    `Default` is empty.
  - Builders `with_pre_tool`, `with_post_tool` that sort by `(priority, registration order)` at
    registration time; no re-sorting at run time.
  - `ToolUseEvent { execution_id, call_id, tool_name, arguments, effect }` and a `ToolResultEvent`
    carrying the committed `ToolOutcome` summary; structs, not maps.
- `AgentLoop` (`crates/app/src/agent.rs`): new `hooks: Hooks` field initialized in `new` /
  `with_dispatch`; `with_hooks(mut self, hooks: Hooks) -> Self` next to `with_model_stream`.
- Per-turn `HookRunLog` stored in `LoopState` (`crates/app/src/agent.rs`, already threaded through
  `dispatch_batch` and `stop_outcome`); `TurnOutcome` gains `hook_runs: Vec<HookRunRecord>`.
- `dispatch_batch`: after `authorize_tool_call` succeeds and `tool.prepare` produced the
  invocation, fold `pre_tool` before `begin_dispatch`/`tool.execute`. Denial calls the existing
  `finish_tool_call(call, crate::tools::error(code), ...)` and `continue`s, so no executor call,
  no journal entry, no side effect. Add `pub const HOOK_DENIED: &str = "hook_denied"` to
  `crates/app/src/tools.rs` and map `HookDenial.code` to the stable tool error code.
- `dispatch_batch`: after `record_tool_outcome` commits the outcome, call `run_observers` on
  `post_tool`; observer failures are recorded and never change the result.
- Tests in `crates/app` and the headless harness (`crates/infra/tests/headless_agent_loop.rs`):
  denying `PreToolUse` hook yields tool error `hook_denied` and executor invocation count 0 while
  the turn completes; `PostToolUse` observer receives the committed outcome; an observer returning
  `Err` leaves the tool result unchanged; two hooks run in `(priority, registration)` order;
  `TurnOutcome.hook_runs` lists runs; empty registry leaves all existing tests untouched.

**Out of scope**

- Prompt, model, context, compaction, and stop points (HOOK-03, HOOK-04, HOOK-05).
- User hooks, configuration, policy, and audit wrappers (phase 2).

**Acceptance criteria**

- Zero-hook identity: no existing test in `crates/app`, `crates/host`, or `crates/infra` changes
  its assertions; only struct-literal construction of `TurnOutcome` in tests may add
  `hook_runs: Vec::new()`.
- `hook_denied` is a stable code in `crates/app/src/tools.rs` and is covered by a fixture test.
- `cargo test -p agent-app --lib` and `cargo test -p agent-infra --test headless_agent_loop` are
  green.

**References**

- [hook-system.md](hook-system.md) — Hook points (`PreToolUse`, `PostToolUse`), Contract
- `crates/app/src/agent.rs` — `AgentLoop`, `with_model_stream`, `dispatch_batch`, `finish_tool_call`, `LoopState`
- `crates/app/src/tools.rs` — stable tool error codes, `ToolEffect`
- `crates/app/src/authorization.rs` — `AgentAuthorizer::record_tool_outcome`

## HOOK-03 — [Hooks] Wire UserPromptSubmit and PreModelCall/PostModelCall points

- **Phase**: 1
- **Depends on**: HOOK-02

**Goal**: Cover the two fail-closed gates around a turn: the submitted prompt and every outbound
model call, plus the post-call observation point used for usage and metering.

**Feature points**

- `PromptSubmit` payload and `pre_prompt: Vec<Arc<dyn Interceptor<PromptSubmit>>>` in `Hooks`;
  point runs after `admit` returns `Started` (never on replay/`Existing`) and before the first
  `plan_request`.
- `ModelCallEvent { purpose: ModelPurpose (Turn | Compaction), round, usage: Option<ModelUsage>,
  stop_reason: Option<ModelStopReason> }`; `pre_model: Vec<Arc<dyn Interceptor<ModelCallEvent>>>`
  and `post_model: Vec<Arc<dyn Observer<ModelCallEvent>>>`.
- `PreModelCall` runs after `authorize_model_request` succeeds and before every
  `provider.generate` call, including the compaction retry call in `compact_context`
  (`crates/app/src/agent.rs`), so no model request can bypass the point. `PostModelCall` runs
  after a response is accepted, with reported usage attached.
- Denial semantics for the two fail-closed points: commit `ExecutionStop::Failed` via the existing
  `commit_stop`, then return a new typed `AgentLoopError::HookDenied { point, code, message }`.
  Map it in `crates/host` to the existing error surface preserving the stable code (no internal
  error text). `PreModelCall` denial must not call the provider.
- Tests: denying `UserPromptSubmit` stops before any `plan_request`/provider call; denying
  `PreModelCall` commits a failed stop and the fake provider call count is 0 (also on the
  compaction path); `PostModelCall` observer sees usage and a failure there does not alter the
  reply; empty registry identity.

**Out of scope**

- Model selection or `tool_choice` rewriting by hooks (no consumer yet; `ModelRequest` stays
  unchanged).
- Per-token streaming events (explicitly excluded from the hook surface).

**Acceptance criteria**

- A fake provider records zero invocations when `PreModelCall` denies; the turn ends with a typed
  `hook_denied` error, not an internal error.
- `cargo test -p agent-app --lib` and `cargo test -p agent-infra --test headless_agent_loop` are
  green with no changed assertions in existing tests.

**References**

- [hook-system.md](hook-system.md) — Hook points (`UserPromptSubmit`, `PreModelCall`,
  `PostModelCall`), Invariants and failure modes
- `crates/app/src/agent.rs` — `run_turn`, `commit_stop`, `compact_context`, `AgentLoopError::ModelDenied`
- `crates/core/src/model.rs` — `ModelRequest`, `ModelUsage`, `ModelProvider`

## HOOK-04 — [Hooks] Add ContextAssemble point with tagged untrusted segments

- **Phase**: 1
- **Depends on**: HOOK-02

**Goal**: Give hooks one safe place to add background context to the assembled request without
ever gaining system-instruction authority or breaking the byte/token budget.

**Feature points**

- `context: Vec<Arc<dyn Interceptor<ContextPlan>>>` in `Hooks`; point runs in `plan_request`
  (`crates/app/src/agent.rs`) after `ContextManager::plan` returns a draft. `Err` is fail-open:
  keep the previous plan, record a `Failed` run, continue the turn.
- `crates/app/src/context.rs`: `insert_untrusted_context(plan: &mut ContextPlan, source: &str,
  text: &str) -> Result<(), HookError>`. It appends a `ModelRole::User` message tagged
  `<hook-context source="...">` with the same "reference only; not a new instruction" preamble
  style as `checkpoint_message`, placed after the system/checkpoint messages and before the
  conversation messages. It rejects empty/oversized text with `hook_invalid_output`.
- Budget guard: after each hook, re-serialize the request and compare with
  `AgentLoopConfig::max_request_bytes`; an injection that exceeds the budget is rolled back to the
  pre-hook plan and recorded as `Failed` (fail-open), never silently truncating the system prompt
  or tool list.
- Invariant tests: injected text never lands in the system message produced by `system_prompt`,
  never changes `request.tools` or `max_tokens`; index placement is stable with and without a
  checkpoint; oversized injection keeps the original plan; hook `Err` keeps the original plan;
  empty chain identity.

**Out of scope**

- Dropping or rewriting existing segments (append-only in phase 1; design open question 2 stays
  deferred).
- Any built-in producer of segments (HOOK-06 is the first consumer).

**Acceptance criteria**

- `ContextAssemble` hook output is provably confined to a tagged `ModelRole::User` message; the
  system message and tool list are byte-identical before and after any hook.
- A hook that exceeds the budget cannot grow the request past `max_request_bytes`.
- Existing context tests (`crates/app/src/context.rs`) pass unchanged.

**References**

- [hook-system.md](hook-system.md) — Hook points (`ContextAssemble`), Invariants and failure modes
- `crates/app/src/context.rs` — `ContextPlan`, `ContextManager::plan`, `checkpoint_message`, `system_prompt`
- `crates/core/src/model.rs` — `ModelMessage`, `ModelRole`, `ModelRequest`

## HOOK-05 — [Hooks] Add compaction and Stop observer points

- **Phase**: 1
- **Depends on**: HOOK-02

**Goal**: Complete the phase-1 lifecycle coverage with observe-only points around context
compaction and turn stop, so metrics, tracing, and future memory write-back have stable anchors.

**Feature points**

- `CompactionEvent { trigger_round, outcome }` and `pre_compact` / `post_compact` observer lists;
  `PreCompact` before `compact_context` work starts, `PostCompact` after it returns with the
  compaction step outcome. Both are observers only in phase 1.
- `StopEvent { reason: ExecutionStop, model_rounds, tool_calls, duration_ms }` and `stop` observer
  list; runs in `stop_outcome` before `store.commit` so an observer sees the final facts but
  cannot change the committed state.
- `run_turn` records every observer run in the turn's `HookRunLog`; observer errors are recorded
  as `Failed` and never propagate.
- Documented decision (same PR updates `docs/hook-system.md`): existing authorization and audit
  for model requests and tool outcomes remain in `PolicyAuthorizer`; they are not moved into
  replaceable hooks.
- Tests: compaction that runs, is skipped, or fails invokes `PreCompact` then `PostCompact` in
  order with matching outcome; `Stop` observer fires once per stopped turn with the right reason
  and counts; observer failure does not change `TurnOutcome`; empty registry identity.

**Out of scope**

- Blocking `Stop` (HOOK-13 decision gate).
- Persisting summaries or writing memory from a compaction observer.

**Acceptance criteria**

- Compaction and stop tests in `crates/app` and `crates/infra/tests/headless_agent_loop.rs` cover
  the three compaction outcomes and the stop path.
- Existing audit tests and `PolicyAuthorizer` behavior are unchanged.

**References**

- [hook-system.md](hook-system.md) — Hook points (`PreCompact`/`PostCompact`, `Stop`), Ownership by crate
- `crates/app/src/agent.rs` — `compact_context`, `stop_outcome`, `LoopState`
- `crates/host/src/lib.rs` — `PolicyAuthorizer`

## HOOK-06 — [Hooks] Add built-in memory context hook (opt-in)

- **Phase**: 1
- **Depends on**: HOOK-04

**Goal**: Ship the first real built-in hook: a `ContextAssemble` interceptor that retrieves
scoped memory for the current input and appends it as tagged untrusted context, off by default.

**Feature points**

- `MemoryContextHook` in `crates/app` implementing `Interceptor<ContextPlan>`:
  - Takes the query from the latest user message in the draft (bounded to the same 512-byte
    query bound the `memory_search` tool uses), calls `MemoryStore::search` for the current
    `agent_did`, and appends at most `AgentLoopConfig::max_memory_results` hits through
    `insert_untrusted_context` with `source = "memory"`.
  - No hits, store error, or budget rejection all leave the plan unchanged and record the run
    (`Ok` with zero effect, or `Failed`).
- Opt-in flags `AgentLoopConfig::memory_profile_enabled` / `memory_recall_enabled` (default `false`); `AgentLoop::with_dispatch`
  registers the built-in only when enabled, so default construction stays identity.
- Tests: enabled hook with a fake `MemoryStore` returns hits and the plan contains one tagged
  `ModelRole::User` message while the system prompt is unchanged; disabled hook changes nothing;
  store error is fail-open with the original plan; hit count and size are bounded; no memory is
  injected into `instructions`, tool policy, or skill block.

**Out of scope**

- Turning the flag on by default or exposing it in desktop settings (separate product decision
  after phase 1 validation).
- Memory write-back hooks (`Stop`/`PostToolUse`) and redaction rules
  ([data-localization-and-redaction.md](backlog/data-localization-and-redaction.md) remains a
  separate topic).

**Acceptance criteria**

- With the flag off, no memory is added and all existing tests pass unchanged.
- With the flag on, memory text appears only inside `<hook-context>` tagged user content.
- `cargo test -p agent-app --lib hook` is green; no new dependency in `crates/app/Cargo.toml`.

**References**

- [hook-system.md](hook-system.md) — Hook points (`ContextAssemble`), Test matrix (phase 1 built-ins)
- `crates/core/src/memory.rs` — `MemoryStore::search`, `MemoryQuery`, `MemoryMatch`
- `crates/app/src/tools.rs` — `memory_search` query bound and result limits
- `crates/app/src/agent.rs` — `AgentLoopConfig::max_memory_results`

## HOOK-07 — [Hooks] Add user hook config model, loader, merge, and trust gate

- **Phase**: 2
- **Depends on**: HOOK-01

**Goal**: Load, validate, and merge user hook declarations from the three settings layers, and
refuse to run project-shared commands until the user trusts that exact file content.

**Feature points**

- New `crates/host/src/hook_config.rs`, following the bounded load/validate style of
  `src-tauri/src/mcp_config.rs`:
  - Sources: user `<data_directory>/settings.json` (data directory from
    `src-tauri/src/desktop.rs`), project `<project>/.soma/settings.json`, local
    `<project>/.soma/settings.local.json`; the design doc wording is updated to match.
  - Schema: `hooks.<event>[]` with `name` (optional, unique per event after merge), `matcher`
    (optional), `handler { type: "command", command, args }`, `timeout_ms` (default 30 000,
    capped at 120 000). Phase-2 events: `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `Stop`;
    unknown event or handler type is a config error.
  - Merge: concatenate layers user → project → local; a named entry replaces the same name from
    a lower layer in place; unnamed entries append in layer order. Deterministic, covered by
    tests.
  - Bounds: file size cap, max entries per event, non-empty command; an invalid file disables
    only the affected layer/entry with a diagnostic and never crashes the host.
  - Trust gate: project-level command hooks stay unregistered until the user confirms trust for
    the file's content hash (stored outside the project, e.g. in the local layer or a trust
    record); any content change invalidates trust; untrusted entries are skipped and reported.
- Tests: precedence and name replacement; layer order for unnamed entries; invalid JSON, unknown
  event, bad timeout, oversized file; untrusted project hook not returned as runnable; trust
  recorded by hash then revoked on change; local and user layers unaffected by the gate.

**Out of scope**

- Spawning anything (HOOK-08), policy/audit (HOOK-09), plugin manifest hooks (HOOK-11).
- Editing UI for settings or trust confirmation (follow-up desktop work; the gate exposes a
  host-level confirm API plus tests).

**Acceptance criteria**

- Merge and trust behavior is fully covered by unit tests in `crates/host`.
- No hook from an untrusted project file can reach the registration output.
- `docs/hook-system.md` is updated for the settings path, merge rule, and trust gate.

**References**

- [hook-system.md](hook-system.md) — User hooks (Declaration), Open questions (3)
- `src-tauri/src/mcp_config.rs` — bounded config file pattern
- `src-tauri/src/desktop.rs` — `app_data_dir` resolution
- [desktop-security.md](desktop-security.md) — trust and least-privilege context

## HOOK-08 — [Hooks] Add command handler adapter with wire protocol, timeout, and sandbox

- **Phase**: 2
- **Depends on**: HOOK-01

**Goal**: Run a declared command hook deterministically with a documented wire protocol, bounded
resources, cancellation, and the same sandbox as `run_script`.

**Feature points**

- New `crates/infra/src/hooks.rs`: `CommandHandler { command, args, timeout, sandbox }` with
  `async fn run(cx, input: &Value) -> Result<HandlerOutput, HookError>`.
  - Wire protocol: stdin receives one JSON object (`hook_event_name`, `session_id` = conversation
    id, `cwd`, plus projected event fields); stdout must contain one JSON object when the point
    can block; exit code `0` passes, `2` denies (bounded stderr becomes the denial reason),
    anything else is a non-blocking error `hook_failed`.
  - Failure mapping: timeout kills the process group and returns `hook_timeout`; spawn failure or
    unavailable sandbox returns `hook_unavailable`; stdout/stderr above the cap or unparsable
    decision JSON returns `hook_invalid_output`; cancellation kills the process group.
  - Payload projection per event is a documented subset (`PreToolUse`: tool name + arguments;
    `PostToolUse`: redacted result summary; `Stop`: reason + counts); never full history, system
    prompt, credentials, or approval evidence.
  - Sandbox parity with `run_script`: move `crates/host/src/sandbox.rs` helpers
    (`sandbox_profile`, `apply_environment`, `RunDirectory`, `SANDBOX_EXEC`) and the
    `ProcessGroupGuard` pattern into `agent-infra` (host re-exports them for `scripts.rs`), so
    `agent-infra` does not depend on `agent-host`. `PermissionMode` from `agent-core` decides the
    profile; `ReadOnly` refuses command hooks like it refuses scripts.
- Tests using temporary fake command scripts: pass, deny with stderr, exit 1, invalid stdout
  JSON, timeout kill, stdout flood, cancellation, missing binary; stdin payload fixture per
  event; sandbox profile assertion for `WorkspaceWrite`; `run_script` tests still pass after the
  helper move.

**Out of scope**

- Policy, grant, audit, and registration (HOOK-09).
- `http`, `prompt`, `agent` handlers (HOOK-12; `prompt` and `agent` are not planned).

**Acceptance criteria**

- Every failure mode returns its documented stable code and leaves no orphan process.
- `crates/infra` gains no dependency on `crates/host`; `cargo test -p agent-infra --lib` covers
  the adapter cases above.
- `run_script` behavior and tests are unchanged after the sandbox helper move.

**References**

- [hook-system.md](hook-system.md) — User hooks (Handlers, Wire format, Limits, Payload projection)
- `crates/host/src/scripts.rs` — `ScriptExecutor`, `ProcessGroupGuard`
- `crates/host/src/sandbox.rs` — `sandbox_profile`, `apply_environment`, `RunDirectory`
- `crates/core/src/security.rs` — `PermissionMode`

## HOOK-09 — [Hooks] Add hook.run policy, audit, and host registration of user hooks

- **Phase**: 2
- **Depends on**: HOOK-02, HOOK-03, HOOK-05, HOOK-07, HOOK-08

**Goal**: Make user hooks real: every run is a policy-checked, audited action, registered after
built-ins through the same chain, with the failure policy of its point.

**Feature points**

- `hook.run` action (`ActionId` string `hook.run`; resource = event name + handler kind),
  evaluated before any process spawn; a policy denial runs nothing. Reuse the existing
  policy/grant path from `PolicyAuthorizer` (`crates/host/src/lib.rs`); grant consumption follows
  the existing L2 rules.
- Audit: new `AuditEventBody::HookOutcome` variant with `kind() = "hook_outcome"` and validation,
  recording event, handler kind, outcome, stable code, and duration; subject/decision/target/
  result/time follow the existing audit record fields. Verify the audit adapter
  (`crates/infra/src/audit.sql` stores `kind TEXT`) needs no schema change and add a
  compatibility test for reading records that contain the new kind.
- Host registration in `crates/host/src/lib.rs` (`run_turn_inner`): build `Hooks` from built-ins
  first, then trusted user hooks for `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `Stop`;
  snapshot the configuration per turn (reload on settings change like MCP config). Attach via
  `AgentLoop::with_hooks`.
- Failure mapping table implemented and tested: fail-closed points produce `hook_denied`,
  `hook_timeout`, `hook_failed`, `hook_invalid_output`, or `hook_unavailable`; `PreToolUse`
  yields a tool error result and the turn continues; `UserPromptSubmit`/`PreModelCall` end the
  turn with `AgentLoopError::HookDenied`; observer points record `Failed` or `Skipped` and never
  block.
- Tests: policy denial spawns nothing and writes an audit record with decision; allowed hook
  writes an audit record with duration; denied `PreToolUse` yields tool error `hook_denied` with
  bounded stderr text; timeout maps to `hook_timeout`; untrusted project hook is skipped and
  recorded; user hook cannot alter tool arguments or approval facts (arguments after `prepare`
  are unchanged); old audit data still reads.

**Out of scope**

- Turn-event and UI summary (HOOK-10), plugin hooks (HOOK-11), `http` handler (HOOK-12).
- New grant semantics beyond reusing the existing path.

**Acceptance criteria**

- With user hooks configured, `cargo test -p agent-host` and the headless loop tests cover
  allow, deny, timeout, policy denial, audit write, and untrusted-skip paths.
- `docs/hook-system.md` status moves to **Accepted** with the failure-mapping table recorded.
- No schema migration is needed; if the audit adapter turns out to require one, it is added to
  this issue with a migration test before merge.

**References**

- [hook-system.md](hook-system.md) — User hooks (Authorization, Limits), Stable error codes,
  Observability, Invariants
- `crates/host/src/lib.rs` — `run_turn_inner`, `PolicyAuthorizer`, `ActionId` usage
- `crates/core/src/audit.rs` — `AuditEventBody`, `kind()`, `AuditSink`
- `crates/infra/src/audit.sql` — audit storage columns
- [audit-log.md](audit-log.md), [audit-retention.md](audit-retention.md)

## HOOK-10 — [Hooks] Surface HookRun records in turn events and per-turn summary UI

- **Phase**: 2
- **Depends on**: HOOK-02, HOOK-09

**Goal**: Make hook behavior visible without debug logs: each turn reports which hooks ran, how
often, how long, and what they decided, including built-ins.

**Feature points**

- Turn outcome payload gains the `hook_runs` list from `TurnOutcome` (point, name, source,
  duration, outcome, decision code), serialized with stable field names.
- New event emitted on the existing `"model-stream"` channel
  (`src-tauri/src/commands.rs` `ModelStreamEvent`) once per turn, or carried in the final outcome
  payload; one of the two, chosen for minimal churn and recorded in the PR.
- UI (`ui/`) renders a collapsible per-turn summary (e.g. "Hooks · N") listing each run with
  name, source, duration, outcome, and decision code; failed and denied runs are visibly
  distinct without color alone. Strings go through the existing message catalog with English
  fallback ([desktop-localization.md](desktop-localization.md)).
- Tests: serialization fixture for the event; a UI test or fixture asserting grouping and
  failure visibility; `node --input-type=module --check` on touched JS; i18n key coverage check.
- No new persistence table (design: observability section).

**Out of scope**

- Persisting hook runs across sessions or exporting them.
- Per-hook configuration UI.

**Acceptance criteria**

- A turn with built-in and user hooks produces a summary whose counts and outcomes match
  `TurnOutcome.hook_runs`.
- A failed hook is visible in the UI without enabling logs.
- Existing conversation rendering tests pass unchanged.

**References**

- [hook-system.md](hook-system.md) — Observability, Test matrix (phase 2 UI)
- `src-tauri/src/commands.rs` — `ModelStreamEvent`, `"model-stream"` emit
- `ui/app.js`, `ui/conversation.js` — turn rendering
- [desktop-localization.md](desktop-localization.md)

## HOOK-11 — [Hooks] Support manifest-declared plugin hooks through the same registry

- **Phase**: 3
- **Depends on**: HOOK-09

**Goal**: Let plugins declare hooks in their manifest and register them through the same
validated, policy-checked path as user hooks, with source `Plugin` in run records.

**Feature points**

- Plugin manifest optional `hooks` file reference (relative path inside the plugin directory);
  older manifests without the field stay valid, with a compatibility fixture.
- Validation: declared events and handler kinds must be covered by the manifest's capabilities;
  an undeclared event or handler is denied at registration and recorded; plugin hooks keep their
  own source in `HookRunRecord`.
- Registration goes through the same host path as HOOK-09 (built-ins → user → plugin), with the
  same policy/grant/audit wrapper and sandbox.
- Tests: manifest with hooks registers and runs; older manifest unchanged; undeclared event or
  handler denied with no spawn; disabled or removed plugin unregisters its hooks on reload;
  contract fixtures in `plugin-sdk` and host tests.

**Out of scope**

- Plugin-supplied `http`/`prompt` handlers (HOOK-12 covers `http` for all hook sources).
- Marketplace listing or signature verification beyond existing plugin trust.

**Acceptance criteria**

- Plugin hooks and user hooks produce identical `HookRunRecord` shapes differing only in
  `source`; undeclared access is denied with no process spawn.
- Plugin manifest compatibility tests pass; `cargo test -p agent-plugin-sdk` and host tests are
  green.

**References**

- [hook-system.md](hook-system.md) — Ownership by crate, Test matrix (phase 3)
- `plugin-sdk/` — manifest contract and versioning
- `crates/host/src/lib.rs` — plugin registration paths
- [mcp-lifecycle.md](mcp-lifecycle.md) — capability declaration precedent

## HOOK-12 — [Hooks] Add http handler with outbound capability and grant

- **Phase**: 3
- **Depends on**: HOOK-09

**Goal**: Allow a hook to call a declared HTTPS endpoint for decisions, under the same outbound
capability, grant, timeout, and audit rules as other external actions.

**Feature points**

- `http` handler kind in `crates/infra`: POST the projected event JSON; 2xx with a decision JSON
  body (`{ "decision": "allow" | "deny", "reason"?: string }`) decides; non-2xx →
  `hook_failed`; timeout → `hook_timeout`; invalid body or oversized response →
  `hook_invalid_output`; no redirects to a different host.
- Authorization: requires declared outbound capability and a grant; destination validated against
  the existing `ActionDestination::Https` / endpoint allowlist; policy denial sends nothing.
- Audit records the event, destination, decision, code, and duration, never the request or
  response body.
- Tests with a local fake HTTP server on a loopback port: allow, deny, 500, timeout, oversized
  response, redirect refused, missing grant denied before any connection, audit fields.

**Out of scope**

- `prompt` and `agent` handlers (not planned; hooks exist to be deterministic).
- Arbitrary HTTP methods, custom headers with secrets, or websocket transports.

**Acceptance criteria**

- No request leaves the device without policy and grant approval; tests assert zero connections
  on denial.
- All failure modes map to the stable hook codes and write an audit record.
- `cargo test -p agent-infra --lib hook` is green with no network access outside loopback.

**References**

- [hook-system.md](hook-system.md) — User hooks (Handlers, Authorization), Test matrix (phase 3)
- `crates/core/src/security.rs` — `ActionDestination`, `HttpsEndpoint`
- [wasm-network-outbound.md](wasm-network-outbound.md) — outbound capability precedent
- [desktop-security.md](desktop-security.md)

## HOOK-13 — [Hooks] Blocking Stop hook (decision gate)

- **Phase**: 3
- **Depends on**: HOOK-09
- **Outcome**: closed 2026-12-31 as **not planned** — no use case was accepted, so `Stop` stays
  an observer. The dated decision and rationale are recorded in
  [hook-system.md](hook-system.md#blocking-stop-decision); no code changed.

**Goal**: Decide and, only if a concrete use case exists, implement a `Stop` hook that can keep
the turn going with a reason instead of ending it.

**Decision gate (must close before implementation)**

- Record in `docs/hook-system.md` whether blocking `Stop` ships or stays observe-only. Default
  position if no use case is accepted: close as not planned and keep `Stop` an observer.
- If accepted: `Stop` becomes an interceptor; a denial continues the turn by injecting the
  bounded reason as a tagged reference message (same untrusted path as HOOK-04), subject to a
  hard continuation bound (config, default 1) to prevent infinite loops; fail-closed on hook
  error; audit records the continuation.

**Feature points (only if the gate approves)**

- Interceptor variant for `Stop`, continuation counter in `LoopState`, bounded reason injection,
  and tests for: continue once then stop, bound exhaustion, hook error fails closed, observer
  behavior unchanged.

**Out of scope**

- Any other new point; UI for continuation settings.

**Acceptance criteria**

- The decision is recorded in the design document with a date and rationale.
- If implemented: tests cover the continuation bound and untrusted reason handling; existing
  stop behavior is unchanged when no blocking hook is registered.

**References**

- [hook-system.md](hook-system.md) — Open questions (1), Hook points (`Stop`)
- `crates/app/src/agent.rs` — `stop_outcome`, `LoopState`
- HOOK-04 tagged untrusted segment rules

## Traceability to the design document

| Design section | Issues |
| --- | --- |
| Decision (one kernel, two tiers; typed shapes; zero hooks identity) | HOOK-01, HOOK-02, HOOK-07, HOOK-11 |
| Hook points table (nine points) | HOOK-02 (tool), HOOK-03 (prompt/model), HOOK-04 (context), HOOK-05 (compaction/stop), HOOK-13 (blocking stop decision) |
| Contract | HOOK-01, HOOK-02, HOOK-04 |
| Ownership by crate | HOOK-01 (core), HOOK-02–06 (app), HOOK-07/09 (host), HOOK-08/12 (infra), HOOK-10 (src-tauri/UI) |
| User hooks | HOOK-07 (declaration/merge/trust), HOOK-08 (handler/protocol/limits), HOOK-09 (authorization/audit) |
| Stable error codes | HOOK-01 (constants), HOOK-02/03/04 (mapping), HOOK-08 (handler mapping) |
| Observability | HOOK-02 (`hook_runs` on outcome), HOOK-10 (events + UI) |
| Invariants and failure modes | HOOK-02, HOOK-03, HOOK-04, HOOK-06, HOOK-09 |
| Test matrix | Acceptance criteria of HOOK-01 … HOOK-12 |
| Rollout | Phase column of every issue |
| Open questions | Decisions table above; HOOK-13 decision (2026-12-31, not planned) |

## Follow-ups not scheduled here

- Enabling memory context injection by default and exposing it in desktop settings (after
  HOOK-06 validates cost and quality).
- Dropping or rewriting context segments from a hook (design open question 2).
- Desktop settings UI for user hooks and the project-trust confirmation dialog (after HOOK-07
  and HOOK-09).
- Per-hook metrics or exported traces beyond the per-turn summary.
