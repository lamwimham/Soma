use std::num::NonZeroU64;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use agent_core::identity::DeviceId;
use agent_core::security::grants::{GrantAccess, GrantError, GrantId, GrantIssuance, GrantStore};
use agent_core::security::{ActionFacts, ActionPlugin};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use uuid::Uuid;

pub struct SqliteGrantStore<C> {
    connection: Mutex<Connection>,
    clock: C,
}

impl<C> SqliteGrantStore<C>
where
    C: Fn() -> Option<DateTime<Utc>> + Send + Sync,
{
    /// 使用专用数据库。授权状态、消费记录和撤销标记在同一写事务内校验。
    pub fn open(path: &Path, clock: C) -> Result<Self, GrantError> {
        let mut connection = Connection::open(path).map_err(storage_unavailable)?;
        connection
            .pragma_update(None, "foreign_keys", "ON")
            .map_err(storage_unavailable)?;
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(storage_unavailable)?;
        let journal: String = connection
            .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
            .map_err(storage_unavailable)?;
        if journal != "wal" {
            return Err(GrantError::StorageUnavailable);
        }
        connection
            .pragma_update(None, "synchronous", "FULL")
            .map_err(storage_unavailable)?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_unavailable)?;
        let version: u32 = tx
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(storage_unavailable)?;
        match version {
            0 => tx
                .execute_batch(include_str!("grants.sql"))
                .map_err(storage_unavailable)?,
            1 => (),
            _ => return Err(GrantError::StorageUnavailable),
        }
        tx.commit().map_err(storage_unavailable)?;
        Ok(Self {
            connection: Mutex::new(connection),
            clock,
        })
    }

    fn transaction<T>(
        &self,
        operation: impl FnOnce(&Transaction<'_>) -> Result<T, GrantError>,
    ) -> Result<T, GrantError> {
        let mut connection = self.connection.lock().map_err(storage_unavailable)?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_unavailable)?;
        let result = operation(&tx);
        // 业务拒绝也提交已观察的时间上界。存储错误一律回滚并拒绝执行。
        if !matches!(result, Err(GrantError::StorageUnavailable)) {
            tx.commit().map_err(storage_unavailable)?;
        }
        result
    }

    fn time_and_scope(&self, tx: &Transaction<'_>, facts: &ActionFacts) -> Result<i64, GrantError> {
        let now = (self.clock)()
            .ok_or(GrantError::ClockUnavailable)?
            .timestamp_micros();
        let (stored_revision, last_seen): (Option<String>, Option<i64>) = tx
            .query_row(
                "SELECT policy_revision, last_seen_micros FROM grant_state WHERE singleton = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(storage_unavailable)?;
        if last_seen.is_some_and(|previous| now < previous) {
            return Err(GrantError::ClockUnavailable);
        }
        if Some(now) != last_seen {
            tx.execute(
                "UPDATE grant_state SET last_seen_micros = ? WHERE singleton = 1",
                [now],
            )
            .map_err(storage_unavailable)?;
        }
        if stored_revision.as_deref() != Some(&revision_key(facts.policy_revision)) {
            return Err(GrantError::StalePolicy);
        }

        let plugin = facts.target.plugin.as_ref();
        let revoked: bool = tx
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM revoked_grant_devices WHERE device_id = ?1)
                     OR EXISTS (SELECT 1 FROM revoked_grant_artifacts
                                WHERE plugin_id = ?2 AND artifact_sha256 = ?3)",
                params![
                    Uuid::from(facts.context.device).to_string(),
                    plugin.map(ActionPlugin::identity),
                    plugin.map(ActionPlugin::artifact_sha256),
                ],
                |row| row.get(0),
            )
            .map_err(storage_unavailable)?;
        if revoked {
            return Err(GrantError::Revoked);
        }
        Ok(now)
    }
}

