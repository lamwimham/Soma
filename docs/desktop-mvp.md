# Desktop MVP scope

The first release is a local-first desktop application. M0 establishes the contracts and build baseline. M1 delivers authorization and credential boundaries, M2 delivers the conversation workflow, and M3 adds controlled tools. The desktop MVP is ready when the following scenarios pass on both launch targets. [Development roadmap](development-roadmap.md)

## Launch targets

| Target | Package | Release verification |
| --- | --- | --- |
| macOS 14 or later on Apple silicon (`aarch64-apple-darwin`) | Signed and notarized Tauri `.dmg` | Build on an Apple silicon runner and install on a clean account. Verify the oldest supported macOS version as well as the current version. |
| Windows 11 on x64 (`x86_64-pc-windows-msvc`) | Signed Tauri NSIS `.exe` installer | Build on a Windows x64 runner and install on a clean Windows 11 environment with the supported WebView2 runtime. Verify the full scenario list after installation. |

Apple silicon covers the current development environment. Windows x64 retains the second desktop platform proposed in the architecture. Intel macOS, Windows on Arm, and Linux remain candidates after the first release. Check the platform floor again against the chosen Tauri and platform dependencies before distributing packages. Mobile pairing and first iOS or Android bridge validation enter in M4. [Architecture design, sections 10–11](新一代Personal_Agent架构设计方案.docx)

## Acceptance scenarios

| Milestone | Scenario | Expected result |
| --- | --- | --- |
| M0 | Clone the repository and run the workspace checks on the documented toolchains. | The locked Rust build and contract tests pass. The application, core, adapters, and plugin contracts have documented ownership and dependency boundaries. |
| M1 | Configure a model provider and exercise an approval-gated request through the host boundary. Try a denied action and an expired grant. | The host applies the policy to the exact action and scope. It rejects denied or expired requests, records the result, and keeps the credential out of the UI, ordinary logs, and audit records. |
| M2 | Install the package, configure one provider, start a conversation, close the app, and reopen it. | The app opens in English by default, completes a model request, stores the conversation in SQLite, and restores it after restart. User-facing errors and accessibility labels come from the message catalog. |
| M2 | Disconnect the network or make the configured provider unavailable. Reopen a saved conversation and try to send a new request. | Saved conversations and memory remain readable. The app reports why inference is unavailable and preserves user input for an explicit retry. It does not silently switch providers or repeatedly resend a request. |
| M3 | Run a low-risk tool and an external action that requires approval. Try rejecting the action, approving it, and reusing the same approval. | The host enforces the declared scope and runtime limits. Rejection has no external effect. Approval applies to the displayed action and artifact. The same single-use grant cannot execute again. The activity timeline shows the outcome. |

## Later milestones

Cross-device sync and mobile enrollment begin in M4, failover and edge execution in M5, broad third-party plugin distribution in M6, and distributed compute and DePIN settlement in M7. Voice, global shortcuts, and additional UI languages can be scoped independently after the relevant desktop foundations work. [Development roadmap](development-roadmap.md)
