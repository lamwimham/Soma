# M1 acceptance matrix

This page records the M1 security-kernel acceptance evidence and the remaining gaps. It is the
working record for [#30](https://github.com/lamwimham/Soma/issues/30). The implementation issues
(#27, #28, #29) and their contract tests are complete. The desktop's OS-presence approval rows
were retired on 2026-12-27; the kernel challenge, grant, credential, and audit contracts remain.
macOS now has a local Developer ID-signed build with hardened runtime; notarization and Windows
signed-host evidence remain M2/acceptance work. **The M1 milestone is not complete until the
pending rows below have evidence.**

## Scope

- Entry points: `agent_host::DesktopHost` and its shared `authorize_action` path, the agent loop's
  `AgentAuthorizer` port, the credential boundary, the grant store, and the local audit log.
- External effects, model transports, and platform approval are fakes in the local suite; real
  provider, credential, and OS-backed verification evidence is called out separately.
- Since 2026-12-27, all desktop L2 actions — model sends, external tools, and MCP calls/reads —
  receive app-signed approval evidence automatically without an approval card, session choice,
  or OS presence check. The matrix below covers the kernel evidence contract; see
  [desktop approval experience](desktop-approval-ux.md) for the current desktop behavior.
- The matrix maps roadmap M1 deliverables and exit criteria to tests, documents, and CI runs.

## Implementation evidence

| # | Roadmap M1 deliverable | Evidence | Status |
| --- | --- | --- | --- |
| 1 | Action context, policy decision, approval challenge, and scoped grant contracts | `crates/core/src/security.rs`, `security/approval.rs`, `security/grants.rs`, `security/policy.rs`; `crates/core/tests/security_contract.rs`, `policy_contract.rs` | Implemented and test-verified |
| 2 | L1/L2/L3 decision table; deny unknown actions and policy errors by default | `LocalPolicy::evaluate`; `crates/core/tests/policy_contract.rs` (`scope_trust_and_revision_fail_closed`, `invalid_and_missing_policy_deny_without_a_revision`, `overlapping_rules_raise_risk_and_explicit_denial_takes_precedence`) | Implemented and test-verified |
| 3 | Grants bound to user, agent, device, task, artifact, action, resource, expiry, and use count; atomic consumption, revocation, replay protection | `crates/infra/tests/grant_store.rs` (`concurrent_connections_finalize_at_most_one_issue_and_one_consume`, `bounded_grants_allow_at_most_the_issued_number_of_consumptions`, `restart_preserves_grant_device_and_artifact_revocation`, `scope_expiry_clock_and_revision_deny_without_restoring_permission`, `storage_failure_rolls_back_and_a_successful_consume_cannot_be_retried`) | Implemented and test-verified |
| 4 | Credential vault port; secrets excluded from prompts, plugin payloads, logs, and sync data | `crates/core/src/credentials.rs`; `crates/infra/src/credentials.rs` inline tests; `crates/plugins/*` boundary | Implemented; platform vault adapter remains M2 |
| 5 | One authorization path for sensitive execution, including audit evidence before L2 side effects | `crates/host/src/lib.rs` (`authorize_action`); `crates/host/tests/desktop_host.rs`; `crates/core/tests/policy_contract.rs`, `crates/infra/tests/grant_store.rs`, `crates/infra/tests/audit_log.rs`; `crates/app/src/authorization.rs` (loop port) | Implemented: the host authorizes tools and model transport through one shared function, writes decision/approval/grant/execution-outcome audit for both, and treats the loop model check as a deliberate non-decision precheck. The unused app gateway was retired in the architecture review |
| 6 | Append-only local audit events with integrity checking and documented guarantees | `crates/core/src/audit.rs`; `crates/infra/src/audit.rs`; `crates/infra/tests/audit_log.rs`; [audit log contract](audit-log.md) | Implemented and test-verified |
| 7 | Audit retention, removal, and scoped export decisions and behavior | [audit retention decision](audit-retention.md); `crates/app/src/audit_maintenance.rs`; `crates/infra/tests/audit_lifecycle.rs` | Implemented and test-verified |
| 8 | Trusted approval flow for specific L2 actions; L3 requires the user to act on a trusted device | `authorize_action` approval step in `crates/host/src/lib.rs`; desktop `AutoApprover` with app-key signing; host approval tests | Contract complete; the desktop uses automatic app-signed evidence and no longer wires an OS presence adapter |

## Business acceptance scenarios

Run through the real application entry points (`DesktopHost` and the shared host authorization
path) with instrumented local stores and fake external effects.

| Scenario | Expected | Evidence test |
| --- | --- | --- |
| Normal scoped L1 action | One dispatch, policy and outcome audited, no grant | `allows_and_dispatches_an_l1_local_action_without_a_grant` |
| Approved L2 provider request | Exactly one dispatch, one grant issued and consumed, approval + grant + outcome audited | `executes_an_approved_l2_action_exactly_once_with_a_consumed_grant` |
| Denied action | Zero dispatch, zero grant, denied audit record | `denies_policy_denied_and_l3_actions_without_dispatch` |
| L3 user-operated action | Zero dispatch; the agent path cannot perform it | `denies_policy_denied_and_l3_actions_without_dispatch` |
| Unknown action | Zero dispatch | `denies_policy_denied_and_l3_actions_without_dispatch` |
| Declined approval | Zero dispatch, zero grant, rejected audit record | `maps_rejected_cancelled_and_unavailable_approvals` |
| Expired approval | Zero dispatch | `rejects_expired_approval_evidence` |
| Changed action or scope after authorization | Zero dispatch (`changed_scope`) | `rejects_changed_action_after_authorization` |
| Stale policy revision | Zero dispatch | `rejects_stale_policy_revisions_before_authorization` |
| Revoked grant | Zero dispatch | `maps_stale_revoked_expired_and_exhausted_grant_failures` |
| Missing or invalid evidence | Zero dispatch, zero grant | `requires_approval_evidence_before_any_grant_or_dispatch`, `rejects_invalid_evidence_before_any_grant_or_dispatch` |
| Audit failure before dispatch | Zero dispatch | `blocks_dispatch_when_mandatory_audit_fails` |
| Dispatch failure or unknown outcome | Recorded, no automatic retry | `records_dispatch_failure_and_unknown_outcome_without_retry` |
| Audit failure after dispatch | Marked as possibly dispatched for reconciliation | `reports_audit_failure_after_the_effect_was_dispatched` |

## Cross-boundary evidence

| Requirement | Evidence | Status |
| --- | --- | --- |
| Replay and concurrent use | `concurrent_connections_finalize_at_most_one_issue_and_one_consume`; `concurrent_writers_keep_one_contiguous_chain` in `crates/infra/tests/audit_log.rs` | Test-verified |
| Changed action binding, artifact, or outbound target | `rejects_changed_action_after_authorization`; `scope_expiry_clock_and_revision_deny_without_restoring_permission`; `wasm_needs_matching_artifact_policy_and_manifest_capability`; `mcp_approval_is_scoped_to_the_configured_endpoint_and_tool` | Test-verified |
| Audit failure before dispatch | `blocks_dispatch_when_mandatory_audit_fails` | Test-verified |
| Secrets absent from prompts, plugin data, logs, and audit | `crates/infra/src/credentials.rs` boundary tests; `crates/infra/tests/audit_log.rs` (`records_and_errors_exclude_sensitive_payloads`); `crates/infra/tests/audit_lifecycle.rs` export assertions | Test-verified locally |
| Tamper and truncation detection | `detects_modified_removed_inserted_and_reordered_records`, `detects_truncation_against_a_trusted_checkpoint` | Test-verified |
| Retention and export lifecycle | `crates/infra/tests/audit_lifecycle.rs`; [audit retention decision](audit-retention.md) | Test-verified |
| Call-site review | [Agent application contracts](../crates/app/README.md#call-site-review) | Recorded |

## Platform evidence

| Platform | Host | Status |
| --- | --- | --- |
| macOS 14+ Apple silicon | Developer ID-signed macOS host (hardened runtime; notarization pending) | Approval evidence pending #24 |
| macOS 14+ Apple silicon | Production-signed and notarized host (M2 packaging) | Pending #36 |
| Windows 11 x64 | Locally signed M1 harness (local test certificate) | Pending #24/#113 |
| Windows 11 x64 | Production-signed host (M2 packaging) | Pending #36/#113 |
| Windows 11 x64 | Signed desktop host | Pending #24 |

The [desktop approval decision](desktop-approval-decision.md) records the selected mechanism,
signing prerequisites, and the planned local-then-signed verification order.

## Evidence that stays open

- The desktop composition root's remaining provider and credential-vault evidence (#36). Desktop
  automatic approval evidence is covered by the Tauri approval tests; OS-backed user verification
  and interactive cancellation is no longer a desktop surface.
- Localized security prompts and tool results that preserve structured action details (M3).
- Wasm/MCP external effects through the same gateway (M3).

## Reproduction

```sh
cargo fmt --all -- --check
cargo check --workspace --locked
cargo clippy --workspace --locked -- -D warnings
cargo test --workspace --locked
```

The GitHub Actions `Rust workspace` workflow runs the same checks as `Rust stable` and checks the
declared minimum toolchain as `Rust minimum` on every pull request. M1 implementation PRs
[#52](https://github.com/lamwimham/Soma/pull/52), [#53](https://github.com/lamwimham/Soma/pull/53),
[#54](https://github.com/lamwimham/Soma/pull/54), [#55](https://github.com/lamwimham/Soma/pull/55),
[#56](https://github.com/lamwimham/Soma/pull/56), [#57](https://github.com/lamwimham/Soma/pull/57),
and [#58](https://github.com/lamwimham/Soma/pull/58) all passed both checks before merge.

## Completion rule

M1 can be marked complete only after the remaining rows in this matrix have evidence. Desktop
interactive approval was removed on 2026-12-27, so OS user-verification rows are no longer part
of that requirement.

M3 acceptance tracking and current gaps are recorded in [M3 acceptance](m3-acceptance.md).