impl<C> GrantStore for SqliteGrantStore<C>
where
    C: Fn() -> Option<DateTime<Utc>> + Send + Sync,
{
    fn activate_policy(&self, revision: NonZeroU64) -> Result<(), GrantError> {
        self.transaction(|tx| {
            let revised = tx
                .execute(
                    "UPDATE grant_state SET policy_revision = ?1
                     WHERE singleton = 1 AND (policy_revision IS NULL OR policy_revision <= ?1)",
                    [revision_key(revision)],
                )
                .map_err(storage_unavailable)?;
            if revised != 1 {
                return Err(GrantError::StalePolicy);
            }
            Ok(())
        })
    }

    fn issue(&self, issuance: &GrantIssuance<'_>) -> Result<GrantId, GrantError> {
        let action = issuance.access().action();
        let facts = action.facts();
        let binding = action.binding();
        self.transaction(|tx| {
            let now = self.time_and_scope(tx, facts)?;
            if now < issuance.verified_at().timestamp_micros() {
                return Err(GrantError::ClockUnavailable);
            }
            let expiry = issuance.expires_at().timestamp_micros();
            if now >= expiry {
                return Err(GrantError::Expired);
            }
            let id = Uuid::new_v4();
            let plugin = facts.target.plugin.as_ref();
            let inserted = tx
                .execute(
                    "INSERT INTO permission_grants (
                    grant_id, approval_nonce, evidence_id, policy_revision, binding_version,
                    binding_sha256, owner_id, agent_did, device_id, task_id, request_id,
                    attempt_id, action_id, resource_ref, plugin_id, artifact_sha256,
                    expires_at_micros, remaining_uses, max_uses
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                ON CONFLICT DO NOTHING",
                    params![
                        id.to_string(),
                        issuance.nonce().to_string(),
                        issuance.evidence_id().to_string(),
                        revision_key(facts.policy_revision),
                        binding.version(),
                        binding.sha256(),
                        Uuid::from(facts.context.owner).to_string(),
                        facts.context.agent_did.as_str(),
                        Uuid::from(facts.context.device).to_string(),
                        Uuid::from(facts.context.task).to_string(),
                        facts.context.request_id.to_string(),
                        facts.context.attempt_id.to_string(),
                        facts.action_id.as_str(),
                        facts.target.resource.reference(),
                        plugin.map(ActionPlugin::identity),
                        plugin.map(ActionPlugin::artifact_sha256),
                        expiry,
                        issuance.max_uses(),
                        issuance.max_uses(),
                    ],
                )
                .map_err(storage_unavailable)?;
            if inserted != 1 {
                return Err(GrantError::AlreadyIssued);
            }
            Ok(id.into())
        })
    }

    fn consume(&self, grant: GrantId, access: &GrantAccess<'_>) -> Result<(), GrantError> {
        let action = access.action();
        let facts = action.facts();
        let binding = action.binding();
        self.transaction(|tx| {
            let now = self.time_and_scope(tx, facts)?;
            let id = Uuid::from(grant).to_string();
            let state = tx.query_row(
                "SELECT binding_version, binding_sha256, expires_at_micros, remaining_uses, max_uses, revoked
                 FROM permission_grants WHERE grant_id = ?1",
                [&id],
                |row| {
                    Ok(GrantState {
                        binding_version: row.get(0)?,
                        binding_sha256: row.get(1)?,
                        expires_at_micros: row.get(2)?,
                        remaining_uses: row.get(3)?,
                        max_uses: row.get(4)?,
                        revoked: row.get(5)?,
                    })
                },
            ).optional().map_err(storage_unavailable)?.ok_or(GrantError::GrantNotFound)?;
            if state.binding_version != binding.version()
                || state.binding_sha256 != binding.sha256()
            {
                return Err(GrantError::ScopeMismatch);
            }
            if state.revoked {
                return Err(GrantError::Revoked);
            }
            if now >= state.expires_at_micros {
                return Err(GrantError::Expired);
            }
            if state.remaining_uses == 0 {
                return Err(GrantError::Exhausted);
            }
            let updated = tx
                .execute(
                    "UPDATE permission_grants
                 SET remaining_uses = remaining_uses - 1,
                     consumed_attempt_id = CASE WHEN remaining_uses = 1 THEN ?2 ELSE NULL END,
                     consumed_at_micros = CASE WHEN remaining_uses = 1 THEN ?3 ELSE NULL END
                 WHERE grant_id = ?1 AND remaining_uses > 0",
                    params![id, facts.context.attempt_id.to_string(), now],
                )
                .map_err(storage_unavailable)?;
            if updated != 1 {
                return Err(GrantError::StorageUnavailable);
            }
            tx.execute(
                "INSERT INTO grant_consumptions (grant_id, use_number, attempt_id, consumed_at_micros)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    id,
                    state.max_uses - state.remaining_uses + 1,
                    facts.context.attempt_id.to_string(),
                    now,
                ],
            ).map_err(storage_unavailable)?;
            Ok(())
        })
    }

    fn revoke_grant(&self, grant: GrantId) -> Result<(), GrantError> {
        self.transaction(|tx| {
            let rows = tx
                .execute(
                    "UPDATE permission_grants SET revoked = 1 WHERE grant_id = ?",
                    [Uuid::from(grant).to_string()],
                )
                .map_err(storage_unavailable)?;
            if rows != 1 {
                return Err(GrantError::GrantNotFound);
            }
            Ok(())
        })
    }

    fn revoke_device(&self, device: DeviceId) -> Result<(), GrantError> {
        self.transaction(|tx| {
            tx.execute(
                "INSERT INTO revoked_grant_devices VALUES (?) ON CONFLICT DO NOTHING",
                [Uuid::from(device).to_string()],
            )
            .map_err(storage_unavailable)?;
            Ok(())
        })
    }

    fn revoke_artifact(&self, artifact: &ActionPlugin) -> Result<(), GrantError> {
        self.transaction(|tx| {
            tx.execute(
                "INSERT INTO revoked_grant_artifacts VALUES (?, ?) ON CONFLICT DO NOTHING",
                params![artifact.identity(), artifact.artifact_sha256()],
            )
            .map_err(storage_unavailable)?;
            Ok(())
        })
    }
}

struct GrantState {
    binding_version: u8,
    binding_sha256: String,
    expires_at_micros: i64,
    remaining_uses: u8,
    max_uses: u8,
    revoked: bool,
}

fn revision_key(revision: NonZeroU64) -> String {
    // 定长十六进制保留 u64 的全部取值和顺序，避免 SQLite 有符号整数溢出。
    format!("{:016x}", revision.get())
}

fn storage_unavailable<T>(_: T) -> GrantError {
    GrantError::StorageUnavailable
}
