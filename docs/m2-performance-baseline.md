# M2 headless agent loop performance baseline

## Purpose

Issue #35 acceptance criterion 4 asks for a measured local baseline of the headless Agent loop: local latency, peak memory, and storage I/O with a simulated provider. This document records one reproducible workload so later changes can be compared against the same shape. It is a local reference, not a CI gate, and it deliberately excludes network, real provider, MCP, and Wasm costs.

## Workload

`crates/infra/tests/headless_agent_loop.rs`, test `perf_baseline_reports_local_latency_memory_and_storage`:

1. Open the real `SqliteAgentStore` on a temporary database file.
2. Warm up with 20 text-only turns in one conversation ("seed turn N"), each with instructions.
3. Seed 5 agent-scoped memory items and 3 project Skills (`cooking`, `greeting`, `planning`).
4. Record SQLite `page_count` and `page_size`.
5. Run 10 timed turns in a second conversation. Every timed turn performs one `memory_search` tool round followed by a final text reply, using a deterministic in-process provider (`MemoryThenReplyProvider`); the second round receives `tools: []`-equivalent state only through normal model output, so all 20 provider calls are in-process and free of network variance.
6. Re-read `page_count`, the database file size, and the WAL file size; read peak RSS of the test process with `getrusage(RUSAGE_SELF)`.

Latency is measured around one whole `AgentLoop::run_turn` call: request admission, history read, context assembly, provider validation, authorization calls, `memory_search` over SQLite, two atomic commits per turn, and the final reply commit.

## Environment

| Item | Value |
| --- | --- |
| Host | macOS 15.5 (24F74), Apple M1 Pro |
| Rust | rustc 1.100.1 (stable toolchain used for local verification; MSRV is 1.89) |
| Profile | `cargo test` debug profile (unoptimized) |
| Storage | SQLite via `rusqlite` bundled, WAL journal, `synchronous=FULL` |
| Provider | In-process simulated provider; no network |
| Measured on | 2026-12-20 |

## Command

```sh
cd .worktrees/feat-34-model-tool-contract
export CARGO_TARGET_DIR=/Users/lianwenhua/indie/Agents/rust-harness/target
cargo test -p agent-infra --test headless_agent_loop perf_baseline -- --nocapture --test-threads=1
```

The test prints one JSON object; the numbers below are from one run of that command.

## Results

| Metric | Value |
| --- | --- |
| Timed turns | 10 |
| Simulated provider calls | 20 (two per turn) |
| Local latency p50 | 3.74 ms |
| Local latency p95 | 5.29 ms |
| SQLite page count delta | 7 pages |
| SQLite page size | 4096 bytes |
| WAL bytes after run | 2,443,192 bytes (~2.33 MiB) |
| Database file bytes | 4,096 bytes (4 KiB) |
| Peak RSS | 10,144 KiB (~9.9 MiB) |

Raw output:

```json
{"db_bytes":4096,"db_page_count_delta":7,"db_page_size":4096,"latency_ms":{"p50":3.7411250000000003,"p95":5.291666},"peak_rss_kib":10144,"provider_calls":20,"turns":10,"wal_bytes":2443192}
```

## Caveats

- The baseline measures the loop and local SQLite path only. Scripted provider latency, real model transport, credential lookup, and network are excluded on purpose.
- Each turn commits one tool step and one final reply (plus admission metadata), so storage growth is dominated by WAL pages. The WAL was not checkpointed before measuring; `db_bytes` is small while `wal_bytes` carries the uncheckpointed work. A production process checkpoints according to its own policy.
- Peak RSS is process-wide for the test binary, so it includes the test harness and the linked (but unused) adapter dependencies. It is comparable across runs of the same test, not an application footprint guarantee.
- Latency numbers are debug-profile, single-host, and should be treated as a reference for regressions rather than an absolute service target. Re-run the same command on the target host before comparing.
- The workload intentionally uses one conversation for the seed turns and a fresh conversation for the timed turns, keeping the measured history page small (20 messages) while still exercising history reads and the context governor.