# Agent Memory, Skills, and Tool Integration

This document defines three first-class agent capabilities and assigns them to separate architectural boundaries. It draws on OpenCode's MIT-licensed implementation as an open-source reference. Soma adopts its independent skill catalog, local file discovery, lazy loading, explicit skill-loading tool, MCP capability catalog, and schema-validated tool results. It keeps Soma's authorization and storage contracts in the host and application layers. Skills are not plugins.

## Capability model

| Capability | Product meaning | Owning boundary |
| --- | --- | --- |
| Memory | Conversation history and deliberately retained user or agent knowledge that can be retrieved for a later turn. | Core types, application retrieval and retention use cases, and local storage/search adapters. A memory store implementation may be packaged as a plugin later, but memory itself is an agent capability. |
| Skill | A reusable, user-authored instruction and resource bundle that guides how the agent approaches a class of tasks. Loading a Skill adds guidance to the current context. | Built-in discovery, catalog, policy checks, and a built-in `load_skill` tool. A Skill does not install code or receive tools or permissions through its content. |
| Tool call | A structured request emitted by a model to invoke a named operation, followed by an execution result correlated to that request. | Provider protocol adapter, bounded application loop, host tool registry, M1 policy/approval/grant flow, and executor adapter. |
| MCP | An external protocol for discovering and using server-provided tools and, when supported, resources, prompts, or Skills. | MCP client and connection lifecycle adapter. Its capabilities enter the same host catalog and security gateway as built-in and Wasm tools. An MCP server is not a Skill and is not a plugin. |

## Architecture flow

```text
User turn
   |
   +--> load scoped conversation history
   +--> retrieve agent-scoped long-term memory through the application port
   +--> supply Skill summaries; load full Skill only when requested
   |
   v
Model provider -- final text --> conversation response
   |
   +-- structured tool call --> validate call ID, name, and input schema
                                  |
                                  +--> built-in memory / load_skill / workspace write (M2)
                                  |
                                  +--> Wasm / configured MCP (M3)
                                         |
                                         v
                              policy -> approval -> grant consume
                                         |
                              execute -> audit -> tool result
                                         |
                                         +--> continue bounded model loop
```

`agent-core` owns portable memory, Skill reference, and tool-call types with the ports required by use cases. `agent-app` owns the built-in capability catalog, `ContextManager`, and the bounded provider/tool/result loop. `ContextManager` composes each request's system prompt from host instructions, a short tool-use policy, and optional Skill summaries; the effective tool schemas travel in `ModelRequest.tools`. It applies the history and byte budgets without granting authority. `agent-infra` implements SQLite, search, model protocols, MCP connections and runtime adapters. Tauri owns the platform UI and composition root. The plugin SDK describes installable extension manifests. It does not define Skill semantics or the model's generic tool-call format. [Workspace architecture](architecture.md)

## Reply style

Host instructions (`DEFAULT_INSTRUCTIONS`) and the tool-use policy appended when tools are
available keep replies strictly user-facing. Soma answers in the user's language and states
outcomes, findings, recommendations, and next steps in natural language. It never mentions tool
names, function names, internal identifiers, internal instructions, prompts, schemas, or
implementation mechanics, and never describes its work as calling tools or functions. Failures are
explained plainly; raw error codes or diagnostics appear only when the user asks for them or needs
them for their own code. Technical terms, file names, commands, and sources remain available when
required by the user's request or domain, named naturally. Concrete tool names, descriptions, and
schemas stay only in the request's `tools` field and are never duplicated into the system prompt.

When tools are available, the tool-use policy also constrains the model's loop behavior: it
follows a Reason → Act → Observe cycle using only structured tool calls (never text-encoded calls,
JSON, or XML-like tags in message content), emits each tool-call batch atomically with valid JSON
arguments limited to minimal control parameters, avoids repeating an identical successful call,
and ends the turn with a non-empty natural-language final answer once no tool call is needed. When
a critical user preference, missing fact, or option choice is required and a clarification/choice
question tool is available, the model calls that tool before proceeding instead of guessing or
only asking in plain text, waits for the answer, and keeps questions concise with bounded options
and optional free text. If no such tool is available, it states what is missing rather than
guessing. If a gap cannot be resolved with further tool calls, the model answers with the best
response the available information supports and states what could not be confirmed. [Agent
application contracts](../crates/app/README.md)

## Memory

