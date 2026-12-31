# Memory Product Issues

These issues define the user-facing memory direction. The agent manages retained
memory during normal work. Users can inspect, correct, or remove entries when they
choose, but routine memory maintenance is not a user task.

M-01 and M-02 are implemented in the current iteration. M-06 is implemented as the
first short-term/long-term separation slice. The low-risk conflict replacement part
of M-07 is implemented here. Independent-evidence promotion in M-07 and M-03
through M-05 remain planned follow-up work.

## M-01 Automatic low-risk memory management

### Goal

Automatically activate clear, low-risk preferences and constraints discovered from
conversation summaries. Keep uncertain, sensitive, and high-impact facts available
for explicit user review.

### Changes

- Activate deterministic extraction results for preferences, constraints, and past-trip insights when they pass validation and secret redaction.
- Keep uncertain facts and sensitive proposals in the review state.
- Run duplicate cleanup and expiry maintenance without exposing a review queue as a required workflow.
- Rename the remaining review surface to `Needs your attention` and explain why an item appears there.

### Acceptance

- A desktop compaction containing a clear preference creates an active memory that is searchable and available to later context assembly without user confirmation.
- A later validated low-risk statement activates as the current memory and marks the older conflicting entry `superseded` without a review prompt.
- A fact or sensitive proposal that requires judgment remains excluded from normal retrieval and appears only in the optional review surface.
- Secret-like content is redacted before either active or review storage.
- Existing duplicate and expiry consolidation remains idempotent.

## M-02 On-demand memory editing

### Goal

Let users correct a remembered statement directly when they choose to inspect it.

### Changes

- Add an agent-scoped `memory_update` application and IPC operation.
- Preserve the memory identity, source, scope, and lifecycle while updating content and sensitivity.
- Re-run redaction and validation on every update.
- Add an inline Edit action in the Memory drawer.

### Acceptance

- Editing an active memory changes what later search and context assembly use.
- Editing an uncertain review item keeps it in review until the user resolves it.
- An update cannot cross Agent ownership or bypass secret redaction.
- A failed update leaves the prior memory unchanged.

## M-03 Explain memory use without interruption

### Goal

Make automatic recall understandable without turning it into a confirmation flow.

### Changes

- Show a compact `Used N memories` detail on turns that inject retained memory.
- Let the user expand the detail to inspect the exact entries and source labels.
- Keep the normal conversation free of approval cards and blocking prompts.

### Acceptance

- A turn using memory exposes a non-blocking explanation.
- A turn with no memory use shows no empty memory widget.
- The explanation never exposes secret content or changes the model request.

## M-04 User-controlled memory policy

### Goal

Give users one understandable control for automatic memory behavior.

### Changes

- Add a setting for automatic memory use and a separate setting for automatic memory creation.
- Keep inspect, edit, delete, export, and forget available in the Memory drawer.
- Ask for confirmation only for sensitive or ambiguous memory actions. A validated low-risk
  conflict uses the latest statement and automatically supersedes the older entry.

### Acceptance

- Disabling automatic memory use removes retained memory from future context assembly.
- Disabling automatic creation prevents new inferred entries while preserving explicit user saves.
- Existing memory remains inspectable and removable after either setting changes.

## M-05 Natural-language correction and forgetting

### Goal

Make correction and forgetting available through the conversation itself.

### Changes

- Recognize explicit requests such as `remember this`, `change that`, and `forget this` through the existing memory tools.
- Confirm the resulting action in one short sentence with an undo path for accidental changes.
- Keep the Memory drawer as the fallback management surface.

### Acceptance

- An explicit remember request creates an active entry without opening Memory.
- An explicit forget request removes or archives only the intended entry or scope.
- Ambiguous correction requests ask one focused clarification question.

## M-06 Short-term context and asynchronous long-term maintenance

### Goal

Keep the active conversation responsive while durable memory is maintained after a committed checkpoint.

### Changes

- Treat conversation messages and compaction checkpoints as short-term context.
- Enqueue long-term memory maintenance after a committed checkpoint instead of extracting inline in a desktop turn.
- Persist the maintenance job in SQLite with idempotency, retry state, and a bounded summary snapshot.
- Run a host background worker that extracts, deduplicates, expires, and consolidates memory entries.
- Resume queued or retryable jobs after a host restart.
- Leave idle-session scheduling for a follow-up trigger once the durable checkpoint path is stable.

### Acceptance

- The user turn completes without waiting for long-term extraction.
- A committed checkpoint creates at most one maintenance job per Agent/checkpoint.
- A worker restart can claim queued or retryable work and complete it.
- A failed job remains retryable with bounded error text and backoff.
- The current turn does not use a memory created by its own background job.

## M-07 Evidence-based memory promotion

### Goal

Raise automatic memory quality by combining independent user evidence instead of relying on one model inference.

### Changes

- Store evidence references with inferred memory decisions.
- Count independent sessions and time-separated user statements as separate evidence.
- Treat assistant summaries and repeated text from one session as one evidence source.
- Promote low-risk facts after the configured evidence threshold.
- Keep sensitive or scope-ambiguous information in review until the user decides. A validated
  low-risk statement from a later checkpoint supersedes the older statement automatically.

### Acceptance

- One indirect observation does not create an active long-term memory.
- Two consistent user statements from separate sessions can promote a low-risk memory automatically.
- Conflicting current user input supersedes older evidence.
- Sensitive information never bypasses explicit authorization because its confidence is high.
- Duplicate evidence does not inflate confidence or create duplicate memory entries.

## Current implementation checklist

The current slice is complete when the following implementation and verification items
remain true.

- `agent-core` exposes durable maintenance request and job ports, and schema v14 stores
  one idempotent job per Agent/checkpoint with bounded summaries, retry state, and backoff.
- `agent-app` applies one automatic-memory policy to model proposals and compaction
  extraction. Low-risk entries activate after redaction and validation. Facts, sensitive
  entries, and ambiguous entries remain candidates. A validated low-risk conflict writes
  the replacement and marks the older entry `superseded`.
- `agent-host` enqueues work after a committed checkpoint, runs it outside the active turn,
  retries failed work, and resumes queued or stale work after restart. The current turn
  cannot read a memory created by its own maintenance job.
- Desktop IPC and UI support agent-scoped memory editing while preserving identity, scope,
  lifecycle, redaction, and revision. Editing is optional and never blocks normal turns.
- Focused contracts cover automatic activation, candidate isolation, secret redaction,
  idempotency, conflict replacement, worker retry, restart recovery, and non-blocking turns.
- Required checks are `cargo fmt --all -- --check`, `cargo check --workspace --locked`,
  `cargo clippy --workspace --locked -- -D warnings`, the workspace test suite,
  `cargo +1.89.0 check --workspace --locked`, `cargo check --manifest-path
  src-tauri/Cargo.toml --locked`, `node scripts/test-ui-contract.mjs`, and
  `node --input-type=module --check < ui/app.js`.
