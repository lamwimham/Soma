# Project and Session architecture baseline

Status: Phase 1 complete (#216–#221), aligned 2026-12-29. Storage/migration, Project workspace
isolation, per-Session runtime isolation/event correlation, AskQuestion, and explicit Project
switching/management are implemented. This is the baseline for Soma's life-first personal
workspace. It separates persistent projects, isolated Sessions, controlled Worker handoff, user
questions, and project tasks before Worker/routing implementation.

## Terminology and ownership

| Concept | Meaning | Ownership boundary |
| --- | --- | --- |
| **Project** | A durable life or work initiative such as a family trip or a presentation deck. | `agent_did` + `project_id`; owns workspace binding, summary, ProjectTasks, artifacts, and default settings. |
| **Inbox** | A Session not assigned to a Project (`project_id = NULL`). | Same Session isolation; can later be assigned/upgraded to a Project. |
| **Session** | One independent conversation. Reuses the existing `agent_did + conversation_id` identity and message history. | Owns its Turns, model context, drafts, and active execution. A Session is a Lead or a Worker. |
| **Lead** | The Session the user talks to for a Project. | Coordinates the Project and may create controlled Workers in Phase 2. |
| **Worker** | A persistent child Session created by a Lead under the same Project (Phase 2). | Own Session history and execution; does not inherit Lead context unless explicitly forked. |
| **Turn** | One admitted user input, linked to the existing task/input-message relationship. Retrying creates a new Execution for the same Turn. | Immutable input association; per-Session serial admission. |
| **Execution** | One attempt for a Turn with revision, state, and terminal outcome. | Mutable only through its execution state machine; one running execution per Session. |
| **Message / ToolCall** | Committed conversation facts. | Append-only after commit; display projections such as blocks never become model context implicitly. |
| **AskQuestion** | A persisted user clarification request originating from a Session/Turn. | Separate lifecycle and directed answer delivery; distinct from external-action confirmation. |
| **ProjectTask** | A lightweight project todo/checklist item with optional owner and dependencies. | Separate from Turn/Execution task correlation rows. |
| **Artifact** | A workspace file or bound output produced by a Session/tool. | Stored by file reference; content stays in the Project workspace. |

## Invariants

1. **Session identity is stable.** A Session continues to use `agent_did + conversation_id`.
   Adding Project membership must not rewrite message, tool-call, or execution identity. Historical
   references remain valid across migration.
2. **Project membership is optional and validated.** A Session has at most one Project; `NULL`
   means Inbox. A Project and its Sessions must share the same `agent_did`; archived Projects
   reject new Session assignments. Deleting a Project detaches its Sessions to Inbox rather than
   deleting conversation history.
3. **Execution scope is bound at Turn admission.** A Project switch changes UI focus only. It
   never cancels, migrates, or redirects an execution that is already running. Sending, retrying,
   cancelling, and file operations target an explicit Session/Project.
4. **One host, one startup recovery.** The desktop application keeps one host/runtime and performs
   interrupted-execution recovery once at startup. Project switching must not rebuild the host or
   mark live executions interrupted.
5. **Correlation is explicit.** Stream events and final IPC responses carry the target
   `project_id`, `session_id`, and `request_id`; the UI filters late events/responses by the
   active Session/Project and request. The desktop `AppState` keeps one active turn per Session
   and allows different Sessions to run concurrently; targeted send/retry/cancel and
   history/workspace/terminal/MCP/dispatch commands accept optional `sessionId`/`projectId`
   targets, with the stored Session assignment authoritative for `project_id`. Turn-starting
   commands (`send_message`, `retry_turn`, `submit_question_batch`, `answer_question`,
   `decline_question`) also accept an explicit `inbox` marker: the UI sends `inbox: true` with
   no `projectId` for Inbox and `inbox: false` with the Project id otherwise, so an Inbox choice
   cannot be mistaken for "any project". Callers that omit both keep the legacy matching
   semantics, while an explicit `inbox: true` requires the stored assignment to still be Inbox.
6. **Derived lifecycle.** Persisted Session state is limited to archive/delete lifecycle. Session
   `running`, `failed`, `cancelled`, and `attention` states are derived from active executions,
   latest execution outcomes, and pending notifications/questions rather than duplicated columns.
7. **Context is whitelist-assembled.** Model context for a Session includes only that Session's
   committed history (bounded/compacted), the active Project brief, selected Skills, retrieved
   personal memory, and the current input. Other Projects/Sessions, reasoning display blocks, raw
   tool logs, and unrelated memory are excluded. Worker handoff uses a bounded `SubagentResult`
   summary and artifact/task references.
8. **AskQuestion is directed.** A question belongs to one Session/Turn and can be answered,
   declined, expired, or cancelled. Its answer is delivered once to the originating Session's
   next Turn and is not broadcast to other Sessions. External-action confirmation
   (`ActionConfirmation`) is a separate, stronger contract.
9. **Workspace isolation is enforced at execution.** Each Project binds a validated existing
   absolute workspace folder or a unique host-managed `projects/<project_id>` folder under app
   data; identical/nested roots across Projects are rejected at bind time (`workspace_overlap`).
   At turn start the host reads the Session's assignment, role, and Project root together in one
   `session_workspace` query and pins that snapshot for the whole turn. The snapshot keeps the
   assignment even when the Project root is temporarily missing; every workspace tool
   (`write_file`, `run_script`, `list_scripts`, and the read-only workspace tools) rechecks the
   assignment before using the pinned root, so a merge, delete, reassignment, or root change
   during a turn fails with `workspace_changed` instead of writing or reading another Project.
   A root that was missing at turn start stays `workspace_unavailable` for that turn even if the
   directory reappears. Inbox uses the default configured workspace. Cross-Project file
   references require explicit user selection. Worker Sessions force Seatbelt Workspace Write
   confinement for scripts and terminals even under Full Access; Full Access for Lead Sessions
   cannot be treated as a cross-Project isolation boundary.
   - **Desktop confirmation.** After resolving the IPC target, the desktop passes the confirmed
     project (or explicit Inbox) to the host as `ConfirmedProject`. The host compares it with the
     turn snapshot before loading hooks or admitting input; a mismatch returns
     `WorkspaceError::Changed` (`workspace_changed`) and leaves history, the previous turn, and
     the active execution untouched. The UI treats this pre-admission rejection separately from a
     failed turn: it restores the unsent message to the composer, clears busy state and the
     optimistic bubble, shows the error without a retry button, and never marks the last turn
     failed or retries an old execution.
   - **Pre-tool hooks.** `PreToolUse` command hooks run after tool authorization and before the
     workspace executor, and may have their own independent side effects under their sandbox and
     audit. Blocking command hooks (`UserPromptSubmit` and `PreToolUse`) revalidate the turn-pinned
     assignment and root before spawning; drift returns `hook_unavailable`, writes a failed
     `hook_outcome` audit record, and starts no process. Observer hooks (`PostToolUse` and `Stop`)
     still run against the pinned snapshot, and workspace executors recheck the assignment after
     the hook passes. A turn rejected before admission loads no hooks at all.
10. **Blocks stay a projection.** Phase 1 does not rewrite the existing `blocks`/reasoning
    storage. `AssistantBlock` remains a display projection over committed facts; reasoning
    retention/privacy decisions stay tracked in #213. Project/Session migration only adds ownership
    and role metadata.

## Storage model

Schema v5 adds:

- `projects(agent_did, project_id, name, aliases, summary, workspace_root, status, is_default,
  created_at, updated_at)` with `status` in `draft|active|archived` and at most one default
  Project per Agent. Deleting a Project removes its record and detaches Sessions to Inbox; no
  persisted `deleted` status is kept because Project history remains discoverable through Session
  history and audit.
- `conversations.project_id` (nullable; `NULL` is Inbox) and `conversations.role`
  (`lead|worker`, default `lead`) while preserving existing primary keys and foreign keys.
- A v4→v5 additive migration creates a default Project for each Agent with existing conversations
  and assigns those legacy conversations to it. The desktop host binds the configured workspace
  root to that default Project and creates a default Project on a fresh app database. New
  unassigned Sessions remain Inbox until explicitly assigned.

`ProjectStore` lives in `agent-core`; SQLite implements it in `agent-infra`. Existing
`ConversationStore` and `MemoryStore` contracts remain unchanged for this slice.

Project merge and delete are atomic at the store boundary. `merge_projects` delegates the
mutation to `ProjectStore::merge_project`, which in one `BEGIN IMMEDIATE` SQLite transaction
validates source and target, moves all source Sessions to the target preserving role, cancels
the source's pending and undelivered questions (including open question batches), and archives
the source with the updated timestamp. Any failure rolls the entire merge back: Sessions stay in
the source, questions stay open, and the source stays active. A Session assigned concurrently
either commits before the merge and moves with the source Sessions, or observes the archived
source and is rejected with `archived`; no Session is left assigned to an archived Project.
`ProjectStore::delete_project` cancels the Project's questions, detaches its Sessions to Inbox,
and deletes the record in the same transaction, and archiving a Project cancels its pending
questions in the same update transaction. The host keeps its existing validation order and error
mapping and performs no partial multi-step mutation itself.

Project binding is host-mediated: create/update validates explicit existing folders or allocates
the managed per-Project directory, checks overlap against every Project for the Agent (including
the default Project), and never deletes workspace files when a Project is deleted. `ToolContext`
carries the `ConversationScope`; each turn pins the workspace snapshot at start and binds the
workspace tool executors to it, and each call rechecks the stored assignment before using the
root. A Project switch or focus change never rebuilds host state. Integration tests cover
cross-Project write/read isolation, Inbox default behavior, overlap rejection, symlink escapes,
missing roots, assignment drift during a turn (merge/delete/reassign), missing roots that
recover mid-turn, retry after merge, hooks not loaded on confirmed-project mismatch, and Worker
Full Access sandbox enforcement; security boundaries are recorded in
[desktop security](desktop-security.md).

## AskQuestion continuation

- Schema v6 stores `user_questions` with `agent_did`, `question_id`, nullable `project_id`,
  `conversation_id` (Session), `turn_id` (Turn TaskId), `source` (`lead|worker|system`), `kind`
  (`clarification|choice`), bounded prompt/options, free-text and blocking flags, status
  (`pending|answered|declined|expired|cancelled`), structured answer, timestamps, optional expiry,
  and `consumed_at` for once-only delivery.
- The `ask_question` model tool (action `question.ask`, L1 local) persists a pending question
  scoped to the current Session/Turn and Project. The inline Lead UI offers option buttons, free
  text, submit, skip (`declined`), and later (local hide); unresolved and resolved questions
  survive reload/restart.
- Answer and Skip start a new Turn in the originating Lead Session through the same admission and
  streaming path as Send. Admission joins the question, resolution, and sourced user message in
  one SQLite transaction. An active Turn leaves the question pending. Replays and repeated
  submissions cannot create another reply. Failed model calls retain the committed input for
  explicit Turn retry.
- The model receives a structured user message with source `user-question-reply`, question ID,
  originating Turn ID when available, and the validated answer or skip disposition. The reply
  stays in the originating Session history and is included in compaction as user content.
  Schema v7 adds the message source marker and preserves existing messages. Answers saved by
  earlier versions are delivered as user messages on the Session's next successful admission.
- Workers cannot invoke or continue user questions. Archiving or deleting a Project cancels its
  pending and undelivered questions. The existing blocking flag still controls the desktop composer.
  Schema v8 adds QuestionBatch as an independent aggregate for a single AskQuestion call.
  The existing single-question API and records remain readable and answerable.
- The batch tool accepts `questions[]` with distinct item IDs, bounded prompts/options,
  required and multi-select flags, and an optional recommended choice. The Agent closes the
  originating execution after recording a successful batch tool result. The batch stays open
  while the user fills it in, with one revision-checked snapshot of answered and explicitly
  skipped items. Drafts are not included in model context.
- Continue validates required items, treats blank optional items as skipped, and atomically
  changes the batch to submitted, persists one `user-question-reply` message, and admits a new
  Turn in the originating Lead Session. The desktop uses the batch ID as the admission request
  ID so a replay does not run the provider again. The reply contains the batch ID, origin Turn
  ID, and each item's ID, prompt, answer or skip, selected option labels, and custom text.
- The transcript anchors the card to the persisted tool result, with the originating Turn as
  a fallback. The card remains visible when process details are folded. A resolved card shows
  the answer in place; the continuation keeps its own Turn and hides a duplicate answer bubble
  when the card is visible. Archival, deletion, reassignment, or configured expiry resolves
  open batches. Same-Turn waiting remains a separate protocol.
- `ActionConfirmation` for bookings, payments, sends, or other external side effects remains a
  separate, stronger contract with exact scope binding, expiry, single-use consumption, explicit
  user confirmation, and audit. Existing automatic app-signed evidence never satisfies it.

## Compatibility and rollout

- Existing single-Session desktop conversation stays a Lead Session under the default Project;
  existing conversation IDs, messages, executions, and workspace file references remain valid.
- Phase 1 delivery order: architecture contract (#216), Project/Inbox storage and migration
  (#217), per-Project workspace isolation (#218), per-Session execution correlation (#219),
  AskQuestion (#220), and explicit Project chip/switcher/Control Center UI (#221) are complete.
  The workspace header shows the active Project or Inbox; its switcher supports search,
  pinned/recent Projects, and New Project. Control Center Projects supports rename, aliases,
  archive/restore, duplicate, merge into another Project (moving Sessions and archiving the
  source while leaving workspace files in place), and delete. Switching restores that Session's
  drafts, scroll, questions, and Workbench dock layout without cancelling other running Sessions;
  routing stays explicit with no automatic Project switching.
- Worker runtime/handoff (#222–#225), routing (#226), life/work templates (#227), and
  ActionConfirmation (#228) follow only after Phase 1 isolation is verified.
