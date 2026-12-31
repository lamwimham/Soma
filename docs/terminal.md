# Interactive terminal sessions

Status: post-MVP #162, implemented for macOS and covered by host tests. The local terminal is a
Workbench resource beside the conversation; it does not replace the bounded `run_script` tool.

## Host and IPC contract

`DesktopHost` exposes session operations that `src-tauri` maps to narrow IPC commands:

| Host method | IPC command | Purpose |
| --- | --- | --- |
| `open_terminal(scope, request_id, cols?, rows?)` | `terminal_open` | Creates a PTY session rooted at the configured workspace folder and returns `{ terminal_id, cols, rows }`. |
| `read_terminal(scope, terminal_id, cursor)` | `terminal_read` | Attaches/polls a snapshot from an absolute byte cursor: `{ status, exit_code, signal, data, next_cursor, truncated, has_more, cols, rows }`. |
| `input_terminal(scope, request_id, terminal_id, data)` | `terminal_input` | Dispatches input bytes to a running session (at most 4 KiB per call, non-empty, no NUL). |
| `resize_terminal(scope, terminal_id, cols, rows)` | `terminal_resize` | Applies the validated PTY window size (20–500 columns, 4–200 rows). |
| `close_terminal(scope, request_id, terminal_id)` | `terminal_close` | Kills the terminal process group and releases the session; unknown or already-closed IDs are idempotent successes. |

Terminal IDs are UUIDv7 strings per session; operations only address terminals owned by the
requesting agent/conversation scope. A host restart drops in-memory sessions, so a persisted
terminal tab receives `terminal_not_found` and renders its closed state. A shell exit leaves a
final snapshot with `status: "exited"`, `exit_code` (or `signal`), and any remaining output.
Invalid sizes, inputs, or malformed IDs return `invalid_input`; an eighth simultaneous session
returns `terminal_limit_reached`; non-macOS hosts return `terminal_unavailable`.

Permission-mode changes are enforced at the host boundary: `DesktopHost::set_permission_mode(mode)`
updates the shared mode handle and closes every open terminal whose effective launch mode is wider
than `mode` (Full Access -> Workspace Write or Read Only; any mode -> Read Only). Terminals launched
in Workspace Write - including Worker terminals forced to Workspace Write under Full Access - stay
usable when switching to Full Access. The mode update and terminal closure happen under the same
terminal lock that input, read, resize, and new opens use, so input racing with a downgrade cannot
reach a pre-downgrade process and a new terminal opened after the switch uses the new mode. Each
forced close kills the process group and removes the session through the existing close path, and
is audited as a `terminal.close` execution outcome with code `terminal_closed` (Cancelled); later
`terminal_read`, `terminal_input`, and `terminal_resize` report `terminal_not_found` (Read Only
`terminal_open`/`terminal_input` keep reporting `permission_denied`), which the terminal page
renders as its closed state. Re-sandboxing an existing terminal in place is out of scope.

## PTY lifecycle and bounds

On macOS the host starts `/bin/zsh -i +m` through `forkpty` with the workspace root as the
working directory. Disabling job-control monitor mode keeps shell children in the terminal's
process group so closing the session or dropping the host kills the shell and descendants with
`SIGKILL` to the group. The child locale is forced to UTF-8 (`en_US.UTF-8` when the host locale
is missing or not UTF-8) so Chinese/UTF-8 output is not garbled when launched from Finder.

- Output is retained in a 64 KiB text ring keyed by absolute byte offsets. The reader decodes
  UTF-8 incrementally across read chunks (invalid bytes become U+FFFD, incomplete trailing bytes
  are held for the next chunk), and truncation/reads always align to character boundaries. Reads
  return at most 16 KiB (`data`, `next_cursor`, `has_more`); when the reader falls behind the
  retained range, the next read clamps to the retained start and sets `truncated: true`. Readers
  always continue from `next_cursor`; output is never logged by the host.
- Input is bounded per call and never enters policy parameters or audit; only `terminal_id`,
  `bytes`, and size/open metadata are bound. The UI chunks xterm keystrokes/pastes to the 4 KiB
  limit while preserving UTF-8 code points.