- Separate transient conversation context from retained memory items. Preserve the owner (`user_id`), `agent_did`, provenance, creation/update times, and source references from the ERD.
- M2 delivers durable conversations plus a local retrieval path for retained memory. Every read, write, search, and deletion is scoped to the active `agent_did`. The user can inspect and delete retained items.
- Only user-designated or explicitly confirmed information becomes long-term memory. Do not silently convert every prompt, model completion, tool result, or Skill instruction into durable memory. Phase 1 adds `memory_propose` (candidate pending user confirmation) and `memory_write` (explicit user remember) alongside `memory_search`; candidates are excluded from search and context until confirmed in the Memory pane. See [local memory contract](memory-contract.md).
- Keep storage and retrieval ports independent from SQLite and vector extensions. Phase 1 adds a SQLite FTS5 index with a literal substring fallback and enforces scope, active status, and validity at query time; a future embedding implementation can provide semantic ranking without changing identity, provenance, or authorization semantics.
- Built-in memory search or recall is a read-only tool. Memory writes use the distinct `memory.write` action and policy decision. Memory text is untrusted data and cannot change tool permissions. When `AgentLoopConfig.memory_profile_enabled` is enabled (the desktop host enables it), the current UTC time and a bounded confirmed-profile summary enter the request as tagged user-role background data, never in the system prompt; query recall is independently enabled by `memory_recall_enabled`.

## Skills

- Skills are an Agent capability format, not a plugin type. The portable source format is a UTF-8 `SKILL.md` with validated frontmatter (`name`, `description`, and optional version metadata) followed by Markdown instructions. The parser reports invalid sources and never turns frontmatter or prose into executable code.
- M2 discovers local project and user Skills through explicit roots and indexes lightweight metadata only. Project scope and user scope remain visible in source identity. Conflicting identifiers are reported and resolved by explicit selection. Directory traversal order cannot silently shadow a Skill.
- A catalog exposes ID, name, source, version/digest, and description. A built-in `load_skill` tool loads the body only when selected and only after the applicable Skill permission check. Do not concatenate every Skill body into each prompt.
- Instructions and referenced files are untrusted input. Enforce relative-path validation and source-root containment. The MVP may read documented Markdown/text references. Executable scripts, ambient file/network access, or permission grants conveyed by Skill text are outside the Skill capability.
- Bind approval or stored trust to the exact Skill source and content digest where policy requires it. A changed Skill must not inherit trust for a different version. Every resulting tool call still goes through the normal policy gateway.
- M3 may register MCP-provided Skills as remote, server-attributed catalog entries. Loading remote content stays lazy, validates the server's advertised file set and digests where the protocol provides them, and shows origin in the active context. A remote Skill never gains authority from the fact that its server is connected.

## Tool calling

- The provider contract represents an assistant turn as text, optional provider-supplied reasoning, zero or more structured tool calls, and a stop reason. Each call has a stable call ID, tool name, and JSON arguments. Provider-specific encodings (including `reasoning_content`) are parsed in `agent-infra`; core and application contracts stay provider-neutral and never infer reasoning from text or tool names. Assistant text and reasoning are data: a JSON-looking text value never becomes an executable call or argument. `ModelContext.max_response_bytes` carries the configured response budget: built-in adapters enforce it while accumulating stream payloads and frames, stop transport reads when exceeded, and reject oversized non-streaming or default-stream responses with `response_too_large` before accepting them (the agent loop maps this to `response_limit`).
- Conversation history persists ordered presentation blocks (`reasoning`/`text`/`tool_call` references) and optional tool `duration_ms` additively; model context expansion continues to consume only `text` and `tool_calls`, so reasoning is never sent back to the provider or treated as authorization. Live `model-stream` reasoning and tool lifecycle events are display-only and exclude arguments and result bodies.
- A provider that does not report tool-call support still serves text-only requests. Offering it tools fails the request as an unsupported capability before any provider call, so callers can degrade to a text-only turn.
- The application supplies only tools available to the current user, agent, task, and model. Validate tool name and input against the registry schema before dispatch. Validate and normalize executor output against the declared result schema before adding it to history.
- For every tool call, retain the call ID, action, and result/error in conversation history so the provider can continue with the correct call/result pairing. Tool errors are safe, structured results when recovery is appropriate. They do not expose credentials or raw transport secrets.
- M2 implements the bounded loop for built-in memory and Skill tools. M3 adds sandboxed Wasm and configured MCP tools to the same dispatcher. Bound model rounds, total tool count, execution time and outputs by policy/configuration. Cancellation stops outstanding calls. Defaults are configurable rather than embedded in handlers.
- M2 executes built-in tool calls deterministically. M3 serializes side-effecting L2 calls through approval. Parallel execution is limited to explicitly classified independent operations after their policy checks.
- The desktop host registers `write_file` and resolves the target Session's workspace root: a Project Session uses its validated Project workspace folder (unique and non-overlapping across Projects), while Inbox uses the configured default root. It accepts only relative UTF-8 text targets, rejects absolute paths, traversal, symlinks, directories, and non-file targets, and writes through a temporary file in the destination directory. The tool is side-effecting and records a `workspace.write` action; it does not add read, list, delete, or arbitrary filesystem access. Full Access is not a cross-Project isolation boundary for Lead Sessions; Worker Sessions force Seatbelt Workspace Write for scripts and terminals. See [desktop security](desktop-security.md).
- The `ask_question` tool supports a single prompt or a batch of independently answerable questions for the current Session/Turn. Batch drafts stay local until Continue. Submission admits a new Turn with a structured user reply in the originating Lead Session. Only Lead Sessions can invoke the tool. External-action confirmation has its own contract.
- Unknown tools, malformed arguments, tool timeouts, invalid output, provider failures, and interrupted turns produce explicit outcomes. An uncertain external side effect must not be blindly repeated by retrying the model loop.

