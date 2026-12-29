use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, TransactionBehavior};

use agent_core::conversation::ConversationStoreError;

mod attempts;
mod conversation;
mod memory;
mod project;
mod question;

const APPLICATION_ID: u32 = u32::from_be_bytes(*b"SOMA");
const SCHEMA_VERSION: u32 = 6;

#[derive(Clone)]
pub struct SqliteAgentStore {
    connection: Arc<Mutex<Connection>>,
}

impl SqliteAgentStore {
    /// 会话和记忆共用本地数据库。授权数据库有独立的生命周期和版本。
    pub fn open(path: &Path) -> Result<Self, ConversationStoreError> {
        let mut connection = crate::sqlite::open_durable(path).map_err(conversation_unavailable)?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(conversation_unavailable)?;
        let application_id: u32 = tx
            .pragma_query_value(None, "application_id", |row| row.get(0))
            .map_err(conversation_unavailable)?;
        let version: u32 = tx
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(conversation_unavailable)?;
        match (application_id, version) {
            (0, 0) => {
                let empty: bool = tx
                    .query_row(
                        "SELECT NOT EXISTS (SELECT 1 FROM sqlite_schema)",
                        [],
                        |row| row.get(0),
                    )
                    .map_err(conversation_unavailable)?;
                if !empty {
                    return Err(ConversationStoreError::Unavailable);
                }
                tx.execute_batch(include_str!("schema.sql"))
                    .map_err(conversation_unavailable)?;
                tx.pragma_update(None, "application_id", APPLICATION_ID)
                    .map_err(conversation_unavailable)?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)
                    .map_err(conversation_unavailable)?;
            }
            (APPLICATION_ID, SCHEMA_VERSION) => (),
            // v1 -> v6: additive dispatch journal, compaction checkpoints, message blocks/timing, and projects.
            (APPLICATION_ID, 1) => {
                tx.execute_batch(include_str!("schema.v2.sql"))
                    .map_err(conversation_unavailable)?;
                tx.execute_batch(include_str!("schema.v3.sql"))
                    .map_err(conversation_unavailable)?;
                tx.execute_batch(include_str!("schema.v4.sql"))
                    .map_err(conversation_unavailable)?;
                tx.execute_batch(include_str!("schema.v5.sql"))
                    .map_err(conversation_unavailable)?;
                tx.execute_batch(include_str!("schema.v6.sql"))
                    .map_err(conversation_unavailable)?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)
                    .map_err(conversation_unavailable)?;
            }
            // v2 -> v6: additive compaction checkpoints, message blocks, timing, and projects.
            (APPLICATION_ID, 2) => {
                tx.execute_batch(include_str!("schema.v3.sql"))
                    .map_err(conversation_unavailable)?;
                tx.execute_batch(include_str!("schema.v4.sql"))
                    .map_err(conversation_unavailable)?;
                tx.execute_batch(include_str!("schema.v5.sql"))
                    .map_err(conversation_unavailable)?;
                tx.execute_batch(include_str!("schema.v6.sql"))
                    .map_err(conversation_unavailable)?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)
                    .map_err(conversation_unavailable)?;
            }
            // v3 -> v6: additive ordered message blocks, tool durations, and projects.
            (APPLICATION_ID, 3) => {
                tx.execute_batch(include_str!("schema.v4.sql"))
                    .map_err(conversation_unavailable)?;
                tx.execute_batch(include_str!("schema.v5.sql"))
                    .map_err(conversation_unavailable)?;
                tx.execute_batch(include_str!("schema.v6.sql"))
                    .map_err(conversation_unavailable)?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)
                    .map_err(conversation_unavailable)?;
            }
            // v4 -> v6: additive projects, Session assignment, and persistent user questions.
            (APPLICATION_ID, 4) => {
                tx.execute_batch(include_str!("schema.v5.sql"))
                    .map_err(conversation_unavailable)?;
                tx.execute_batch(include_str!("schema.v6.sql"))
                    .map_err(conversation_unavailable)?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)
                    .map_err(conversation_unavailable)?;
            }
            // v5 -> v6: additive persistent user questions.
            (APPLICATION_ID, 5) => {
                tx.execute_batch(include_str!("schema.v6.sql"))
                    .map_err(conversation_unavailable)?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)
                    .map_err(conversation_unavailable)?;
            }
            _ => return Err(ConversationStoreError::Unavailable),
        }
        tx.commit().map_err(conversation_unavailable)?;
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
        })
    }

    /// 同步版本：宿主在同步 open 阶段调用，不依赖异步运行时。
    pub fn recover_interrupted_blocking(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<usize, ConversationStoreError> {
        let ended_at = now.to_rfc3339();
        let connection = self
            .connection
            .lock()
            .map_err(|_| ConversationStoreError::Unavailable)?;
        connection
            .execute(
                "UPDATE executions SET state = 'interrupted', ended_at = ?1 WHERE state = 'running'",
                rusqlite::params![ended_at],
            )
            .map_err(|_| ConversationStoreError::Unavailable)
    }

    /// 宿主启动时调用：上一进程遗留的 running 执行标记为 interrupted，使重试与解决流程可达。
    pub async fn recover_interrupted(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<usize, ConversationStoreError> {
        let ended_at = now.to_rfc3339();
        self.run(
            || ConversationStoreError::Unavailable,
            move |connection| {
                connection
                    .execute(
                        "UPDATE executions SET state = 'interrupted', ended_at = ?1 \
                         WHERE state = 'running'",
                        rusqlite::params![ended_at],
                    )
                    .map_err(|_| ConversationStoreError::Unavailable)
            },
        )
        .await
    }

    async fn run<T, E>(
        &self,
        unavailable: fn() -> E,
        operation: impl FnOnce(&mut Connection) -> Result<T, E> + Send + 'static,
    ) -> Result<T, E>
    where
        T: Send + 'static,
        E: Send + 'static,
    {
        let connection = Arc::clone(&self.connection);
        tokio::task::spawn_blocking(move || {
            let mut connection = connection.lock().map_err(|_| unavailable())?;
            operation(&mut connection)
        })
        .await
        .map_err(|_| unavailable())?
    }
}

fn conversation_unavailable(_: impl std::fmt::Debug) -> ConversationStoreError {
    ConversationStoreError::Unavailable
}
