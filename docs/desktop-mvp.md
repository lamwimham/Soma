# Desktop MVP scope

The first release is a local-first desktop application. M0 establishes the contracts and build baseline. M1 delivers authorization and credential boundaries, M2 delivers the conversation workflow, and M3 adds controlled tools. The desktop MVP is ready when the following scenarios pass on both launch targets. [Development roadmap](development-roadmap.md)

## Launch targets

| Target | Package | Release verification |
| --- | --- | --- |
| macOS 14 or later on Apple silicon (`aarch64-apple-darwin`) | Signed and notarized Tauri `.dmg` | Build on an Apple silicon runner and install on a clean account. Verify the oldest supported macOS version as well as the current version. |
| Windows 11 on x64 (`x86_64-pc-windows-msvc`) | Signed Tauri NSIS `.exe` installer | Build on a Windows x64 runner and install on a clean Windows 11 environment with the supported WebView2 runtime. Verify the full scenario list after installation. |

Apple silicon covers the current development environment. Windows x64 retains the second desktop platform proposed in the architecture. Intel macOS, Windows on Arm, and Linux remain candidates after the first release. Check the platform floor again against the chosen Tauri and platform dependencies before distributing packages. Mobile pairing and first iOS or Android bridge validation enter in M4. [Architecture design, sections 10–11](新一代Personal_Agent架构设计方案.docx)

**Delivery priority (2026-12-26):** macOS 14+ Apple silicon is the first target to complete implementation, packaging, and end-to-end acceptance. Windows 11 x64 remains in the MVP scope but is the lowest-priority workstream and follows after macOS.

## Acceptance scenarios

| Milestone | Scenario | Expected result |
| --- | --- | --- |
| M0 | Clone the repository and run the workspace checks on the documented toolchains. | The locked Rust build and contract tests pass. The application, core, adapters, and plugin contracts have documented ownership and dependency boundaries. |
| M1 | Configure a model provider, send a message, and exercise an approval-gated external L2 action through the host boundary. Try a denied action and an expired grant. | The user-initiated model send proceeds without an approval card or OS presence check; the host applies policy to the exact action and scope, rejects denied or expired actions, records results, and keeps the credential out of the UI, ordinary logs, and audit records. |
| M2 | Install the package, configure one provider, start a conversation, close the app, and reopen it. | The app opens in English by default, completes a model request, stores the conversation in SQLite, and restores it after restart. User-facing errors and accessibility labels come from the message catalog. |
| M2 | Save an explicit memory item during one conversation and request a related fact in a later turn. Inspect and delete the item. Repeat the lookup under a different Agent identity. | The relevant user-confirmed item is retrieved with provenance, deletion prevents later retrieval, and another `agent_did` cannot read it. Arbitrary prompt/tool output is not silently promoted to durable memory. |
| M2 | Add a project or user `SKILL.md` with metadata, a long instruction body, and a relative reference. Ask the Agent a matching task and then an unrelated task. | The catalog initially supplies summaries. The Agent loads full instructions on demand for the matching task and uses only contained, validated references. It does not load every Skill, execute scripts, silently shadow a duplicate, or accept authority from Skill text. |
| M2 | Use a model that requests a built-in memory or `load_skill` tool, then returns a final response. Feed an unknown tool, malformed arguments, or excessive tool-call steps. | The app validates the structured call, preserves its ID, runs the built-in capability, returns a correlated result, and continues to a final response. Invalid or over-budget calls fail safely without dispatch. |
| M2 | Disconnect the network or make the configured provider unavailable. Reopen a saved conversation and try to send a new request. | Saved conversations and memory remain readable. The app reports why inference is unavailable and preserves user input for an explicit retry. It does not silently switch providers or repeatedly resend a request. |
| M3 | Run a low-risk external tool and an external action that requires approval. Try rejecting the action, approving it, changing its destination, and reusing the same approval. | The host enforces the declared scope and runtime limits. Rejection has no external effect. Approval applies to the exact displayed action and artifact. Changed scope requires fresh approval, and the same single-use grant cannot execute again. The timeline shows each outcome. |
| M3 | Connect an explicitly configured MCP server and invoke one advertised tool through the same model tool-call loop. Change its tool catalog or disconnect it. | The call is namespaced by server, schema-validated, authorized through M1, and returned to the model under its call ID. Catalog removal blocks future calls and invalidates relevant grants. Any server-provided Skill remains origin-labelled content and receives no tool authority from the connection. |

## Later milestones

Cross-device sync and mobile enrollment begin in M4, failover and edge execution in M5, broad third-party plugin distribution in M6, and distributed compute and DePIN settlement in M7. Voice, global shortcuts, and additional UI languages can be scoped independently after the relevant desktop foundations work. The selected B · Rooms UI direction and the deferred Voice room, deliverables, and router/worker milestones are recorded in [desktop UI direction](desktop-ui-rooms.md). [Development roadmap](development-roadmap.md)
