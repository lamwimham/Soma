# Workspace script execution

Status: post-MVP #151, implemented for macOS and covered by host tests. The signed-app
windowed launch check and the macOS host execution tests are recorded in
[desktop acceptance](desktop-acceptance.md). A windowed `run_script` invocation was not
separately captured because the automation host lacked ScreenCapture and synthetic-input
permissions; the host tests exercise the actual Seatbelt sandbox.

## Tool contract

The desktop host registers `run_script` when a workspace root is configured on macOS. At
execution it resolves the target Session's workspace through the turn-pinned binding: a Project
Session uses that Project's validated bound folder, and an Inbox Session uses the configured
default workspace. The assignment is rechecked before each script call; a merge, delete,
reassignment, or root change during the turn returns `workspace_changed` without starting a
process, and a root missing at turn start returns `workspace_unavailable`. It accepts:

```json
{"path": "scripts/probe.py", "args": ["--flag", "value"]}
```

- `path` is a non-empty relative path inside the workspace, at most 512 bytes and 16 path
  components. It must be under the workspace `scripts/` directory and name a regular `.py`,
  `.sh`, or `.bash` file, with no symlink in the path. Paths outside `scripts/` are rejected
  with `script_outside_scripts_dir`.
- `args` is optional and may contain at most 16 strings, each at most 1024 bytes and 4096 bytes
  in total. Arguments are passed as separate argv entries; the tool never builds a shell command
  string.
- The working directory is the resolved Session/Project workspace root.
- The result is a tool outcome containing `path`, `interpreter`, `exit_code`, `stdout`, and
  `stderr`. Non-zero exits are returned as results so the model can inspect stderr. Permission
  errors, invalid arguments, missing files, abnormal termination, output over the host budget,
  and host timeouts/cancellations are stable tool errors. In the desktop conversation UI a
  non-zero `exit_code` or a missing exit code (signal termination) renders as a failed tool row
  summarized as "Script exited with code N" or "Script ended without an exit code." The
  structured result stays unchanged for the model.
- stdout and stderr are drained concurrently into bounded buffers while the process runs. When
  their combined size exceeds `loop_config.max_tool_output_bytes`, the host stops reading,
  terminates the process group, reaps the child, and returns `output_too_large` promptly without
  waiting for a blocked script to exit. Output at or under the budget is returned unchanged.

`.py` runs `/usr/bin/python3`, `.sh` runs `/bin/sh`, and `.bash` runs `/bin/bash`.

## Scripts directory

Agent-created scripts live in a fixed `scripts/` directory directly under the resolved
workspace root:

- `write_file` rejects `.py`, `.sh`, and `.bash` paths outside `scripts/` with
  `script_outside_scripts_dir`; non-script files may still use any workspace-relative path.
  Writing `scripts/<name>.py` creates the directory when it is missing, and even a workspace
  that already has `scripts/` only accepts script writes inside it.
- `run_script` accepts only paths under `scripts/`; a script left in the workspace root fails
  with `script_outside_scripts_dir` before any process starts. Existing root-level scripts are
  not migrated automatically and must be moved or rewritten under `scripts/` first.
- `list_scripts` scans only `scripts/`, so discovery, writing, and execution share one
  location rule. A missing `scripts/` directory, or a `scripts` entry that is a symlink or not a
  directory, yields an empty list rather than following it.

## Script discovery

The same workspace registration also exposes the read-only `list_scripts` tool. It takes an
empty JSON object and returns the scripts under `scripts/` that `run_script` can execute:

```json
{
  "scripts": [
    {"path": "scripts/tools/check.sh", "interpreter": "sh", "bytes": 12},
    {"path": "scripts/weather_fetch.py", "interpreter": "python3", "bytes": 1716}
  ],
  "truncated": false
}
```

- Paths are workspace-relative (including the `scripts/` prefix), sorted, and match
  `run_script`'s acceptance rules: regular `.py`/`.sh`/`.bash` files, no symlinks in the path,
  at most 16 path components and 512 bytes.
- Discovery starts at `scripts/`, scans nested directories up to the same depth, skips
  symlinks and non-script files, and bounds the result at 100 scripts and 2000 scanned entries.
  `truncated` is `true` when a bound stops the scan before it completes. The directory is
  consumed lazily: the scan never materializes a full directory, stops after the 2000-entry
  budget is used, and marks `truncated` when more entries exist without inspecting them. The
  same budget is shared across nested directories.
- `list_scripts` is registered with action `workspace.list_scripts`, resource
  `workspace/scripts`, `ToolEffect::ReadOnly`, and the L1 local policy class. It needs no
  approval, grant, dispatch journal entry, or process start, and remains available in **Read
  Only** mode because it never reads file contents or changes the workspace. Missing or
  unavailable workspaces return `workspace_unavailable`, assignment drift during a turn returns
  `workspace_changed`, and malformed arguments return `invalid_arguments`. `list_scripts` is registered
  only when a default workspace root is configured on macOS.

## Permission modes

The existing three modes are reused; there is no separate script permission level.

