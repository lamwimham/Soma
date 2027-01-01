# Desktop acceptance runbook (#36, #30)

This runbook records the windowed acceptance evidence for the M2 desktop workflow and the
M1 desktop rows of the acceptance matrix. It is executed on the user's machine; CI builds,
headless tests, and the browser mock of the Tauri boundary cannot replace it.

> **Completion status (2026-12-27):** the local macOS MVP acceptance is complete. A0–A8,
> B1/B2, C1/C2, E1, streaming, MCP tool/read/prompt/remote-Skill, Stop/trajectory-stats, and
> lifecycle/configuration-error evidence are recorded. Windows x64, notarization, and MCP
> connection editing are post-MVP and not required for this MVP.

## Preconditions

- The desktop UI is present at `ui/` (B · Rooms Chat first slice, #115; see
  [desktop UI direction](desktop-ui-rooms.md)). The shell supports the first-run setup card,
  chat, the three-mode **Permissions** selector, automatic app-signed approval evidence,
  Stop/Retry, the Artifacts shelf, Memory, Skills, and MCP drawers.
- MCP servers are configured in `mcp.json`; the MCP drawer can show, connect, disconnect, retry,
  enable/disable, remove, and lazily read advertised resources, prompts, and remote Skills. The
  windowed MCP read, prompt, and remote-Skill probes are recorded below; editing connection
  entries or credential references is post-MVP (#149).
- macOS 14+ Apple silicon is the local MVP target. Windows 11 x64 is post-MVP (#113) and is not
  required for local macOS acceptance.
- A configured provider endpoint and API key (for the configured-provider scenarios), or the
  development echo provider for UI-only checks. Use a test key; never paste a real key into
  screenshots, logs, or issue comments.
- There is no approval mode, card, session chip, or OS presence prompt. Model sends, external
  tools, and MCP actions receive app-signed approval evidence automatically after policy checks.
  `SOMA_APPROVAL_MODE` and the interactive approval commands/events were removed on 2026-12-27.
- The app-bar **Permissions** selector defaults to **Workspace Write** and offers **Read Only**,
  **Workspace Write**, and the retained **Full Access** compatibility choice. The mode is stored
  in `settings.json` as `permission_mode`; modes gate workspace writes and scripts and do
  not control approval behavior.
- Use a throwaway app-data directory when possible, or back up/remove `provider.json`,
  `credentials.json`, `approval-signing-key`, and `settings.json` before testing first run.
  Record the platform, app version, and permission mode.

If `SOMA_MODEL_ENDPOINT` is set, the first-run card is skipped and the environment path is
used. To exercise the setup card, launch without the `SOMA_MODEL_*` environment variables and
with no saved provider:

```sh
# first-run setup card (no model env)
cargo run --manifest-path src-tauri/Cargo.toml

# or the environment path (previous workflow; UI opens directly on Chat)
SOMA_MODEL_ENDPOINT=https://api.deepseek.com/chat/completions \
SOMA_MODEL_API_KEY=sk-<test-key> \
cargo run --manifest-path src-tauri/Cargo.toml
```

Model sends, external tools, and MCP reads execute with automatic app-signed approval evidence
in every permission mode. There is no approval card or OS presence prompt to exercise; the
external-tool and MCP rows below verify the direct path.

### Development echo-provider controls

These environment controls affect only the development echo provider, which is selected by
`SOMA_MODEL_ENDPOINT` without an API key (or by explicit fallback). They never alter a configured
provider and are not substitutes for configured-provider acceptance evidence:

- `SOMA_DEV_PROVIDER_FAIL_ONCE=1` makes the first generation fail with provider-unavailable,
  then recover.
- `SOMA_DEV_PROVIDER_DELAY_MS=<milliseconds>` inserts a delay (capped at 60 seconds) before
  generating, for Stop/cancel probes.
- `SOMA_DEV_PROVIDER_WRITE_FILE=1` makes a user turn return a scripted `write_file` call for
  `dev-acceptance.txt` with content `dev-ok`, followed by the echo reply.
- `SOMA_DEV_PROVIDER_LOAD_SKILL=<id>` makes a user turn return a scripted `load_skill` call for
  that Skill id, followed by the echo reply.

## Scenarios

| # | Scenario | Steps | Expected | Evidence |
| --- | --- | --- | --- | --- |
| A0 | First-run setup | Launch with no model env and no saved provider; submit with an empty key; then enter endpoint, model, and test key; connect | Setup card stays on screen with the catalog key hint for the empty key; after connect the app opens on Chat, the header provider status shows the model as ready, and no secret appears in `provider.json`, chat, Artifacts, or logs | Screenshot + `provider.json` excerpt (no key) |
| A1 | Configured provider turn | Send a short prompt | Reply rendered with no approval card and no OS prompt; the tool/result line appears; the Artifacts count matches the successful produced files (`write_file` or exit-0 `run_script`); audit has policy/approval/grant records from the desktop's internal model consent | Screenshot + audit query |
| A2 | Provider unavailable and retry | Use an invalid endpoint or disconnect the network; send a prompt; restore connectivity and press **Retry** | Inline error card with stable code; input remains in the conversation; Retry resumes without duplicating the user message; a successful retry renders the reply | Screenshot |
| A3 | Stop/cancel | Send a prompt and press **Stop** while the streaming draft or working row is visible | "Stopped. Nothing was sent." note plus trajectory stats (`Rounds`, `Tool calls`, `Time`); no reply; the composer re-enables; the next send works | Screenshot |
| A4 | Artifacts shelf | After a turn that wrote a file with `write_file` (or ran a script with exit code 0), open **Artifacts**; select the entry | Shelf lists only workspace files produced or run in this conversation, one entry per normalized path; selecting an entry opens Preview or the default app; `ask_question`, MCP searches, read-only tools, and failed calls do not appear; card action locates the matching entry; no fabricated deliverables | Screenshot |
| A5 | Permission mode | Switch among **Read Only**, **Workspace Write**, and **Full Access**; send a prompt; restart the app | The selector and hint update; the choice survives restart in `settings.json` as `permission_mode`; **Read Only** refuses workspace writes; no mode shows an approval card or OS prompt | Screenshot + `settings.json` excerpt |
| A6 | Automatic external/MCP approval | Under **Workspace Write**, connect a configured stdio MCP server and read an advertised resource; inspect the server log and audit | The read returns with no Allow/Deny card, no OS presence prompt, and no session chip; the server receives `resources/read`; audit records policy, app-signed approval, grant, and execution; the composer re-enables | Screenshot + server log + audit query |
| A7 | MCP prompt read | Under **Workspace Write**, connect a server advertising a prompt; submit JSON arguments and press **Get prompt** | Prompt messages render in the drawer with no approval card, OS presence prompt, or session chip; the server records `prompts/get`; audit records `mcp.read` policy/approval/grant events | Screenshot + server log + audit query |
| A8 | MCP remote Skill/file read | Load an advertised remote Skill and read a listed Skill file | Version, instructions, and file text render in the drawer with no approval card or OS prompt; the server records `skills/get` and `skills/read`; audit records `mcp.read`; an unlisted path remains rejected by host validation | Screenshot + server log + audit query |
| B1 | Memory retained across restart | Open **Memory**, save a fact, quit, relaunch, open **Memory**, and search for it | The saved item is present after restart and scoped to the current agent; **Inspect** shows memory ID, source, and updated time | Screenshots + memory search result |
| B2 | Memory inspect/delete | Search for a retained item, press **Inspect**, press **Delete** twice to confirm, restart, and search again | Inspect shows the item fields; Delete removes it; the deleted item does not reappear after restart | Screenshots + empty search result |
| C1 | Skill loaded on demand | Put a Skill in the local Skill folder; open **Skills** and confirm it is listed; ask a prompt that triggers `load_skill` | The drawer lists the discovered Skill and shows its body only when inspected; the thread shows "Skill loaded: cite" and the Artifacts shelf stays empty (`load_skill` is process-only) | Screenshot + tool call record |
| C2 | Skill change detection | After the Skill is discovered, edit its `SKILL.md`; inspect it, press **Refresh**, and inspect again | Inspect reports "The Skill changed since it was discovered."; Refresh updates version and digest; the refreshed body loads | Screenshots (debug and packaged build) + host test |
| E1 | Catalog fallback | Launch with a non-English platform locale | UI shows English (fallback); no missing-key, raw-key, or raw-code text is visible | Screenshot |

Artifacts semantics were updated on 2026-12-30 (#244): the shelf now lists only workspace files
produced by `write_file` or exit-0 `run_script`, with script runs merged into the file entry and no
result preview modal. Evidence notes below dated before that describe the earlier output list and
preview modal and are kept as historical records, not current criteria.

## Evidence recorded for #36

- **Status:** recorded and closed 2026-12-27; this is the local macOS MVP acceptance record.

- Platform and app version, permission mode, and provider used (no API key).
- Pass/fail for A0–A8, B1/B2, C1/C2, and E1; screenshots or captured error codes.
- Any deviation with the exact stable error code and whether the input was preserved.
- Confirm the M1 policy/grant path is the one used (audit records exist for each L2 request).
- The last browser-mock run is recorded in [desktop UI direction](desktop-ui-rooms.md); it is
  not windowed acceptance evidence.

> Interactive approval was removed; internal signed evidence is retained.

## macOS windowed run - 2026-12-26 (partial)

This was a local macOS-first smoke run on the existing app-data profile, not a clean-profile run.

- Host: macOS 15.5 (24F74), Apple silicon.
- Build: local debug `soma-desktop` from `main@dbcd13e`; workspace version `0.1.0`.
- Provider: configured `deepseek-chat`; at the time of this pre-mode run, legacy
  `settings.json` had `external_tools_trusted: true` (now migrated to **Full Access**). Model
  sends auto-approved as intended.
- Artifacts:
  - **A1 pass** - a real prompt (`请创建 mac-acceptance.txt，内容写 mac-ok`) invoked `write_file`,
    created a 7-byte file, rendered the reply with no approval card, and increased Artifacts to 3.
    Audit has `model.invoke` policy, approval, grant-issued, grant-used, and outcome records plus
    `workspace.write` policy/outcome records.
  - **A4 pass (backdrop close not separately checked)** - Artifacts listed only real tool outcomes;
    the new result preview showed tool, call id, outcome, summary, and raw result. The close button
    and Escape closed the preview and left focus on the trigger.
  - **E1 pass** - the system locale was `zh-Hans-CN`; the chat UI rendered English fallback copy.
  - **Not run:** A0 (clean-profile first-run setup), A2 (invalid endpoint/offline retry), A3
    (Stop/cancel), A5 (permission-mode change and restart; the pre-mode legacy selector was not
    tested either).
  - **Deferred at the time of that probe:** B1/B2 and C1/C2. Later probes below cover them to the
    extent stated there.
- Evidence captured locally: screenshots of the reply/Artifacts/preview, workspace file content,
  conversation rows 45-47, and the audit records above. No API key is recorded.
- At the time, this did not close #36; packaging, the remaining runnable rows, signed M1 evidence,
  and the deferred UI slices remained open.

## macOS local-secret and permission-mode probe - 2026-12-26 (partial)

This was a follow-up probe after removing OS Keychain access.

- Host: macOS 15.5 (24F74), Apple silicon.
- Build: local debug `soma-desktop` from the local-secret-storage iteration; workspace version `0.1.0`.
- Provider: local echo provider (`SOMA_MODEL_ENDPOINT` without an API key) for the mode and restart
  checks; a temporary clean app-data profile for the first-run checks.
- Artifacts:
  - **A0 partial pass** - a clean-profile launch opened first-run setup with no Keychain prompt;
    submitting an empty key showed the catalog key hint. A key submission completed setup, showed
    `deepseek-chat · ready`, wrote `credentials.json` (0600) with no secret in `provider.json`, and
    the setup note now says the key is stored locally in a restricted file. The temporary profile was
    deleted after the probe; log scanning and a real-provider connection test remain open.
  - **A5 partial pass** - the Permissions selector switched among **Read Only**, **Workspace Write**,
    and **Full Access**; the hint updated. The selection survived a restart in `settings.json` as
    `permission_mode`; a prompt sent under **Read Only** received the echo reply. **Read Only**'s
    workspace-write refusal and **Full Access**'s no-card path were covered by later probes rather
    than this one. No Keychain prompt appeared.
  - **Not run:** A2 (invalid endpoint/offline retry), A3 (Stop/cancel) in the window, A5's file
    subcheck, and a real provider call after local-secret migration.
- Evidence captured locally: screenshots of the setup card and empty-key validation, permission
  mode selection and restart, and the mode hints; `settings.json`, `provider.json` (no key), and
  `credentials.json` (0600) excerpts without secrets.
- At the time, this did not close #36; later probes completed the local macOS acceptance.

## macOS first-run setup probe - 2026-12-26 (A0 pass)

- Host: macOS 15.5 (24F74), Apple silicon.
- Build: local debug `soma-desktop` with local credential storage; temporary clean app-data
  profile; launched with no `SOMA_MODEL_*` environment variables and no saved provider.
- **A0 pass**:
  - The clean-profile launch opened the first-run setup card with no Keychain prompt. Empty-key
    validation had already been captured in the local-secret probe on the same setup flow.
  - Entering the endpoint/model and the test string `sk-test-acceptance-only`, then pressing
    **Connect & continue**, opened Chat with `deepseek-chat · ready`. `provider.json` contained
    no key; `credentials.json` existed with mode `0600`; a log scan found no copy of the test
    string.
  - Quitting and relaunching with the same profile loaded provider mode `configured` without
    model environment variables or a Keychain prompt, and the top bar still showed
    `deepseek-chat · ready`.
  - No provider request was sent, so the test string was not validated against DeepSeek.
- The temporary profile was deleted after the probe.

## macOS development-provider acceptance probe - 2026-12-26 (partial)

This probe used the development echo provider with the new test controls; it did not call a
configured provider.

- Host: macOS 15.5 (24F74), Apple silicon.
- Build: local debug `soma-desktop` with the development-provider controls; temporary clean
  app-data profiles.
- **A2 partial pass** - with `SOMA_DEV_PROVIDER_FAIL_ONCE=1`, a prompt produced the error card
  "The model provider is unavailable." with **Retry**; the user message remained visible. **Retry**
  rendered the echo reply without duplicating the user message. The production network/endpoint
  failure path remains to be recorded against a configured provider.
- **A3 pass with the development provider** - with `SOMA_DEV_PROVIDER_DELAY_MS=10000`, the
  working row appeared with Stop. Stop produced "Stopped. Nothing was sent.", no reply appeared
  for the stopped turn, and the composer re-enabled. The next prompt produced the echo reply.
  A configured-provider cancellation run remains open.
- **A5 partial pass with the development provider** - with `SOMA_DEV_PROVIDER_WRITE_FILE=1`:
  - **Read Only** produced the tool outcome "Tool failed: permission_denied write_file"; the
    Artifacts count increased, and no `dev-acceptance.txt` existed in the workspace.
  - **Workspace Write** produced "File written: dev-acceptance.txt write_file" and wrote the file
    with content `dev-ok`.
  - The mode switch updated the selector hint and persisted in `settings.json`.
- The later configured-provider probe covers A2/A3 and the A5 read/write subchecks.
- The temporary profiles were deleted after the probe.

## macOS Memory drawer probe - 2026-12-26 (partial)

This probe used the development echo provider and a temporary clean app-data profile.

- Host: macOS 15.5 (24F74), Apple silicon.
- Build: local debug `soma-desktop` with the Memory drawer.
- **B1 partial pass** - saved `memory-acceptance-1` through **Memory**; after quitting and restarting,
  searching for the same text returned the item with its fact kind and captured timestamp.
  **Inspect** showed the memory ID, `desktop` source, and updated time. Agent scoping and cross-agent
  isolation are covered by host tests rather than this windowed probe.
- **B2 pass** - **Inspect** succeeded; the first **Delete** click changed the action to **Confirm
  delete**, the second click removed the item, and the list reported "No retained memory matches."
  After another restart, the same search still returned no matches.
- The temporary profile was deleted after the probe.

## macOS Skills drawer probe - 2026-12-26 (C1 pass, C2 pass)

This probe used the development echo provider and a temporary clean app-data profile with
`skills/user/cite/SKILL.md` present.

- Host: macOS 15.5 (24F74), Apple silicon.
- Build: local debug `soma-desktop` with the Skills drawer and `SOMA_DEV_PROVIDER_LOAD_SKILL=cite`.
- **C1 pass with the development provider** - **Skills** listed the discovered `cite` Skill with
  its user scope, version, id, and digest. **Inspect** loaded the body from disk only on demand.
  A prompt produced a scripted `load_skill` call; the thread showed "Skill loaded: cite" with the
  `load_skill` tool chip, and **Artifacts** counted two committed `load_skill` outcomes over two
  turns. No approval card appeared. The configured-provider probe below also loaded a Skill
  through the real model.
- **C2 pass** - after editing `SKILL.md` following discovery, **Inspect** reported
  "The Skill changed since it was discovered."; **Refresh** then showed "Skills refreshed." and
  updated the version and digest. In the packaged build (see below), the same window's **Inspect**
  then loaded the updated body. The host test `refreshes_skills_and_rejects_stale_bodies` also
  covers stale rejection, refresh, and loading the refreshed body.
- The temporary profile was deleted after the probe.

## macOS configured-provider acceptance probe - 2026-12-26 (partial)

A temporary clean profile was configured through the signed app's first-run setup with a real
DeepSeek key supplied locally by the user. The key is not recorded in the repository, logs, or
screenshots. A local loopback CONNECT proxy was used only to make the network path fail and
recover deterministically while keeping the configured endpoint and credential unchanged; it
tunnelled TLS end to end and did not inspect the encrypted payload.

- Host: macOS 15.5 (24F74), Apple silicon.
- Build: signed packaged app from `main` at `9a0ae41`.
- **A0 pass (packaged build)** - first-run setup accepted the real key and wrote `credentials.json`
  with mode `0600`; `provider.json` contained no key; a restart loaded provider mode `configured`.
- **A1 pass** - a real prompt (`在吗`) received a real model reply, with no approval card or OS
  prompt; the header provider status showed `deepseek-chat · ready`.
- **A2 pass** - with the loopback proxy returning `502`, a prompt produced "The model provider
  is unavailable." and the saved user message with **Retry**. Switching the proxy to tunnel mode
  and pressing **Retry** produced a real reply; the turn used two `memory_search` calls, Artifacts
  showed 2, and the user message was not duplicated.
- **A3 pass** - with the proxy delaying the first request, **Stop** produced "Stopped. Nothing
  was sent." and only the user message persisted. After switching the proxy to tunnel mode, the
  next prompt received the real reply "ready".
- **A5 partial pass** - under **Workspace Write**, the real model called `write_file` and created
  `real-acceptance.txt` (7 bytes, `real-ok`). Switching to **Read Only** (hint updated;
  `settings.json` recorded `read_only`) and asking for another write produced
  `permission_denied` and no `real-readonly.txt`.
- **C1 pass** - with a local `cite` Skill, a real prompt loaded it through `load_skill`; the
  thread showed "Skill loaded: cite" and Artifacts counted 1, with no approval card.
- Post-MVP follow-ups at the time of this probe: MCP connection configuration and credential
  references. Notarization is not required for the local MVP. Temporary profiles from this probe
  were deleted.

## macOS signed-package probe - 2026-12-26

- Host: macOS 15.5 (24F74), Apple silicon.
- Build: release `.app`/`.dmg` from `main` at `9a0ae41` (Memory and Skills drawers) with the
  local Developer ID Application identity; `Entitlements.plist` supplies the Wasm JIT entitlement.
  The app's `LSMinimumSystemVersion` is `14.0`; the build timestamp is 2026-12-26 20:14:21.
- **Verified:** `codesign --verify --deep --strict` reported the app valid and satisfying its
  Designated Requirement; the signature carries the hardened-runtime flag, a Developer ID
  authority chain, and a timestamp. The app entitlement is
  `com.apple.security.cs.allow-jit`. The DMG is signed and passes `hdiutil verify`. The signed
  app launched in a temporary clean profile using the development echo provider; the window
  showed the current Chat shell with **Memory** and **Skills**. In the packaged app, **Skills**
  listed `cite`, **Inspect** loaded its body, an edit after discovery produced the stale-Skill
  error, and **Refresh** followed by **Inspect** loaded the updated body in the same window.
  The DMG SHA-256 is `b33b08aaa30b3055780d7c2470c6d243d2dceb1af0600d6b9fa76591bdc97584`.
- **Not part of this MVP:** Gatekeeper reports `source=Unnotarized Developer ID`, and
  `stapler validate` reports no ticket. Notarization credentials (`APPLE_ID`/`APPLE_PASSWORD`/
  `APPLE_TEAM_ID` or an App Store Connect API key) are not configured. Notarization/stapling are
  post-MVP and are not required for the local macOS MVP.

## macOS streaming output probe - 2026-12-27

The configured-provider probes above were recorded on the earlier `9a0ae41` signed build. This
probe rechecked the new streaming event path with the same real provider in temporary clean
profiles; the key is not recorded in the repository, logs, or screenshots, and the temporary
profiles were deleted afterwards.

- Host: macOS 15.5 (24F74), Apple silicon.
- Builds: a local debug `soma-desktop` from the streaming feature branch and a rebuilt
  Developer ID-signed `.app` with the same signing configuration. The rebuilt app's timestamp is
  2026-12-27 00:01:59; `codesign --verify --deep --strict` reports it valid and satisfying its
  Designated Requirement, `hdiutil verify` passes, and the DMG SHA-256 is
  `d4adaced4858690872300e6b955453052d1081963c33182a3ffe2d5e6da51ad6`. Notarization/stapling were not
required for the local MVP.
  remain open.
- **Streaming text pass** - at roughly 0.6 seconds after sending a prompt for a multi-paragraph
  Chinese answer, the window showed a partial assistant draft with a caret while the working row
  still offered **Stop**. By roughly 2.1 seconds the committed turn replaced the draft, with no
  duplicated message. The rebuilt signed app repeated the partial-then-committed behavior for a
  short explanation prompt.
- **Streaming with a tool round pass** - a prompt that explicitly invoked `memory_search`
  completed the tool round and streamed the final assistant round. The final thread showed one
  tool line (`0 memory matches memory_search`) and Artifacts counted 1. The conversation store
  contained one user message, one assistant tool-call message, and one final assistant message
  for that turn.
- Streaming text is display-only until the turn commits; tool execution is not yet streamed.
  The A2/A3/A5/C1 probes above were recorded before streaming was added; host tests cover the
  shared failure, stop, permission, and Skill loop contracts.

## macOS MCP configuration and tool invocation probe - 2026-12-27

This probe exercised the new desktop MCP drawer and configured stdio server in a temporary clean
profile. The profile used the same real configured provider (`deepseek-chat`) and a local Python
stdio echo server; the provider key was copied only into the temporary profile and is not
recorded in the repository or screenshots. The temporary profile was removed after the probe.

- Host: macOS 15.5 (24F74), Apple silicon.
- Builds: a debug `soma-desktop` from the MCP feature branch and a rebuilt
  Developer ID-signed `.app`. The signed app's timestamp is 2026-12-27 04:06:50;
  `codesign --verify --deep --strict` reports it valid and satisfying its Designated
  Requirement, `hdiutil verify` passes, and the DMG SHA-256 is
  `2ce28a48f6894dd42dcdb6caf3af0db13cfe9cc53d059dc85d888340a7d06949`. Notarization/stapling were not
required for the local MVP.
  remain open.
- **MCP drawer pass** - `mcp.json` configured one stdio server (`echo`). The **MCP** drawer
  listed it as Configured; **Connect** produced Ready with server name `soma-echo-mcp`, version
  `0.1.0`, transport `stdio`, and one advertised `echo` tool. **Disconnect** cleared the catalog
  and returned the server to Configured; **Connect** restored Ready and the catalog. The signed
  app showed the same state and catalog.
- **MCP tool invocation pass** - a real prompt asked the model to call `mcp_echo_echo`; the
  provider saw the wire-safe alias and the app received `mcp/echo/echo`. The thread showed
  `Tool completed. mcp/echo/echo` and Artifacts incremented; the debug run's audit contained
  `policy_decision`, `approval_outcome`, `grant_issued`, `grant_used`, and `execution_outcome`
  for `mcp.invoke`. The rebuilt signed app repeated the connect and invocation and returned
  `echo: final-build-mcp`.

## macOS MCP lifecycle and configuration-error probe - 2026-12-27

This probe exercised the configured stdio server lifecycle and configuration-error handling in
the MCP drawer. It used the same real configured provider (`deepseek-chat`), with the provider key
copied only into a temporary clean profile. The temporary profile and test server were removed
after the probe; no key or profile data is recorded here.

- Host: macOS 15.5 (24F74), Apple silicon.
- Builds: the lifecycle checks used a Developer ID-signed `.app` timestamp
  2026-12-27 06:48:16; `codesign --verify --deep --strict` reports it valid and satisfying its
  Designated Requirement, `hdiutil verify` passes, and the DMG SHA-256 is
  `f692946e52efa29909a7080d94f233a2b2c5acc353ba1bad209cd87fb70c4def`. The lifecycle and
  configuration-error checks used a later signed `.app` timestamp 2026-12-27 09:23:29, with the
  same signing/verify results and DMG SHA-256
  `054d8df1ea02f7bd32d9caaa8f59d763673342d419c334a73950c7cbac725493`; it includes the
  configuration-error and enable/disable/remove commits. Notarization/stapling were not required
  for the local MVP.
- **Connect pass** - `mcp.json` configured one stdio server (`echo`). Under **Workspace Write**,
  **Connect** produced Ready with the `echo` tool and the `doc://guide`, `doc://blob`, `summarize`,
  and remote Skill `notes` capabilities.
- **Lifecycle and configuration-error pass** - On the later signed build with the same server,
  **Disable** changed the row to Disabled, cleared its catalog, and wrote `"enabled": false` to
  `mcp.json`; **Enable** returned it to Configured with a **Connect** action (still required) and
  wrote `"enabled": true`; **Remove** required **Confirm remove** (Cancel restored the row), then
  wrote `{"servers": []}` at mode 0600 and removed the server row. Restarting with malformed
  `mcp.json` printed a diagnostic to stderr and the drawer showed the generic "MCP configuration
  could not be loaded. Check mcp.json and restart." error plus "No MCP servers configured."; file
  contents were not echoed.

## macOS Stop and trajectory-stats windowed probe - 2026-12-27

- Host: macOS 15.5 (24F74), Apple silicon. Build: Developer ID-signed app at
  2026-12-27 11:25:40; `codesign --verify --deep --strict` passed, `hdiutil verify` passed,
  DMG SHA-256 `ec04bea1ac04aaa490dc561237fd01669fd541528706b137c13e9b6c2a53f4c5`. This build
  includes the #144 Stop/trajectory-stats change and the bootstrap placeholder-template fix.
- Setup: a temporary clean HOME with the real configured `deepseek-chat` provider and default
  Workspace Write permission mode. No MCP server was configured. The temporary profile was
  removed after the probe.
- **A3 Stop/cancel pass** - Sent "Write a detailed 2000-word essay about the history of tea.
  Begin immediately and keep writing the full essay." The working row showed Stop, the thread
  streamed the essay, and the composer was disabled. Pressing Stop removed the transient draft,
  kept the committed user message, and showed "Stopped. Nothing was sent. · Rounds: 1 · Tool
  calls: 0 · Time: 5.4s" with no assistant reply; the composer re-enabled. The three values are
  the backend `TurnView.stats` for the cancelled round; the real streaming request was cancelled
  mid-generation.
- **Catalog placeholder fix** - An earlier run on the same branch showed
  `ui.turn.stats.missing_argument` in the stopped note because bootstrap rendered
  placeholder-bearing catalog keys with empty arguments. Bootstrap now preserves the
  placeholder template for frontend formatting, which also fixes `ui.mcp.binary_item`. The final
  build above shows the rendered stats.
- Post-MVP follow-ups: MCP connection configuration and credential references. Notarization and
  Windows are not required for the local macOS MVP.

## macOS automatic MCP read windowed probe - 2026-12-27

- Host: macOS 15.5 (24F74), Apple silicon. Build: Developer ID-signed app at
  2026-12-27 12:17:01; `codesign --verify --deep --strict` passed, `hdiutil verify` passed,
  DMG SHA-256 `d4231ff0f7acf4da80d6b99b0f3a3be22689d489886a6fc9e36b32b678cbdcee`.
- Setup: a temporary clean HOME with the configured `deepseek-chat` provider (not called in
  this probe), Workspace Write mode, and `mcp.json` pointing at a stdio echo server. The
  temporary profile was removed after the probe.
- **A6 pass** - The MCP drawer connected `echo` as `soma-echo-mcp` version 0.1.0 with the `echo`
  tool and `doc://guide` resource. Pressing **Read** returned "Hello from the MCP resource."
  with no Allow/Deny card, no LocalAuthentication prompt, and no session chip; the composer
  re-enabled. The server log recorded `resources/read` for `doc://guide`. The audit recorded
  `policy_decision`, `approval_outcome`, `grant_issued`, `grant_used`, and `mcp_capability` for
  `mcp.read` under the same request id. No approval UI command/event is registered in the built
  UI or Tauri command list.

## macOS MCP prompt and remote-skill windowed probe - 2026-12-27

- Host: macOS 15.5 (24F74), Apple silicon. Build: the same Developer ID-signed app at
  2026-12-27 12:17:01 (DMG SHA-256
  `d4231ff0f7acf4da80d6b99b0f3a3be22689d489886a6fc9e36b32b678cbdcee`).
- Setup: a temporary clean HOME with the configured provider (not called in this probe),
  Workspace Write mode, and `mcp.json` pointing at a stdio server advertising tools, resources,
  prompts, and remote Skills. The temporary profile was removed after the probe.
- **A7 prompt pass** - The drawer listed prompt `summarize`; **Get prompt** with `{}` arguments
  sent `prompts/get` and rendered "Please summarize:". No approval card, OS presence prompt, or
  session chip appeared.
- **A8 remote Skill pass** - **Load skill** sent `skills/get` for `notes` version 1.0.0 and
  rendered its instructions. **Read file** on `SKILL.md` and then `notes.txt` sent two
  `skills/read` requests and rendered the returned file text. No approval UI appeared.
- The server log recorded `prompts/get` once, `skills/get` once, and `skills/read` twice. The
  audit recorded four `mcp.read` groups, each with `policy_decision`, `approval_outcome`,
  `grant_issued`, `grant_used`, and `mcp_capability`.

## Out of scope for this run

- Notarization/stapling and production distribution packaging (post-MVP); Windows platform checks
  (#113, post-MVP).
- Voice room, deliverables/artifacts, router/worker sessions, compact/separate window, and MCP
  connection configuration and credential-reference UI (later slices; see
  [desktop UI direction](desktop-ui-rooms.md)).

## After the run

The local macOS acceptance rows are complete. #36 closed on 2026-12-27; M1, M2, and M3 milestone
status is tracked in [milestone alignment](milestone-alignment.md). Post-MVP work is tracked
there separately.

## Post-MVP macOS workspace script execution probe - 2026-12-27

This probe covers post-MVP #151. It does not change the M0–M3 completion record above.

- Host: macOS 15.5 (24F74), Apple silicon.
- Build: Developer ID-signed app bundle built 2026-12-27 20:07:00, version 0.1.0.
  `codesign --verify --deep --strict` reports it valid and satisfying its Designated
  Requirement. The bundle contains the `run_script` host integration and the updated
  permission-mode hint.
- Setup: temporary clean HOME with the configured `deepseek-chat` provider, **Workspace
  Write**, and workspace `~/SomaWorkspace` under that temporary HOME. The temporary profile
  is removed after the probe; no API key is recorded here.
- **Windowed launch check** - The user-captured Soma window showed
  `deepseek-chat · ready`, the **Workspace Write** selector, and the updated hint
  "Workspace Write: workspace edits and scripts allowed". The conversation was empty at that
  point and no approval card or OS presence prompt was shown.
- **Host verification** - `cargo test --locked -p agent-host --test desktop_host run_script_`
  passes seven tests on this host: Read Only rejection, sandboxed workspace writes with
  outside reads/writes blocked and outbound network allowed, scrubbed environment, Full Access direct
  execution, non-zero exit codes plus output budget, timeout descendant cleanup, and
  cooperative-cancellation descendant cleanup. `cargo test -p agent-host --lib` also covers
  the desktop development policy's L2 `workspace.script` rule and the script argument/path
  validation.
- **Scope and limitation** - The final windowed `run_script` invocation and result screenshot
  were not completed: the automation host lacked macOS ScreenCapture and synthetic input
  permissions, and the user could not perform the manual input. This record therefore covers
  the signed-app windowed launch plus the macOS host execution tests above; it does not claim
  a windowed tool-call result. The temporary profile was removed after the probe.

## Post-MVP macOS terminal Workbench probe - 2026-12-28

This record covers post-MVP #162. It does not change the M0–M3 completion record above.

- Host: macOS 15.5 (24F74), Apple silicon.
- **Host verification** - `cargo test -p agent-host --test desktop_host terminal_` passes five
  integration tests against the real PTY and Seatbelt boundary: Read Only open/input denial with
  `permission_denied` audit outcomes and grant usage, interactive command output with resize and
  multiple independent sessions plus descendant process-group cleanup on close, bounded output
  with truncation cursors, Workspace Write Seatbelt isolation with scrubbed environment, and
  Full Access direct execution plus input/size validation and unknown-session errors. Unit tests
  cover the output ring buffer and size/id/input validation; Tauri tests cover snapshot mapping
  and the UI key catalog.
- **UI/browser verification** - `node scripts/test-workbench.mjs` covers terminal tab multiple
  instances, Guide replacement, persistence and malformed/stale repair; `node
  scripts/test-ui-contract.mjs` covers catalog keys, commands, policy actions, Guide Read Only
  disabling, terminal page states and docs. Browser mock checks pass 14/14 for terminal open,
  input/output, interrupt, resize, multiple tabs, exit state and close cleanup; 4/4 for a
  persisted stale terminal tab rendering closed and disabling input; and 2/2 for Read Only Guide
  disabling without opening a session. A mock screenshot confirmed the terminal header, status
  badge, output log and input layout.
- **Feedback follow-up** - The app icon and in-app brand marks use `assets/logo.png`/`ui/logo.png`.
  Terminal rendering now uses vendored xterm.js v5.5.0 + Fit Addon v0.10.0 with inline keyboard/IME
  input (no separate input box), ANSI/UTF-8 handling, and a forced UTF-8 PTY locale; host tests
  assert Chinese output and UTF-8-safe buffering. Browser screenshots confirmed the coloured
  prompt, Chinese output, command echo, cursor, and exited state.
- **Limit** - Windowed synthetic clicking inside the signed app was not captured in this probe;
  host integration tests exercise the real PTY/Seatbelt and the browser mock exercises the UI
  controller and screenshots. Signed-app packaging is rechecked by the release build after merge.
