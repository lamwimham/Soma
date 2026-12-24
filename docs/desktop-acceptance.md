# Desktop acceptance runbook (#36, #30)

This runbook records the windowed acceptance evidence for the M2 desktop workflow and the
M1 desktop rows of the acceptance matrix. It is executed on the user's machine; the CI
builds and headless tests cannot replace it.

## Preconditions

- The desktop UI shell (#115) is present (currently `src-tauri/ui` is missing, so this runbook
  cannot be executed end to end until #115 lands) and MCP configuration/status IPC/UI (#112) is
  available for the MCP rows.
- macOS 14+ Apple silicon with Touch ID (or device password fallback), or Windows 11 x64
  (Windows build/CI is tracked in #113).
- A configured provider endpoint and API key (for the configured-provider scenarios), or the
  development echo provider for UI-only checks.
- Approval mode `session:900` for the acceptance run (prompt-only runs are also valid but
  slower). `auto` is a development mode and must be excluded from acceptance evidence.
- Use a throwaway app-data directory when possible; record the platform and app version.

```sh
SOMA_MODEL_ENDPOINT=https://api.deepseek.com/chat/completions \
SOMA_MODEL_API_KEY=sk-<test-key> \
SOMA_APPROVAL_MODE=session:900 \
cargo run --manifest-path src-tauri/Cargo.toml
```

The first L2 request prompts for platform verification once, then the session delegation
covers the same action scope for 900 seconds. Restart the app to exercise the prompt path again.

## Scenarios

| # | Scenario | Steps | Expected | Evidence |
| --- | --- | --- | --- | --- |
| A1 | Configured provider turn | Send a short prompt | Reply rendered; timeline shows the model response; audit has policy/approval/grant records | Screenshot + audit query |
| A2 | Provider unavailable | Disconnect network or use an invalid endpoint; send a prompt | Recoverable error with stable code; input preserved; retry succeeds after recovery | Screenshot |
| B1 | Memory retained across restart | Save a memory item in the sidebar; restart the app; search for it | The item is listed after restart and only for this agent | Screenshots |
| B2 | Memory inspect/delete | Inspect the item, then delete it | Item disappears from search; audit records the operation | Screenshots |
| B3 | Cross-agent isolation | (Optional) open the app with a different agent DID | The previous agent's memory is not returned | Note only |
| C1 | Skill loaded on demand | Add a `SKILL.md` under the app-data `skills/user` directory; ask the model to use it; inspect the timeline | The Skill body appears in the tool result; unrelated turns do not include it | Screenshot |
| C2 | Skill change detection | Modify the `SKILL.md` after discovery; load again | `skill_changed` outcome; no stale body is trusted | Screenshot |
| D1 | Approval cancel | Set `SOMA_APPROVAL_MODE=prompt`; cancel the platform prompt on an L2 request | No dispatch; recoverable `cancelled`/`rejected` error; no grant issued | Screenshot + audit |
| D2 | Approval success | Approve the platform prompt | Request runs; audit shows approval and grant use | Screenshot + audit query |
| D3 | Locked device | Lock the screen, attempt an L2 request, unlock after the prompt elapses | The request fails closed; no dispatch | Note |
| E1 | Catalog fallback | Set `LANG` to a non-English locale before launch | UI shows English (fallback); no missing-key or raw-code text | Screenshot |
| E2 | Session delegation expiry | Approve once; wait past the TTL; request again | Prompt appears again | Note |

## Evidence to record on #36

- Platform and app version, approval mode, and provider used (no API key).
- Pass/fail for A1–E2 with screenshots or captured error codes.
- Any deviation with the exact stable error code and whether the input was preserved.
- Confirm the M1 policy/grant path is the one used (audit records exist for each L2 request).

## Out of scope for this run

- Production signed/notarized packaging (M2) and the M1 locally signed platform checks (#24).
- Windows Hello approval evidence (a Windows x64 machine is required).
- `SOMA_APPROVAL_MODE=auto` (development only).

## After the run

Update this file's evidence table in the PR that closes the remaining #36 rows, then update
`docs/m1-acceptance.md` platform rows together with #24's signed evidence.