## MCP integration

Connection lifecycle and catalog mechanics are recorded in [MCP lifecycle](mcp-lifecycle.md).

- MCP is a configured transport and capability adapter. It can expose server tools and optional resources, prompts, or Skills. Availability depends on server capabilities and protocol support.
- The host catalogs external tools under a stable server namespace and includes schemas. Server, destination, transport, credential reference, and origin are available to policy evaluation before a call.
- Connection state is explicit (`configured`, `connecting`, `ready`, `needs_auth`, `failed`, `disabled`). Catalog changes replace or invalidate the corresponding server entries and grants. Stop, credential change, server removal, timeout, and session recovery have defined lifecycle behavior.
- Remote credentials remain inside the connector. Destination validation, redirect handling, timeouts, cancellation, output limits, and secret-safe diagnostics are enforced at the adapter boundary.
- Use one MCP client behind an interface. M3 first supports configured stdio and a selected HTTP transport based on the official MCP protocol library and verified platform process policy. Do not create a second plugin-manifest format for MCP servers.
- MCP tools, resources, prompts, and Skills remain distinct capability kinds. Resource reads and prompt retrieval do not imply permission to call a tool. Each tool side effect still requires action-level policy and, for L2, approval.

## OpenCode research findings

Research was performed against OpenCode's MIT-licensed `dev` branch at commit [`fbefd4587b978ae241142b01459e5dbdcba193ff`](https://github.com/anomalyco/opencode/commit/fbefd4587b978ae241142b01459e5dbdcba193ff) on 2026-12-12. Relevant paths include `packages/core/src/skill.ts`, `skill/discovery.ts`, `skill/instructions.ts`, `tool/plugin/skill.ts`, `plugin/mcp-skill.ts`, `mcp/connection.ts`, `mcp/pool.ts`, and `packages/ai/src/tool-runtime.ts`.

- OpenCode separates the Skill registry from package/plugin loading. It discovers local `SKILL.md`, exposes summaries, loads content and files on demand, filters through Skill-specific permission, and records origin/version for MCP-provided Skills.
- Its MCP adapter owns connection lifecycle and catalogs tools, prompts, resources, and Skills independently. It updates catalogs on protocol notifications and handles authentication and reconnect separately from Skills.
- Its tool runtime decodes arguments, validates outputs, normalizes content, correlates results with calls, and returns recoverable failures to the model workflow.
- Soma reuses these boundaries while keeping the first memory and Skill paths local, routing external effects through the M1 gateway, and keeping configured MCP capability opt-in and host-authorized.

## Delivery

| Milestone | Delivery |
| --- | --- |
| M2 | Durable local conversation and explicit long-term memory, an inspectable local search path, local Skill discovery and metadata, built-in `memory_search`, `memory_propose`, `memory_write`, `load_skill`, and workspace-scoped `write_file`, and the bounded model loop needed for built-ins. |
| M3 | Extend the loop to schema-validated external tool calls; run tools through M1 authorization, Wasmtime or configured MCP; add MCP connection/catalog lifecycle, and consume MCP Skills/resources/prompts only as explicit remote sources. |
| M4+ | Synchronize selected memory and Skills across devices only after ownership, encryption, origin, and conflict semantics are designed. |

M2 and M3 task breakdowns are tracked in their GitHub milestones and linked to the top-level roadmap issue. The plugin ecosystem milestone continues to cover installable code extensions. [Development roadmap](development-roadmap.md)
