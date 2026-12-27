# Versioning and milestone tags

Maintained in English.

## Scheme

- **Package versions** (`Cargo.toml` workspace `version`, Tauri app version) follow SemVer and are
  bumped when an installable release is prepared. The workspace stays at `0.1.0` for the local
  macOS MVP; a production release bump is a separate post-MVP decision.
- **Milestone tags** mark the merged `main` state at a milestone boundary. They are annotated git
  tags named `v<major>.<minor>.<patch>`, where the minor number maps to the milestone:
  - `v0.1.0` — M1 security kernel complete (M1 complete; tag not yet created)
  - `v0.2.0` — M2 local conversation desktop shell complete (M2 complete; tag not yet created)
  - `v0.3.0` — M3 controlled tool calling and MCP complete (M3 complete; tag not yet created)
- **Pre-release tags** (`v0.3.0-alpha.N`) snapshot merged milestone work that is not yet at its exit
  criteria. They are immutable; further work uses the next alpha number.
- Tags are created on merged `main` only, after all required checks pass. They are never moved or
  reused.

## Current state

- `v0.3.0-alpha.1` — #37 controlled tool execution complete on `main`: Wasm runtime, registry,
  external executors, plugin-policy execution, effect/unknown-outcome handling, durable dispatch
  journal and recovery, output normalization, host-mediated HTTPS network tools.
  Since then, the local macOS M1/M2/M3 acceptance has been recorded. No milestone tag has been
  created yet; the published alpha tag remains `v0.3.0-alpha.1`.

## Changelog

Record each tag's content in [CHANGELOG.md](../CHANGELOG.md). Entries group changes by milestone and
link the closing issues/PRs. Do not rewrite a released section; correct it in a new entry.
