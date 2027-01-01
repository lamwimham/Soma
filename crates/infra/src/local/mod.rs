use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, TransactionBehavior};

use agent_core::conversation::ConversationStoreError;

mod attempts;
mod conversation;
mod episodic;
mod memory;
mod memory_maintenance;
mod memory_sync;
mod project;
mod question;
mod question_batch;
pub use agent_core::recall::{
    SessionEntry, SessionHitKind, SessionRecallStore, SessionSearchHit, SessionSearchQuery,
    MAX_SESSION_QUERY_BYTES, MAX_SESSION_SEARCH_LIMIT,
};
mod trip;

const APPLICATION_ID: u32 = u32::from_be_bytes(*b"SOMA");
const SCHEMA_VERSION: u32 = 15;
const READER_CONNECTIONS: usize = 4;

struct ReaderPool {
    connections: Vec<Mutex<Connection>>,
    next: AtomicUsize,
}

impl ReaderPool {
    fn open(path: &Path) -> Result<Self, ConversationStoreError> {
        let mut connections = Vec::with_capacity(READER_CONNECTIONS);
        for _ in 0..READER_CONNECTIONS {
            let connection = crate::sqlite::open_reader(path).map_err(conversation_unavailable)?;
            connections.push(Mutex::new(connection));
        }
        Ok(Self {
            connections,
            next: AtomicUsize::new(0),
        })
    }

    fn next_index(&self) -> usize {
        self.next.fetch_add(1, Ordering::Relaxed) % self.connections.len()
    }
}

#[derive(Clone)]
pub struct SqliteAgentStore {
    /// 唯一写连接：迁移与全部写入都在这把锁内串行。
    connection: Arc<Mutex<Connection>>,
    /// WAL 读连接池：只读操作分散到独立连接，不被写锁阻塞。
    readers: Arc<ReaderPool>,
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
            (APPLICATION_ID, version @ 1..SCHEMA_VERSION) => {
                // 每个迁移对应其起始版本，全部成功后才推进版本号。
                let migrations = [
                    include_str!("schema.v2.sql"),
                    include_str!("schema.v3.sql"),
                    include_str!("schema.v4.sql"),
                    include_str!("schema.v5.sql"),
                    include_str!("schema.v6.sql"),
                    include_str!("schema.v7.sql"),
                    include_str!("schema.v8.sql"),
                    include_str!("schema.v9.sql"),
                    include_str!("schema.v10.sql"),
                    include_str!("schema.v11.sql"),
                    include_str!("schema.v12.sql"),
                    include_str!("schema.v13.sql"),
                    include_str!("schema.v14.sql"),
                    include_str!("schema.v15.sql"),
                ];
                for (offset, migration) in migrations[version as usize - 1..].iter().enumerate() {
                    // v14 需要给旧库 memory_items 增加虚生成列；SQLite 不支持 ADD COLUMN IF NOT EXISTS，
                    // 因此由版本迁移循环先检查列是否存在，保证旧库升级与迁移重放测试都幂等。
                    if version as usize + offset + 1 == 14 {
                        let has_column: bool = tx
                            .query_row(
                                "SELECT EXISTS(
                                     SELECT 1 FROM pragma_table_xinfo('memory_items')
                                     WHERE name = 'sync_eligible'
                                 )",
                                [],
                                |row| row.get(0),
                            )
                            .map_err(conversation_unavailable)?;
                        if !has_column {
                            tx.execute_batch(include_str!("schema.v14.column.sql"))
                                .map_err(conversation_unavailable)?;
                        }
                    }
                    tx.execute_batch(migration)
                        .map_err(conversation_unavailable)?;
                }
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)
                    .map_err(conversation_unavailable)?;
            }
            _ => return Err(ConversationStoreError::Unavailable),
        }
        tx.commit().map_err(conversation_unavailable)?;
        let readers = ReaderPool::open(path)?;
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
            readers: Arc::new(readers),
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

    async fn read<T, E>(
        &self,
        unavailable: fn() -> E,
        operation: impl FnOnce(&mut Connection) -> Result<T, E> + Send + 'static,
    ) -> Result<T, E>
    where
        T: Send + 'static,
        E: Send + 'static,
    {
        let readers = Arc::clone(&self.readers);
        tokio::task::spawn_blocking(move || {
            let mut connection = readers.connections[readers.next_index()]
                .lock()
                .map_err(|_| unavailable())?;
            operation(&mut connection)
        })
        .await
        .map_err(|_| unavailable())?
    }

    /// 同步只读入口（宿主启动阶段的阻塞读取）；使用读连接，不占用写锁。
    fn read_blocking<T, E>(
        &self,
        unavailable: fn() -> E,
        operation: impl FnOnce(&Connection) -> Result<T, E>,
    ) -> Result<T, E> {
        let connection = self.readers.connections[self.readers.next_index()]
            .lock()
            .map_err(|_| unavailable())?;
        operation(&connection)
    }
}

