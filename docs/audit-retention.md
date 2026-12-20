# Local audit retention, removal, and export

This page records the M1 decisions for keeping the local audit log bounded, letting the user
remove it, and exporting a scoped copy. It implements issue
[#28](https://github.com/lamwimham/Soma/issues/28) and complements the
[audit log contract](audit-log.md). Remote anchoring, cloud export, and signed checkpoints stay
outside this decision.

## Retention policy

| Decision | Value and rationale |
| --- | --- |
| Default thresholds | 100,000 records or 90 days of age, whichever is reached first. |
| Automatic pruning | None. Partial deletion would break the hash chain and silently discard evidence. |
| Threshold behavior | The host reports the status and prompts the user to export and then erase. |
| Disk growth | Status reports record count, oldest timestamp, and estimated database plus WAL bytes. |

`AuditRetentionPolicy` is a value the host supplies; `retention_report` returns the current
status and whether a threshold is exceeded. It never writes or deletes records. A host that
ignores the report keeps a growing but valid log; a host that follows it asks the user whether
to export and erase.

## Removal

The only removal operation is a whole-chain erase. Deleting individual records, ranges, or
events would invalidate every later `previous_hash` link. `erase_all` runs one immediate
transaction that drops the append-only triggers, deletes all rows, and recreates the triggers
before committing. On failure the transaction rolls back and the previous chain remains
readable.

Consequences the user must see before confirming:

- Erasing removes the audit history of the whole local device, not only one Agent. M1 assumes a
  single local owner; M4 must revisit device and agent scoping before shared devices are claimed.
- Erased evidence cannot be verified or recovered. The new chain starts again at sequence 1
  with the genesis previous hash.
- Export first when the evidence may be needed. The export is the only surviving copy.

No Agent or plugin capability can erase audit records. The operation is a host/user action, not
a tool registration.

## Export format

`AuditExportDocument` is the versioned JSON document produced by `export_audit`:

| Field | Content |
| --- | --- |
| `schema_version` | `1`. |
| `agent_did` | The authorized Agent scope of the export. |
| `generated_at` | UTC time supplied by the host. |
| `records` | The Agent-scoped `AuditRecord` values in sequence order. |
| `chain` | `AuditCheckpoint` plus the full-chain `AuditVerification` observed at export time. |

The export contains only the structured event fields the audit contract permits. Prompts,
request or provider bodies, credentials, credential-bearing URLs or headers, and free-form tool
output cannot appear because the event types have no such fields. Records from other Agents are
filtered out by the Agent-scoped query.

The export is bounded by `MAX_EXPORT_RECORDS` (10,000). A larger request fails with
`export_too_large` instead of truncating silently or exhausting memory.

Export fails closed before producing a document when the local chain does not verify or a
storage read fails. It does not write a partial file; the host should write the serialized
document to a temporary file and rename it into place.

## What remains verifiable

- Locally, the chain keeps detecting modified, removed, inserted, reordered, or
  checkpoint-truncated records as described in the [audit log contract](audit-log.md).
- An exported document lets a recipient recompute each record hash and confirm that the content
  still matches the record and sequence it claims. It also records that the whole local chain
  verified and what its head was at export time.
- A forged export can be re-hashed consistently. Without an independent trusted copy of the
  checkpoint (stored by the user or another trusted device), a recipient cannot distinguish a
  fabricated document from a genuine one. Establishing that requires signed checkpoints and an
  external trust root, which are explicitly out of scope here.
- After a whole-chain erase, only exported copies remain. The local database no longer contains
  the erased records, so local verification covers only the new chain.

## Host operations

`retention_report`, `export_audit`, and `erase_audit` live in `agent-app` as host use cases over
the `AuditLifecycle` port. They are not model tools, plugin capabilities, or IPC surfaces that
an Agent can invoke. The desktop composition root (#36) decides when to show the prompt, where
to write the export file, and how to confirm the destructive erase.