- Closing removes the session and joins the reader/waiter threads after killing the process
  group; the per-session `0700` temporary directory is removed when the session drops. A shell
  exit is reaped by the waiter thread without blocking polling.
- Reconnect across host restart, remote/SSH terminals, shell profile editing, Windows ConPTY, and
  terminals attached to unattended background workers are out of scope.

## Permissions, policy, and audit

Terminal actions use local L2 `Script` classification in the policy catalog:

- `terminal.open` (resource `workspace/terminal`), `terminal.input` (metadata
  `{ terminal_id, bytes }`), and `terminal.close` (metadata `{ terminal_id }`) are allowed by the
  desktop development policy (revision 4) and the policy fixture. Every open/input/close passes
  through the shared policy evaluation, automatic app-signed approval evidence, single-use grant,
  and audit path before touching the PTY.
- **Read Only** rejects `terminal_open` and `terminal_input` with stable `permission_denied`
  before any process or bytes are dispatched and records an `execution_outcome` denial with the
  action binding; switching to Read Only first closes every open terminal. `terminal_close`
  remains allowed so existing sessions can be cleaned up.
- **Workspace Write** (default) runs the shell under the same macOS Seatbelt boundary as workspace
  scripts: reads/writes are limited to the workspace, the per-session `0700` temporary directory,
  system/toolchain paths, and `/dev/tty`; outbound network connections are allowed while inbound
  and bind sockets remain denied; `HOME` points at the session temporary directory; the child
  environment is rebuilt from a safe allowlist and removes host secrets.
- **Full Access** runs the shell directly with the user's `PATH`/`HOME`, while still clearing
  host secrets, bounding input/output, and killing the process group on close or host drop.
- Audit stores structured decisions/outcomes and the action correlation; raw terminal input,
  output, and environment values never enter audit records. Detached processes that call
  `setsid` leave the terminal process group (same documented limit as scripts); they remain under
  the Seatbelt file restrictions and network rules while the profile applies.

## Workbench surface

The Workbench registry includes the `terminal` tab type with `multiple: true` behavior: each
open creates an independent terminal tab with a numbered title stored in `soma.dock.v2.<session>`,
and the same terminal ID focuses its existing tab instead of duplicating it. Tabs can split,
move, float, and close like other resource tabs; closing a tab invokes `terminal_close`, while
collapsing/backgrounding the Workbench keeps the process alive.

Guide shows a Terminal card; in Read Only the card is disabled with the
`ui.terminal.guide_read_only` explanation instead of failing after click. The terminal page
renders a header with title, workspace folder, running/exited/closed status badge, an interrupt
button, and an interactive terminal viewport powered by vendored xterm.js v5.5.0 with the Fit
Addon v0.10.0 (MIT notices in `THIRD_PARTY_NOTICES.md`). ANSI colors, cursor movement, prompts,
UTF-8/Chinese text, selection, scrollback, bracketed paste, IME composition, and keyboard input
(Enter, Backspace, arrows, Ctrl+C, etc.) are handled inside that viewport through xterm's hidden
textarea; there is no separate bottom input box. Output polling drains `has_more`, writes chunks
into xterm, shows a truncation note when `truncated` is set, reports exit code/signal on exit, and
switches to a stable closed state with input disabled when the session is gone. Resize uses
xterm's Fit Addon and reports bounded cols/rows through `terminal_resize`.

## Tests

Host integration tests on macOS cover Read Only open/input denial and audit records, interactive
command input with resize and multiple sessions, process-group descendant cleanup on close,
bounded output/truncation cursors, Workspace Write Seatbelt isolation plus environment scrubbing,
Full Access direct execution, invalid/unknown session handling, permission-mode downgrade closure
(Full Access -> Workspace Write with a newly sandboxed terminal, any mode -> Read Only, an input
racing a downgrade, and a Workspace Write terminal surviving an upgrade to Full Access), forced-close
audit records, and the mode ordering rule. Unit tests cover the output ring buffer, size/input
validation, mode comparison, and Tauri snapshot mapping. Contract and browser mock checks
cover the terminal tab registry, Guide availability, terminal lifecycle IPC, stale closed state,
and cleanup on tab close. The signed-app verification is recorded in
[desktop acceptance](desktop-acceptance.md).