fn conversation_unavailable(_: impl std::fmt::Debug) -> ConversationStoreError {
    ConversationStoreError::Unavailable
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::mpsc;
    use std::time::Duration;

    use agent_core::identity::AgentDid;
    use agent_core::project::ProjectStore;

    use super::*;

    struct TempDb(PathBuf);

    impl TempDb {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "soma-local-pool-{label}-{}.sqlite",
                uuid::Uuid::new_v4()
            ));
            Self(path)
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", self.0.display()));
            }
        }
    }

    #[tokio::test]
    async fn reads_use_wal_readers_while_writer_mutex_is_held() {
        let db = TempDb::new("bypass");
        let store = SqliteAgentStore::open(&db.0).unwrap();
        let did = AgentDid::try_from("did:web:agent.example".to_owned()).unwrap();
        let (locked_tx, locked_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let writer_store = store.clone();
        let writer_guard = std::thread::spawn(move || {
            let _guard = writer_store.connection.lock().unwrap();
            locked_tx.send(()).unwrap();
            let _ = release_rx.recv();
        });
        locked_rx.recv().unwrap();

        let projects = tokio::time::timeout(Duration::from_secs(2), store.list_projects(&did))
            .await
            .expect("read must not wait for the writer mutex")
            .unwrap();
        assert!(projects.is_empty());

        release_tx.send(()).unwrap();
        writer_guard.join().unwrap();
    }

    #[test]
    fn reader_connections_are_pooled_and_reject_writes() {
        let db = TempDb::new("readonly");
        let store = SqliteAgentStore::open(&db.0).unwrap();
        assert_eq!(store.readers.connections.len(), READER_CONNECTIONS);
        let guard = store.readers.connections[0].lock().unwrap();
        let query_only: i64 = guard
            .query_row("PRAGMA query_only", [], |row| row.get(0))
            .unwrap();
        assert_eq!(query_only, 1);
        assert!(guard
            .execute_batch("CREATE TABLE should_not_exist (id INTEGER)")
            .is_err());
    }

    #[tokio::test]
    async fn writes_still_succeed_alongside_pooled_readers() {
        let db = TempDb::new("read-write");
        let store = SqliteAgentStore::open(&db.0).unwrap();
        let did = AgentDid::try_from("did:web:agent.example".to_owned()).unwrap();
        let now = chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let project = agent_core::project::Project::new(
            did.clone(),
            "Pooled readers",
            Some("Pooled readers summary"),
            Vec::new(),
            None,
            agent_core::project::ProjectStatus::Active,
            now,
        )
        .unwrap();
        store.create_project(project.clone()).await.unwrap();
        assert_eq!(
            store.get_project(&did, project.project_id).await.unwrap(),
            project
        );
        assert_eq!(store.list_projects(&did).await.unwrap(), vec![project]);
    }
}
