# Local audit log

This page records the M1 local audit contract: what an event contains, how records are
chained, what verification can establish, and how callers must behave when audit storage is
unavailable. Issue [#27](https://github.com/lamwimham/Soma/issues/27) implements the contracts
and the SQLite adapter. Retention, removal, and scoped export are recorded in
[Local audit retention, removal, and export](audit-retention.md)
([#28](https://github.com/lamwimham/Soma/issues/28)).

## Ownership

- `agent-core` owns the event vocabulary, the versioned record format, the append-only sink
  port, and the query/verification contracts. It holds no database code.
- `agent-infra` implements the durable SQLite log with an independent database file, WAL, full
  synchronous durability, append-only triggers, and local hash-chain verification.
- The application decides emission order. It writes the mandatory pre-execution record before
  any L2 or L3 side effect and treats a failed append as a denial. Grant and credential adapters
  keep their own stores; the audit database is never their transaction journal.

## Event model

Every event carries the ERD references and the exact context needed to correlate a decision
with its execution:

| Field | Content |
| --- | --- |
| `event_id` | Store-generated UUIDv7. |
| `recorded_at` | UTC time from the store's trusted clock. |
| `subject` | `owner` (`UserId`), `agent_did`, optional `device`, optional `task`. |
| `correlation` | Optional `request_id`, `attempt_id`, `execution_id`, `conversation_id`, `action_id`, and the action binding SHA-256. |
| `body` | A typed event variant. |

The stable body kinds are `policy_decision`, `approval_outcome`, `grant_issued`, `grant_used`,
`grant_revoked`, `device_revoked`, `credential_outcome`, `execution_outcome`, `policy_changed`,
`mcp_capability`, and `hook_outcome`. Reason and result codes use `AuditCode`: lowercase
letters, digits, `_` and `-`, at most 64 bytes. The vocabulary is closed and stored with each
record. `hook_outcome` records the hook point, handler kind (`command` or `http`), outcome, stable code,
and duration of a user or plugin hook run, plus the target endpoint for `http`; it never stores
the command, arguments, request or response bodies, output, or denial text.

Events never carry prompts, request or provider bodies, credential material, credential-bearing
URLs or headers, free-form tool output, or localized copy. Credential events store only an
opaque credential reference and an outcome. Action parameters stay in the prepared action; the
audit event keeps the binding digest instead.

## Record format

Each record is a versioned canonical value:

```text
record  = { version, seq, event, previous_hash, hash }
hash    = SHA-256("soma.audit.record.v1" || version || seq || event || previous_hash)
```

The hash input is the compact JSON encoding of a domain-separated object with the fields above
in this order. `previous_hash` is the previous record's `hash`, or 64 zeroes for the genesis
record. `seq` starts at 1 and increases by one per record. The SQLite adapter stores the event
JSON, the linkage columns used for scoped queries, and both hashes; it allocates the sequence
and reads the chain head inside the same immediate transaction as the insert.

The application path can append only. SQLite triggers reject `UPDATE` and `DELETE`. A process
with full local write access can drop those triggers; the chain and an external checkpoint are
what make such a rewrite detectable.

## Failure and emission rules

- `AuditSink::append` returns `Ok` only after the record is durably committed. Any error means
  the caller must not dispatch an L2 or L3 side effect. L1 queuing behavior remains a policy
  decision for a later task.
- Clock failure is a typed error and leaves the chain head unchanged.
- Storage failure rolls back the transaction, so a failed write cannot create a partial record
  or an invalid head.
- Reopening the database runs a full chain verification. A store that detects a broken chain
  refuses to open instead of appending after a suspicious head.
- Queries are always scoped to one `agent_did`. Request, execution, and action filters only
  narrow that scope; they cannot cross Agents.

## What verification establishes

`AuditStore::verify` walks the whole chain and compares each record's stored hash, link, and
sequence. It returns a typed integrity failure at the first problem:

| Detected | Evidence |
| --- | --- |
| Modified record content | Recomputed hash differs (`hash_mismatch`). |
| Removed record | Sequence gap (`sequence_gap`) or broken link (`broken_link`). |
| Inserted or reordered record | Sequence gap, broken link, or hash mismatch. |
| Truncated log | `truncated` when a trusted checkpoint has more records than the local chain. |
| Changed prefix | `checkpoint_head_mismatch` when the hash at the checkpoint's record count differs from the trusted value. |
| Undecodable record | `malformed`. |

Guarantees depend on where the checkpoint lives:

- **Without a checkpoint**, local verification detects accidental corruption and partial
  tampering. It cannot prove that a record was never written, and an attacker who controls the
  whole database can recompute a consistent fake chain.
- **With a checkpoint stored outside the audited database** (host configuration, a signed
  user export, or another device), verification also detects truncation or a rewritten prefix
  after the checkpoint. The checkpoint is only as trustworthy as its own storage and transfer.
- Verification does not establish who wrote a record, that the process was not compromised at
  write time, or remote non-repudiation. Those need signatures and remote anchoring, which are a
  separate trust boundary.

The trusted-clock and local-device limits are the same as the rest of M1: a fully compromised
host can lie at write time. Audit records make later tampering detectable, not impossible.

## Related

- [Desktop security decisions](desktop-security.md#decisions-and-follow-up)
- [Development roadmap](development-roadmap.md#m1-security-kernel-and-credential-boundary)
- [Audit retention, removal, and export](audit-retention.md) ([#28](https://github.com/lamwimham/Soma/issues/28))