# Soma Personal Agent Development Roadmap

This roadmap orders delivery by dependency and defines how to verify each milestone. Release dates are open pending agreement on staffing, cadence, and product scope.

## Product goal

Build a local-first Personal Agent that understands user requests, recalls scoped local memory, loads task-specific Skills, uses approved model providers, and performs scoped actions through controlled tool calls. Distributed execution and settlement follow once the team has validated local security, device identity, and task recovery. See [Agent Memory, Skills, and Tool Integration](agent-capabilities.md).

The local macOS launch target, packaging requirements, and desktop acceptance scenarios are recorded
in the [desktop MVP scope](desktop-mvp.md). Current delivery status and the next decision are tracked
in [milestone alignment](milestone-alignment.md). Status (2026-12-29): the local macOS 14+ Apple
silicon MVP is complete; Conversation Rendering (#12) and low-risk cleanup (#212) are complete,
Conversation Rendering structured data is ready for the next Desktop IA increment, and Windows 11
x64, notarization, and MCP connection editing remain post-MVP and must not block M0–M3 closure.

## Milestones

### M0. Foundations and contracts

Build a maintainable Rust workspace with stable interfaces and repeatable checks.

**Deliverables**

- Confirm first-release scope, supported desktop platforms, and the boundary between current and planned capabilities.
- Define core contracts for agent identity references, task state, provider requests, manifest versioning, and structured errors.
- Document dependencies among core, app, infrastructure, the plugin SDK, and the Tauri host. [Workspace architecture](architecture.md)
- Set up CI for formatting, builds, linting, tests, and lockfile checks. Align the minimum Rust version in the manifest, developer instructions, and CI with the locked dependencies.
- Record open decisions on native plugin trust, approval evidence, L3 actions, audit retention, and offline revocation.
- Use English for maintained documentation, issue tracking, and release notes. Define which presentation surfaces need localization and keep their copy independent of stored and serialized identifiers.

**Exit criteria**

- A clean checkout passes the agreed Rust checks in CI.
- Public contracts have compatibility rules and focused tests.
- Maintained architecture and roadmap documentation use consistent module and milestone names.

### M1. Security kernel and credential boundary

Give the host one path for classifying and authorizing sensitive actions.

**Deliverables**

- Define structured action context, policy decision, approval challenge, and scoped grant contracts.
- Establish the L1/L2/L3 decision table. Deny unknown actions and policy errors by default.
- Bind grants to the user, agent, device, task, plugin artifact, action, resource scope, expiry, and permitted use count. Support atomic consumption, revocation, and replay protection.
- Define a credential vault port and keep secrets out of prompts, plugin payloads, ordinary logs, and sync data.
- Append local events for decisions, approvals, grant use, execution results, and revocation.
- Define a trusted approval flow for specific L2 actions. L3 actions require the user to act on a trusted device.

**Exit criteria**

- Every implemented sensitive action goes through the same policy and grant checks.
- Tests cover default denial, hard deny precedence, expired or revoked grants, replay, and concurrent consumption.
- Tests verify that secrets stay out of plugin I/O, ordinary logs, and audit events. Document what local audit integrity verification can detect.

### M2. Local desktop agent, memory, and Skills

Ship a desktop Agent that can retain and retrieve local memory and use first-class local Skills, in addition to saving conversation state and using a configured model provider through the application layer.

**Deliverables**

- Set up a dedicated build and platform validation workflow for the Tauri desktop host.
- Implement use cases for conversations, messages, task state, and provider calls.
- Define separate contracts for conversation history and long-term `MemoryItem` records, including owner, agent, provenance, and user inspection/deletion.
- Persist conversations and memory locally with migrations, restart recovery, and an agent-scoped retrieval path. Record the selected local text or vector search implementation.
- Discover project and user `SKILL.md` sources, validate metadata and paths, expose Skill summaries, and load instructions on demand through a built-in Skill capability. Skills do not load executable code or create permissions.
- Add bounded structured model tool calls for built-in `memory_search` and `load_skill` capabilities, so the Agent can select a relevant Skill and use memory in a conversation.
- Add the first model provider adapter and store its credentials through the M1 credential boundary using the desktop local credential file.
- Provide a conversation-first desktop UI (selected B · Rooms direction; the first Chat slice lives under `ui/`): first-run provider setup, three DeepSeek Harness-style permission modes (**Read Only** / **Workspace Write** / **Full Access**), real tool results in an Artifacts shelf, Memory, Skills, and MCP drawers (state/catalog, connect/disconnect/enable/disable/remove over `mcp.json`, lazy `mcp.read` capability reads, and a generic configuration-load error), and a clear offline path when the configured provider is unreachable. All desktop L2 actions use automatic app-signed approval evidence with no approval card or OS presence check. A separate activity timeline and the MCP connection configuration and credential-reference UI (#149) are post-MVP follow-ups; the Voice room, deliverables, and router/worker sessions are recorded as post-MVP milestones in [desktop UI direction](desktop-ui-rooms.md).
- Treat data localization, context minimization, and redaction for cloud model sends as a separate follow-up topic: [data localization and redaction](backlog/data-localization-and-redaction.md).
- Ship a catalog-backed English desktop UI. Resolve locale from the user's preference, then the platform, then English. Localize presentation of errors, accessibility labels, dates, and numbers. Keep storage, IPC codes, and action identifiers stable.

**Exit criteria**

- An installed desktop build can start a conversation, persist it, and restore it after restart.
- The Agent retrieves only memory scoped to its `agent_did`. Users can inspect and delete retained items. It loads a matching local Skill on demand through the built-in capability, with path validation and duplicate-source handling.
- The selected model completes a bounded built-in tool call and receives a correlated result before producing a final response. Unknown or malformed calls do not dispatch.
- Users see actionable provider, credential, and database errors. Tests cover secret handling and stored-state integrity, and core application tests run without launching the UI.
- English covers every user-facing message in the desktop workflow. Tests cover locale fallback, matching message arguments, and a pseudo-localized or second-locale smoke run.

### M3. Controlled tools, Wasm, and MCP

Extend the bounded M2 tool loop to external tools that operate within host-enforced permissions. Skills remain first-class Agent instruction bundles. MCP is an external capability connector, not the Skills or plugin subsystem.

**Deliverables**

- Version the manifest and define how the host handles older manifests.
- Normalize provider tool calls, validate call and result schemas, preserve call IDs, return correlated tool results, and continue the model loop within explicit limits.
- Validate plugin identity, version, runtime, artifact digest, and requested capabilities at installation and execution.
- Run Wasm with network, filesystem, and process access denied by default. Expose narrow host calls with per-action authorization and CPU, memory, time, and invocation limits.
- Add a configured MCP client and connection state lifecycle. Discover tools under stable server namespaces and route each call through the M1 authorization gateway. Expose MCP resources, prompts, and Skills only when the connected server advertises them, with server origin and content version retained.
- Implement one low-risk tool workflow and one external action with automatic app-signed approval evidence. Render result messages and errors from the catalog with structured action details.
- Limit in-process native loading to built-in or explicitly trusted code pending a process isolation design.

**Exit criteria**

- Unauthorized Wasm modules cannot access the network, filesystem, processes, credentials, or audit storage.
- A model-selected external tool call returns one correlated result through the M1 security gateway. Denied, changed-scope, timed-out, and stale catalog calls do not cause unauthorized effects.
- An MCP server's available capabilities are separately cataloged with server origin and lifecycle state. Optional MCP Skills remain content, not executable authority.
- Approval binds the exact action and plugin artifact digest. Changing the locale preserves structured action details and the approval binding.
- Plugin crashes, timeouts, and host restarts leave tasks and grants consistent.

### M4. Device identity and synchronization

Enroll devices with independent keys and sync selected state online and offline.

**Deliverables**

- Define device enrollment, manifests, key rotation, revocation, and recovery.
- Add device authentication and user-approved pairing. Select a Passkey/WebAuthn path based on actual platform support.
- Introduce DID and verifiable credentials for product flows that require them. Specify issuer and verification trust rules.
- Use CRDT documents and device replicas for selected memory, task, and preference state.
- Prove pairing, offline editing, and reconnect between desktop and one mobile device before expanding iOS and Android bridge and build coverage.
- Encrypt sync payloads end to end. Keep decryption keys outside relay storage and synced document bodies.
- Specify how revocation reaches offline devices and when disconnected grants expire.

**Exit criteria**

- Two devices can edit a supported document while offline and converge after reconnect without losing changes.
- Revoked or stale devices cannot obtain new grants when they reconnect.
- Restoring a snapshot or enrolling a replacement device leaves existing device private keys and live grants scoped to their original devices.

### M5. Task resilience and edge nodes

Pause, resume, or transfer eligible tasks when their active node disconnects.

**Deliverables**

- Define task queue semantics independently of a specific worker.
- Add node registration, heartbeats, capability advertisements, and resource budgets.
- Persist task checkpoints and CRDT snapshots with ownership and integrity metadata.
- Define the work sentinel, resident, and burst nodes may accept.
- Reassess policy, data residency, credentials, and node trust before failover. Preserve local workflows when relay, cloud runtime, or remote compute is unavailable.

**Exit criteria**

- Fault-injection tests cover node loss with queued, running, approval-pending, and completed tasks.
- Retry and failover avoid duplicate non-idempotent actions.
- Replacement nodes operate with credentials and grants scoped to their own identity.

### M6. Plugin discovery and operations

Review and distribute third-party plugins with traceable provenance and revocation.

**Deliverables**

- Define artifact signing, publisher identities, provenance checks, and verification key rotation.
- Build a registry schema and a review process that summarizes capabilities and resource requirements.
- Show capability changes on updates and obtain renewed approval before expanding grants.
- Add vulnerability reporting, plugin disablement, and revocation propagation.
- Document support and isolation for Wasm, MCP, and trusted native integrations.

**Exit criteria**

- The host applies the selected policy to invalid signatures, digest mismatches, incompatible manifests, and revoked artifacts.
- Updates preserve existing grant boundaries unless the user expands them through approval.
- Users can disable or uninstall a plugin and review its recent execution and grant history.

### M7. Distributed compute and settlement

Dispatch eligible tasks to remote or DePIN compute within user authorization, budget, and jurisdiction limits.

**Deliverables**

- Define workload classes, data sharing and residency rules, and cost ceilings.
- Add provider adapters through a routing interface and isolate their credentials.
- Provide user-visible estimates, execution budgets, cancellation, and settlement reconciliation.
- Keep SaaS credits and on-chain settlement in separate implementations. Apply configured jurisdiction policy before account creation or spending.
- Define secure provider enrollment and validate usage measurements.

**Exit criteria**

- Dispatch proceeds only when data, jurisdiction, budget, and provider constraints are satisfied.
- Retry and provider failures preserve the approved jurisdiction and prevent duplicate charges.
- Settlement can be reconciled to the authorized workload without exposing credentials.

## Dependencies

```mermaid
flowchart LR
    M0 --> M1 --> M2 --> M3 --> M4 --> M5 --> M7
    M3 --> M6 --> M7
```

M0 through M3 form the desktop MVP. M4 and M6 can run in parallel after M3. M5 builds on M4 device identity and sync. M7 depends on cross-node scheduling from M5 and provenance and revocation from M6. M7 also requires cost, privacy, and jurisdiction review.

## Internationalization rollout

The [desktop localization contract](desktop-localization.md) defines message ownership, locale fallback, and the M2 and M3 verification criteria.

| Stage | Work |
| --- | --- |
| M0 | Establish English as the maintained source for docs, issues, and release notes. Define presentation and protocol boundaries. |
| M2 | Ship English and build locale selection, fallback, and message catalogs. Exercise a pseudo-locale or second locale in tests. |
| M3 | Verify that localized security prompts and tool results preserve structured action details. |
| After the foundation ships | Select the first additional locale and the surfaces it will cover. Review translation quality, layout, accessibility, and regional formats before claiming support. |

Additional locales can ship independently as their coverage is verified. Locale selection affects presentation. It does not change access decisions, data residency, or settlement policy.

## Cross-milestone criteria

- Keep domain rules independent of concrete Tauri, storage, network, and Wasmtime adapters.
- Apply the same authorization path to external side effects. Deny unknown capabilities and missing policy by default.
- Minimize private data in logs, marketplace metadata, and relay-visible payloads. Keep credentials within the approved credential path.
- Test migration, retries, concurrency, process interruption, and offline recovery.
- Version SDK and manifest contracts. Define compatibility and migration for existing plugins.
- Build and test affected desktop and mobile targets separately. Exclude native `dlopen` from mobile builds.
- Keep background work event-driven and resource limited. Justify sustained polling with a product need.

## Release groups

| Release | Milestones |
| --- | --- |
| Architecture preview | M0 |
| Local secure prototype | M1 and M2 |
| Desktop MVP | M0 through M3 |
| Multi-device beta | M4 |
| Resilient node beta | M5 |
| Open plugin ecosystem | M6 |
| Distributed compute release | M7 |

## Decisions to make before delivery

1. First-release desktop platforms and mobile scope.
2. Which native plugins the desktop host may load.
3. Desktop approval evidence and Passkey/WebAuthn integration.
4. L3 action boundaries and workflows the user must perform directly.
5. Audit retention, export format, and signed remote checkpoints.
6. Maximum offline grant lifetime and revocation behavior.
7. Manifest compatibility and artifact-signing trust roots.
8. Jurisdiction routing and settlement rules.
9. First additional locale and the translation coverage required to release it.