| Mode | Script behavior |
| --- | --- |
| **Read Only** | Script execution is denied with `permission_denied` before any process starts. |
| **Workspace Write** | The interpreter runs under a macOS Seatbelt profile. Writes are limited to the workspace and a per-run temporary directory; reads are limited to system/toolchain paths, the workspace, and that temporary directory; outbound network connections are allowed while inbound and bind sockets remain denied. |
| **Full Access** | The interpreter runs directly as the current user for Lead/Inbox Sessions. **Worker** Sessions are forced into **Workspace Write** Seatbelt confinement even when this mode is selected. The environment is still scrubbed, output is bounded, and the process group is still cleaned up. |

Permission modes continue to control no approval behavior. Script calls still use the ordinary
policy, automatic app-signed evidence, single-use grant, dispatch journal, and audit path.
Full Access is not a cross-Project isolation boundary for Lead Sessions: a directly executed
script can access OS-readable or writable paths outside its Project workspace. Cross-Project
file access must remain explicit and user-selected rather than an implicit tool path.
Workspace Write keeps filesystem confinement but allows outbound network connections, so a
script can reach remote or local network services in addition to reading its workspace.

When tools are available, each model request's system context also states the active mode as
`Current permission mode: Read Only`, `Workspace Write`, or `Full Access`, with a short summary
of what that mode allows (workspace writes, script/terminal execution, outbound network access).
The `run_script` tool description directs the model to that active mode and states that outbound
network access is available in both Workspace Write and Full Access, so the model attempts a
network request instead of assuming it is blocked. This context is informational only; the host
still enforces the mode on every call.

## Authorization

`run_script` is registered with action `workspace.script`, resource `workspace/script`, and
`ToolEffect::SideEffecting`. The policy class for `workspace.script` is **L2** with a local
destination; it is not the L3 `process.spawn` user-operated action. The desktop development
policy grants `workspace.script` at `agent_private` scope. The existing `AutoApprover` signs the
L2 evidence without an approval card, and the loop reserves a single-use grant before dispatch.

Read Only is rejected during `prepare`, before policy evaluation or any process dispatch. A
Workspace Write call that times out is recorded as `unknown_outcome`, consistent with the other
side-effecting tools.

## Seatbelt profile

The macOS helper launches the interpreter through `/usr/bin/sandbox-exec` with an inline profile
generated per call:

- `(deny default)`;
- read-only access to macOS system and toolchain roots (`/System`, `/usr`, `/bin`, `/sbin`,
  `/Library`, `/private/etc`, `/private/var/db`, `/private/var/select`, `/opt/homebrew`,
  `/usr/local`), the `/etc` symlink for the system CA bundle, `/dev/null`, `/dev/random`,
  `/dev/urandom`, the workspace, and the per-run temporary directory;
- write access only to the workspace, the per-run temporary directory, and `/dev/null`;
- outbound network connections allowed; inbound and bind sockets are denied;
- process execution and forking allowed so interpreters can run their own children; children
  inherit the Seatbelt restrictions.

The tool canonicalizes the workspace and temporary paths before generating the profile; paths
that cannot be represented as UTF-8 or contain control characters are rejected. The per-run
temporary directory is created with mode `0700` and removed after the call.

The child environment is cleared and rebuilt with only a safe `PATH`, locale, `HOME`, and
`TMPDIR`/`TMP`/`TEMP`. Workspace Write points `HOME` and the temp variables at the per-run
directory. Full Access keeps the user's `HOME` but still removes provider keys, approval keys,
and other host environment variables.

The interpreter is started in its own process group. A drop guard kills the group when the
execution future is dropped (timeout, Stop, or other cancellation), and the host also terminates
remaining group members when a call completes. The loop's existing `tool_call_timeout` and
`max_tool_output_bytes` bounds apply.

## Tests and known limits

Host tests on macOS cover:

- `list_scripts` discovery in Read Only mode: recursive paths under `scripts/`, interpreter
  labels, symlink and non-script exclusion, sorting, bounded truncation, the lazy 2000-entry
  scan budget shared across nested directories, and empty results for a missing or symlinked
  `scripts/` directory;
- `write_file` rejecting script extensions outside `scripts/` with `script_outside_scripts_dir`
  and creating `scripts/` when writing inside it, while non-script files remain unrestricted;
- `run_script` rejecting root-level scripts with `script_outside_scripts_dir` before dispatch;
- Read Only rejection before a script can create a file;
- workspace writes succeeding while outside reads/writes fail, scrubbed environment preserved,
  and an outbound loopback connection succeeding;
- Full Access direct execution for a Lead/Inbox Session;
- Worker Session Full Access forcing Seatbelt confinement and blocking another Project's files;
- per-Session/Project workspace resolution and scoped path containment;
- non-zero exit codes and streaming output budget enforcement (stdout, stderr, and combined
  overflow returning `output_too_large` promptly while terminating descendants, output exactly
  at the limit succeeding);
- process-group cleanup with a descendant that would write a marker after a timeout or a
  cooperative cancellation.

The implementation is macOS-only; Windows has no script execution path. `sandbox-exec` and its
profile language are deprecated/undocumented macOS interfaces, so future macOS releases must be
revalidated. The cleanup targets the process group, not a deliberately detached new session;
detached processes remain under the Seatbelt file restrictions and network rules while the sandbox profile
is active but may outlive the call. Scripts share the existing 10-second default tool timeout and
16 KiB default output budget; changing those limits requires a separate host policy decision.
