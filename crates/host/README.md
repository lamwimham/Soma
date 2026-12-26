# Agent host composition root

`agent-host` wires the application use cases to local adapters for a desktop host. It owns no
Tauri or webview code; the desktop shell depends on it.

## What it composes

- `SqliteAgentStore` for scoped conversation history and retained memory.
- `SqliteAuditLog` for the append-only audit chain and `SqliteGrantStore` for single-use grants,
  each in its own database file.
- `SkillCatalog` over host-supplied user and project roots.
- `LocalPolicy` from the host policy document.
- The optional `workspace_root` configuration, which registers the workspace-scoped
  `write_file` tool and confines it to that directory.
- The injected `ModelProvider` adapter.
- `AgentLoop` and `PolicyAuthorizer` for the bounded turn.

## Turn flow

`DesktopHost::run_turn` admits the input through the conversation store, builds the scoped
history, and runs the agent loop. Every model request and tool call passes through
`PolicyAuthorizer`, which:

1. Builds a prepared action for `model.invoke`, `memory.read`, `skill.load`, or `workspace.write`
   with host-owned facts and the current policy revision.
2. Evaluates the local policy and appends the decision to the audit chain (a failed audit
   denies the request).
3. For L2 model requests, asks the `ActionApprover` port for a `VerifiedApproval`, then issues
   and consumes a single-use grant before continuing. L1 tool calls proceed without a grant;
   denied actions never reach the provider or tool handler.

`ActionApprover` is the only platform-specific piece. The desktop shell implements it with
`ApprovalRouter`: it auto-approves user-initiated `model.invoke` requests internally in every
mode, and routes non-model L2 actions to the platform verifier and approval UI in **Read Only**
and **Workspace Write** or to the same app-signed auto-approval path in **Full Access**. Tests
implement the port with a local fake. Every route still produces the same challenge, grant,
credential, and audit records.

`HostConfig.permission_mode` is shared with the workspace `write_file` executor: **Read Only**
returns `permission_denied` for workspace writes, while **Workspace Write** and **Full Access**
allow the existing workspace-contained write path.

## Host operations

- `run_turn`, `history`, `latest_execution` for the conversation workflow.
- `capture_memory`, `search_memory`, `inspect_memory`, `delete_memory` for retained memory; all
  operations are scoped to the host agent DID.
- `skill_summaries` for the catalog. Skill bodies load only through the `load_skill` tool.
- `write_file` for workspace-scoped UTF-8 text writes. The desktop host defaults the workspace to
  `~/SomaWorkspace`; an absolute `workspace_root` in `settings.json` overrides it.

## Boundaries

- No credentials, HTTP transports, Tauri commands, or UI copy live here. The desktop shell
  supplies the provider adapter, the platform approver, the message catalog rendering, and the
  presentation.
- The policy document is host configuration. Production must ship a reviewed document; tests
  use a local fixture.
- `docs/m2-runtime-plan.md` and the desktop roadmap describe the remaining M2 integration.
