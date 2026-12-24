# Desktop acceptance runbook (#36, #30)

This runbook records the windowed acceptance evidence for the M2 desktop workflow and the
M1 desktop rows of the acceptance matrix. It is executed on the user's machine; CI builds,
headless tests, and the browser mock of the Tauri boundary cannot replace it.

## Preconditions

- The desktop UI is present at `ui/` (B · Rooms Chat first slice, #115; see
  [desktop UI direction](desktop-ui-rooms.md)). The shell supports the first-run setup card,
  chat, inline approval, Stop/Retry, the Results shelf, and the session approval chip.
- Not in this slice, so the related rows are deferred: memory/Skills management panels
  (B1/B2/C1/C2 below) and MCP configuration/status UI (#112). The backend commands remain.
- macOS 14+ Apple silicon with Touch ID (or device password fallback), or Windows 11 x64
  (Windows build/CI is tracked in #113; non-macOS approval currently fails closed).
- A configured provider endpoint and API key (for the configured-provider scenarios), or the
  development echo provider for UI-only checks. Use a test key; never paste a real key into
  screenshots, logs, or issue comments.
- Approval mode `prompt` for the per-card approval rows (Deny, Allow once, Allow for 5 min),
  or `session:900` for the session-mode rows. `auto` is a development mode and must be excluded
  from acceptance evidence.
- Use a throwaway app-data directory when possible, or back up/remove `provider.json` and the
  keyring entry before testing first run. Record the platform, app version, and approval mode.

If `SOMA_MODEL_ENDPOINT` is set, the first-run card is skipped and the environment path is
used. To exercise the setup card, launch without the `SOMA_MODEL_*` environment variables and
with no saved provider:

```sh
# first-run setup card (no model env)
cargo run --manifest-path src-tauri/Cargo.toml

# or the environment path (previous workflow; UI opens directly on Chat)
SOMA_MODEL_ENDPOINT=https://api.deepseek.com/chat/completions \
SOMA_MODEL_API_KEY=sk-<test-key> \
SOMA_APPROVAL_MODE=session:900 \
cargo run --manifest-path src-tauri/Cargo.toml
```

The first L2 request prompts for platform verification once, then the session delegation
covers the same action scope for the configured TTL. Restart the app to exercise the prompt
path again.

## Scenarios

| # | Scenario | Steps | Expected | Evidence |
| --- | --- | --- | --- | --- |
| A0 | First-run setup | Launch with no model env and no saved provider; submit with an empty key; then enter endpoint, model, and test key; connect | Setup card stays on screen with the catalog key hint for the empty key; after connect the app opens on Chat, the top bar shows the model as ready, and no secret appears in `provider.json`, chat, Results, or logs | Screenshot + `provider.json` excerpt (no key) |
| A1 | Configured provider turn | Send a short prompt; wait for the inline approval card; choose **Allow once**; confirm the OS prompt | Reply rendered; the card collapses to "Allowed once"; the tool/result line appears; the Results count matches the committed tool outcomes; audit has policy/approval/grant records | Screenshot + audit query |
| A2 | Provider unavailable and retry | Use an invalid endpoint or disconnect the network; send a prompt; restore connectivity and press **Retry** | Inline error card with stable code; input remains in the conversation; Retry resumes without duplicating the user message; a successful retry renders the reply | Screenshot |
| A3 | Stop/cancel | Send a prompt and press **Stop** while the working row is visible; repeat and press Stop while an approval card is pending | "Stopped. Nothing was sent." note (or the card becomes stopped); no reply; the composer re-enables; the next send works | Screenshot |
| A4 | Results shelf | After a turn that used a tool (for example `memory_search`), open **Results**; select the item; close the preview with the button, backdrop, and Escape | Shelf lists real tool outcomes only; the preview shows tool, call id, outcome, summary, and raw body; no fabricated deliverables; focus returns to the trigger | Screenshot |
| D1 | Approval denied | Send a prompt that reaches the model request; choose **Deny** on the inline card | No OS prompt; card shows "Not run — you denied access"; no grant or external call; **Try again** opens a fresh request; audit records the decision | Screenshot + audit |
| D2 | Approval success and session chip | With `prompt` mode, choose **Allow for 5 min**; confirm the OS prompt; after the reply, send another request with the same model scope; then press Revoke on the chip and send again | First request runs; chip shows the active countdown and Revoke; the second matching request runs without a card; after Revoke the next request asks again; audit shows approval/grant records | Screenshots + audit query |
| D3 | Device verification failure / locked device | Cancel the OS prompt; then lock the screen, attempt an L2 request, and unlock after the prompt elapses | Card shows "Not run — device confirmation failed" (or expired for the timeout); no dispatch; Retry is available; no grant is issued | Screenshot + audit |
| E1 | Catalog fallback | Launch with a non-English platform locale | UI shows English (fallback); no missing-key, raw-key, or raw-code text is visible | Screenshot |
| E2 | Session expiry/revoke | With `prompt` mode, Allow for 5 min; press Revoke and request the same scope again; separately, wait past the 5-minute TTL and request again | Both paths prompt again; the chip disappears on expiry/revoke | Screenshot + note |

Deferred rows (not runnable in the Chat first slice; kept for the next UI slice):

| # | Scenario | Why deferred |
| --- | --- | --- |
| B1 | Memory retained across restart | No memory management UI in this slice; backend commands/tests remain |
| B2 | Memory inspect/delete | Same |
| C1 | Skill loaded on demand via UI timeline | No Skills panel or separate activity timeline; tool outcomes appear in the thread/Results shelf and are covered by host tests |
| C2 | Skill change detection | Same |

## Evidence to record on #36

- Platform and app version, approval mode, and provider used (no API key).
- Pass/fail for A0–E2 and the deferred rows; screenshots or captured error codes.
- Any deviation with the exact stable error code and whether the input was preserved.
- Confirm the M1 policy/grant path is the one used (audit records exist for each L2 request).
- The last browser-mock run is recorded in [desktop UI direction](desktop-ui-rooms.md); it is
  not windowed acceptance evidence.

## Out of scope for this run

- Production signed/notarized packaging (M2) and the M1 locally signed platform checks (#24).
- Windows Hello approval evidence (a Windows x64 machine is required).
- `SOMA_APPROVAL_MODE=auto` (development only).
- Voice room, deliverables/artifacts, router/worker sessions, compact/separate window, memory
  and Skills management UI, and MCP configuration UI (later slices; see
  [desktop UI direction](desktop-ui-rooms.md)).

## After the run

Update this file's evidence table in the PR that closes the remaining #36 rows, then update
`docs/m1-acceptance.md` platform rows together with #24's signed evidence.
