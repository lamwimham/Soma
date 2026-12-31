# Code review record — 2026-12-31

Review of `soma/main` at `e3aa7a6` covering project/session workspace ownership, question
replies, permission-mode downgrade, script and directory-scan budgets, and project merge
atomicity. Each finding is dispositioned below; open findings are tracked in the linked issues
and the fixed finding is recorded with its regression test.

| # | Severity | Finding | Disposition | Reference |
| --- | --- | --- | --- | --- |
| 1 | High | Project merge or delete changes the workspace root of a running turn, so later tool writes land in the target project or Inbox default directory. | Open | [#298](https://github.com/lamwimham/Soma/issues/298) |
| 2 | High | Replaying a completed request consumes the user's answer, so the next turn never receives it. | **Fixed in #242**; no further change or issue | [7f1c832](https://github.com/lamwimham/Soma/commit/7f1c832), regression test `reply_admission_is_atomic_and_replayable_across_connections` |
| 3 | High | Downgrading the permission mode leaves existing Full Access terminals alive and accepting input without the sandbox. | Open | [#299](https://github.com/lamwimham/Soma/issues/299) |
| 4 | Medium | `run_script` output and `list_scripts` directory budgets are enforced only after full buffering. | Open | [#300](https://github.com/lamwimham/Soma/issues/300) |
| 5 | Medium | Project merge can partially commit because session moves, question cancellation, and source archival use separate transactions. | Open | [#301](https://github.com/lamwimham/Soma/issues/301) |

## Finding 2 — already fixed

The reviewed lines (`crates/host/src/lib.rs:588`, `crates/app/src/agent.rs:314`,
`crates/infra/src/local/question.rs:300`) match the pre-#242 code at `e9fc134`, where the host
consumed answered questions before admitting the request. At `e3aa7a6`:

- `admit` (`crates/infra/src/local/conversation.rs:156`) looks up an existing execution by
  `request_id` first and returns `Admission::Existing` without touching question answers
  (`:167-186`).
- Only the new-execution branch consumes answered questions, inside the same transaction
  (`crates/infra/src/local/conversation.rs:213`).
- `reply_admission_is_atomic_and_replayable_across_connections`
  (`crates/infra/tests/questions.rs:95`) covers concurrent admission and replaying the same
  request id; it passes on 2026-12-31.

No code change or follow-up issue is needed for finding 2.

## Verification

- Findings 1, 3, 4, and 5 were confirmed against `e3aa7a6` with the code references recorded in
  their issues.
- `cargo test -p agent-infra --test questions
  reply_admission_is_atomic_and_replayable_across_connections --locked` passed on 2026-12-31.
