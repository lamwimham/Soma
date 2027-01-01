use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use agent_app::memory::{MemoryDraft, MemoryService};
use agent_app::memory_sync::MemorySyncService;
use agent_core::identity::AgentDid;
use agent_core::memory::{
    memory_sync_eligible, MemoryItem, MemoryKind, MemoryProvenance, MemoryScopeKind,
    MemorySensitivity, MemoryStatus, MemoryStore, MemorySyncBatch, MemorySyncCipher,
    MemorySyncEnvelope, MemorySyncError, MemorySyncStore, MemorySyncTransport,
};
use agent_infra::local::SqliteAgentStore;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rusqlite::Connection;
use uuid::Uuid;

struct Database(PathBuf);

impl Database {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("soma-sync-test-{}", Uuid::now_v7()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> PathBuf {
        self.0.join("agent.db")
    }

    fn open(&self) -> SqliteAgentStore {
        SqliteAgentStore::open(&self.path()).unwrap()
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn t0() -> DateTime<Utc> {
    // 早于墓碑触发器写入的当前时间，保证本地删除在与旧编辑冲突时胜出。
    DateTime::from_timestamp(1_768_435_200, 0).unwrap()
}

fn did(value: &str) -> AgentDid {
    AgentDid::try_from(value.to_owned()).unwrap()
}

/// 测试用信封加密：非产品加密算法，仅验证中继只接触密文且设备密钥缺失时失败关闭。
struct FakeCipher {
    key: u8,
    allowed: Mutex<HashSet<String>>,
    encrypt_calls: AtomicUsize,
}

impl FakeCipher {
    fn new(devices: &[&str]) -> Self {
        Self {
            key: 0x5a,
            allowed: Mutex::new(devices.iter().map(|value| (*value).to_owned()).collect()),
            encrypt_calls: AtomicUsize::new(0),
        }
    }

    fn revoke(&self, device: &str) {
        self.allowed.lock().unwrap().remove(device);
    }

    fn crypt(&self, device: &str, input: &[u8]) -> Result<Vec<u8>, MemorySyncError> {
        if !self.allowed.lock().unwrap().contains(device) {
            return Err(MemorySyncError::DeviceRevoked);
        }
        let mask = self.key ^ (device.len() as u8);
        Ok(input.iter().map(|byte| byte ^ mask).collect())
    }
}

impl MemorySyncCipher for FakeCipher {
    fn encrypt(
        &self,
        _agent_did: &AgentDid,
        device_id: &str,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, MemorySyncError> {
        self.encrypt_calls.fetch_add(1, Ordering::SeqCst);
        let mut output = b"SME1".to_vec();
        output.extend(self.crypt(device_id, plaintext)?);
        Ok(output)
    }

    fn decrypt(
        &self,
        _agent_did: &AgentDid,
        device_id: &str,
        ciphertext: &[u8],
    ) -> Result<Vec<u8>, MemorySyncError> {
        if !ciphertext.starts_with(b"SME1") {
            return Err(MemorySyncError::InvalidPayload);
        }
        self.crypt(device_id, &ciphertext[4..])
    }
}

#[derive(Default)]
struct RelayInner {
    envelopes: Vec<(u64, MemorySyncEnvelope)>,
    cursor: u64,
    revoked: HashSet<String>,
    replay_all: bool,
    duplicate_next: bool,
}

#[derive(Default)]
struct FakeRelay {
    inner: Mutex<RelayInner>,
}

impl FakeRelay {
    fn revoke(&self, device: &str) {
        self.inner.lock().unwrap().revoked.insert(device.to_owned());
    }

    fn set_replay_all(&self, replay: bool) {
        self.inner.lock().unwrap().replay_all = replay;
    }

    fn set_duplicate_next(&self, duplicate: bool) {
        self.inner.lock().unwrap().duplicate_next = duplicate;
    }

    fn remove_envelope(&self, envelope_id: Uuid) {
        self.inner
            .lock()
            .unwrap()
            .envelopes
            .retain(|(_, envelope)| envelope.envelope_id != envelope_id);
    }

    fn stored_envelopes(&self) -> Vec<MemorySyncEnvelope> {
        self.inner
            .lock()
            .unwrap()
            .envelopes
            .iter()
            .map(|(_, envelope)| envelope.clone())
            .collect()
    }
}

#[async_trait]
impl MemorySyncTransport for FakeRelay {
    async fn push(
        &self,
        agent_did: &AgentDid,
        device_id: &str,
        envelopes: &[MemorySyncEnvelope],
    ) -> Result<(), MemorySyncError> {
        let mut inner = self.inner.lock().unwrap();
        if inner.revoked.contains(device_id) {
            return Err(MemorySyncError::DeviceRevoked);
        }
        for envelope in envelopes {
            if envelope.agent_did != *agent_did || envelope.origin_device_id != device_id {
                return Err(MemorySyncError::InvalidPayload);
            }
            inner.cursor += 1;
            let cursor = inner.cursor;
            inner.envelopes.push((cursor, envelope.clone()));
        }
        Ok(())
    }

    async fn pull(
        &self,
        agent_did: &AgentDid,
        device_id: &str,
        after_cursor: u64,
    ) -> Result<MemorySyncBatch, MemorySyncError> {
        let mut inner = self.inner.lock().unwrap();
        if inner.revoked.contains(device_id) {
            return Err(MemorySyncError::DeviceRevoked);
        }
        let mut envelopes: Vec<MemorySyncEnvelope> = inner
            .envelopes
            .iter()
            .filter(|(cursor, envelope)| {
                envelope.agent_did == *agent_did && (inner.replay_all || *cursor > after_cursor)
            })
            .map(|(_, envelope)| envelope.clone())
            .collect();
        if inner.duplicate_next {
            let duplicates = envelopes.clone();
            envelopes.extend(duplicates);
            inner.duplicate_next = false;
        }
        Ok(MemorySyncBatch {
            cursor: inner.cursor,
            envelopes,
        })
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

async fn revision_item(
    store: &SqliteAgentStore,
    _agent: &AgentDid,
    item: &MemoryItem,
    content: &str,
    updated_at: DateTime<Utc>,
) {
    let mut next = item.clone();
    next.content = content.to_owned();
    next.updated_at = updated_at;
    next.revision = next.revision.saturating_add(1);
    store.upsert(next).await.unwrap();
}

#[tokio::test]
async fn offline_replicas_converge_with_selective_sync_tombstones_and_no_resurrection() {
    let db_a = Database::new();
    let db_b = Database::new();
    let store_a = db_a.open();
    let store_b = db_b.open();
    let agent = did("did:example:trip-agent");
    let relay = FakeRelay::default();
    let cipher = FakeCipher::new(&["device-a", "device-b"]);
    let sync_a = MemorySyncService::new(&store_a, &cipher, &relay, "device-a");
    let sync_b = MemorySyncService::new(&store_b, &cipher, &relay, "device-b");
    let mem_a = MemoryService::new(&store_a);
    let mem_b = MemoryService::new(&store_b);

    let shared = mem_a
        .capture(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Preference,
                "Window seat on trains".to_owned(),
                MemoryProvenance::UserAuthored,
                t0(),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    let candidate = mem_a
        .propose(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Note,
                "Candidate never syncs".to_owned(),
                MemoryProvenance::AgentInferred,
                t0(),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    let secret = mem_a
        .capture(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Note,
                "Door code 4821".to_owned(),
                MemoryProvenance::UserAuthored,
                t0(),
            )
            .with_scope(MemoryScopeKind::Global, None)
            .with_sensitivity(MemorySensitivity::SecretRef)
            .with_source_ref(Some("vault:entry-1".to_owned())),
        )
        .await
        .unwrap();
    let session = mem_a
        .capture(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Note,
                "Transient session scratchpad".to_owned(),
                MemoryProvenance::UserAuthored,
                t0(),
            )
            .with_scope(MemoryScopeKind::Session, Some("conversation-1".to_owned()))
            .with_source_ref(None),
        )
        .await
        .unwrap();

    let report_a = sync_a.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((report_a.enqueued, report_a.pushed), (1, 1));
    let report_b = sync_b.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((report_b.pulled, report_b.applied), (1, 1));
    assert_eq!(
        store_b.get(&agent, shared.memory_id).await.unwrap().content,
        "Window seat on trains"
    );
    for item_id in [candidate.memory_id, secret.memory_id, session.memory_id] {
        assert!(matches!(
            store_b.get(&agent, item_id).await,
            Err(agent_core::memory::MemoryStoreError::NotFound)
        ));
    }

    // 本地使用统计更新不应产生同步变更。
    let used = mem_a
        .get_active(
            &agent,
            shared.memory_id,
            t0() + chrono::TimeDelta::seconds(1),
        )
        .await
        .unwrap();
    assert_eq!(used.use_count, 1);
    let noop = sync_a.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((noop.enqueued, noop.pushed), (0, 0));

    // 离线并发编辑同一记忆，并各自新增记忆。
    let item_on_a = store_a.get(&agent, shared.memory_id).await.unwrap();
    revision_item(
        &store_a,
        &agent,
        &item_on_a,
        "Aisle seat on trains",
        t0() + chrono::TimeDelta::seconds(10),
    )
    .await;
    let item_on_b = store_b.get(&agent, shared.memory_id).await.unwrap();
    revision_item(
        &store_b,
        &agent,
        &item_on_b,
        "Window seat on trains, front car",
        t0() + chrono::TimeDelta::seconds(20),
    )
    .await;
    let extra_a = mem_a
        .capture(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Fact,
                "Passport expires in June".to_owned(),
                MemoryProvenance::UserAuthored,
                t0() + chrono::TimeDelta::seconds(11),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    let extra_b = mem_b
        .capture(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Preference,
                "Loves matcha".to_owned(),
                MemoryProvenance::UserAuthored,
                t0() + chrono::TimeDelta::seconds(21),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();

    let report_a = sync_a.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((report_a.enqueued, report_a.pushed), (2, 2));
    let report_b = sync_b.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((report_b.enqueued, report_b.pushed), (2, 2));
    assert_eq!((report_b.applied, report_b.skipped), (1, 3));
    assert_eq!(
        store_b.get(&agent, shared.memory_id).await.unwrap().content,
        "Window seat on trains, front car"
    );
    assert_eq!(
        store_b
            .get(&agent, extra_a.memory_id)
            .await
            .unwrap()
            .content,
        "Passport expires in June"
    );
    let report_a = sync_a.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((report_a.applied, report_a.skipped), (2, 0));
    for store in [&store_a, &store_b] {
        assert_eq!(
            store.get(&agent, shared.memory_id).await.unwrap().content,
            "Window seat on trains, front car"
        );
        assert_eq!(
            store.get(&agent, extra_a.memory_id).await.unwrap().content,
            "Passport expires in June"
        );
        assert_eq!(
            store.get(&agent, extra_b.memory_id).await.unwrap().content,
            "Loves matcha"
        );
    }

    // 中继只保存不透明密文，不包含记忆正文。
    assert!(cipher.encrypt_calls.load(Ordering::SeqCst) >= 5);
    let stored = relay.stored_envelopes();
    assert!(!stored.is_empty());
    for envelope in &stored {
        for plaintext in [
            "Window seat on trains",
            "Aisle seat on trains",
            "Passport expires in June",
            "Loves matcha",
        ] {
            assert!(!contains_bytes(&envelope.ciphertext, plaintext.as_bytes()));
        }
    }

    // 删除产生墓碑并收敛，旧文档重放不会复活条目。
    mem_b.delete(&agent, shared.memory_id).await.unwrap();
    let report_b = sync_b.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((report_b.enqueued, report_b.pushed), (1, 1));
    let report_a = sync_a.sync_once(&agent, t0()).await.unwrap();
    assert_eq!(report_a.applied, 1);
    for store in [&store_a, &store_b] {
        assert!(matches!(
            store.get(&agent, shared.memory_id).await,
            Err(agent_core::memory::MemoryStoreError::NotFound)
        ));
    }
    let tombstone_record: String = Connection::open(db_b.path())
        .unwrap()
        .query_row(
            "SELECT record FROM memory_sync_changes
             WHERE agent_did = ?1 AND memory_id = ?2 AND deleted = 1",
            rusqlite::params![agent.as_str(), Uuid::from(shared.memory_id).to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!tombstone_record.contains("Window"));
    let tombstone_count: i64 = Connection::open(db_a.path())
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM memory_sync_tombstones
             WHERE agent_did = ?1 AND memory_id = ?2",
            rusqlite::params![agent.as_str(), Uuid::from(shared.memory_id).to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(tombstone_count, 1);

    relay.set_replay_all(true);
    let replay_a = sync_a.pull_and_apply(&agent, t0()).await.unwrap();
    assert_eq!(replay_a.applied, 0);
    let replay_b = sync_b.pull_and_apply(&agent, t0()).await.unwrap();
    assert_eq!(replay_b.applied, 0);
    for store in [&store_a, &store_b] {
        assert!(matches!(
            store.get(&agent, shared.memory_id).await,
            Err(agent_core::memory::MemoryStoreError::NotFound)
        ));
    }
    relay.set_replay_all(false);

    // 条目升级为敏感引用后从同步范围撤回，远端副本随之删除，本地仍保留。
    let extra_on_a = store_a.get(&agent, extra_a.memory_id).await.unwrap();
    let mut withdrawn = extra_on_a.clone();
    withdrawn.sensitivity = MemorySensitivity::SecretRef;
    withdrawn.source_ref = Some("vault:passport".to_owned());
    withdrawn.updated_at = t0() + chrono::TimeDelta::seconds(30);
    withdrawn.revision = withdrawn.revision.saturating_add(1);
    store_a.upsert(withdrawn.clone()).await.unwrap();
    let report_a = sync_a.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((report_a.enqueued, report_a.pushed), (1, 1));
    let report_b = sync_b.sync_once(&agent, t0()).await.unwrap();
    assert_eq!(report_b.applied, 1);
    assert_eq!(
        store_a
            .get(&agent, extra_a.memory_id)
            .await
            .unwrap()
            .sensitivity,
        MemorySensitivity::SecretRef
    );
    assert!(matches!(
        store_b.get(&agent, extra_a.memory_id).await,
        Err(agent_core::memory::MemoryStoreError::NotFound)
    ));
}

#[tokio::test]
async fn duplicate_delivery_is_idempotent_and_revoked_or_keyless_devices_fail_closed() {
    let db_a = Database::new();
    let db_b = Database::new();
    let db_c = Database::new();
    let store_a = db_a.open();
    let store_b = db_b.open();
    let store_c = db_c.open();
    let agent = did("did:example:trip-agent");
    let relay = FakeRelay::default();
    let cipher = FakeCipher::new(&["device-a", "device-b", "device-c"]);
    let sync_a = MemorySyncService::new(&store_a, &cipher, &relay, "device-a");
    let sync_b = MemorySyncService::new(&store_b, &cipher, &relay, "device-b");
    let sync_c = MemorySyncService::new(&store_c, &cipher, &relay, "device-c");
    let mem_a = MemoryService::new(&store_a);
    let mem_b = MemoryService::new(&store_b);

    let item = mem_a
        .capture(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Preference,
                "Vegetarian meals".to_owned(),
                MemoryProvenance::UserAuthored,
                t0(),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    sync_a.sync_once(&agent, t0()).await.unwrap();
    relay.set_duplicate_next(true);
    let duplicate = sync_b.sync_once(&agent, t0()).await.unwrap();
    assert_eq!(
        (duplicate.pulled, duplicate.applied, duplicate.skipped),
        (2, 1, 1)
    );
    assert_eq!(
        store_b.get(&agent, item.memory_id).await.unwrap().content,
        "Vegetarian meals"
    );

    // 设备被撤销后无法推送或拉取，本地已入队数据保留待授权恢复后重试。
    relay.revoke("device-b");
    let offline = mem_b
        .capture(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Note,
                "Queued while revoked".to_owned(),
                MemoryProvenance::UserAuthored,
                t0() + chrono::TimeDelta::seconds(5),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    assert!(matches!(
        sync_b.sync_once(&agent, t0()).await,
        Err(MemorySyncError::DeviceRevoked)
    ));
    let pending = store_b
        .pending_sync_outbox(&agent, "device-b", 10)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    sync_a.sync_once(&agent, t0()).await.unwrap();
    assert!(matches!(
        store_a.get(&agent, offline.memory_id).await,
        Err(agent_core::memory::MemoryStoreError::NotFound)
    ));

    // 设备密钥缺失时无法解密信封，条目不会落盘且游标不前进。
    cipher.revoke("device-c");
    let before = store_c.sync_state(&agent, "device-c").await.unwrap();
    assert!(matches!(
        sync_c.sync_once(&agent, t0()).await,
        Err(MemorySyncError::DeviceRevoked)
    ));
    assert!(matches!(
        store_c.get(&agent, item.memory_id).await,
        Err(agent_core::memory::MemoryStoreError::NotFound)
    ));
    let after = store_c.sync_state(&agent, "device-c").await.unwrap();
    assert_eq!(after.last_pull_cursor, before.last_pull_cursor);
}

#[tokio::test]
async fn schema_v14_gates_triggers_until_sync_activation_and_backfills_eligible_memory() {
    let db = Database::new();
    let agent = did("did:example:legacy-agent");
    let eligible_id;
    let candidate_id;
    {
        let store = db.open();
        let memory = MemoryService::new(&store);
        let item = memory
            .capture(
                MemoryDraft::new(
                    agent.clone(),
                    MemoryKind::Preference,
                    "Legacy window seat".to_owned(),
                    MemoryProvenance::UserAuthored,
                    t0(),
                )
                .with_source_ref(None),
            )
            .await
            .unwrap();
        eligible_id = item.memory_id;
        let candidate = memory
            .propose(
                MemoryDraft::new(
                    agent.clone(),
                    MemoryKind::Note,
                    "Legacy candidate".to_owned(),
                    MemoryProvenance::AgentInferred,
                    t0(),
                )
                .with_source_ref(None),
            )
            .await
            .unwrap();
        candidate_id = candidate.memory_id;
    }
    {
        let connection = Connection::open(db.path()).unwrap();
        connection
            .execute_batch(
                "DROP TRIGGER memory_sync_changes_insert;
                 DROP TRIGGER memory_sync_changes_update;
                 DROP TRIGGER memory_sync_changes_withdraw;
                 DROP TRIGGER memory_sync_changes_delete;
                 DROP TABLE memory_sync_changes;
                 DROP TABLE memory_sync_tombstones;
                 DROP TABLE memory_sync_outbox;
                 DROP TABLE memory_sync_state;
                 DROP TABLE memory_sync_enabled;
                 ALTER TABLE memory_items DROP COLUMN sync_eligible;
                 PRAGMA user_version = 12;",
            )
            .unwrap();
    }
    let store = db.open();
    let connection = Connection::open(db.path()).unwrap();
    let version: u32 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 15);
    let has_eligibility_column: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_xinfo('memory_items') WHERE name = 'sync_eligible'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(has_eligibility_column, 1);
    let count: i64 = connection
        .query_row("SELECT COUNT(*) FROM memory_sync_changes", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 0);
    drop(connection);

    // 未调用同步运行时，普通写入不会累积不可达的同步日志。
    let memory = MemoryService::new(&store);
    memory
        .capture(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Fact,
                "Captured while sync is not activated".to_owned(),
                MemoryProvenance::UserAuthored,
                t0(),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    let count: i64 = Connection::open(db.path())
        .unwrap()
        .query_row("SELECT COUNT(*) FROM memory_sync_changes", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 0);

    // 再次执行迁移保持幂等，且仍处于关闭状态。
    {
        let connection = Connection::open(db.path()).unwrap();
        connection.pragma_update(None, "user_version", 12).unwrap();
    }
    let store = db.open();
    let count: i64 = Connection::open(db.path())
        .unwrap()
        .query_row("SELECT COUNT(*) FROM memory_sync_changes", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 0);

    let db_peer = Database::new();
    let store_peer = db_peer.open();
    let relay = FakeRelay::default();
    let cipher = FakeCipher::new(&["legacy-a", "legacy-b"]);
    let sync_a = MemorySyncService::new(&store, &cipher, &relay, "legacy-a");
    let sync_b = MemorySyncService::new(&store_peer, &cipher, &relay, "legacy-b");
    let report_a = sync_a.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((report_a.enqueued, report_a.pushed), (2, 2));
    let report_b = sync_b.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((report_b.pulled, report_b.applied), (2, 2));
    assert_eq!(
        store_peer.get(&agent, eligible_id).await.unwrap().content,
        "Legacy window seat"
    );
    assert!(matches!(
        store_peer.get(&agent, candidate_id).await,
        Err(agent_core::memory::MemoryStoreError::NotFound)
    ));
}

#[tokio::test]
async fn sync_preserves_agent_scope_and_merges_confirmed_supersession() {
    let db_a = Database::new();
    let db_b = Database::new();
    let store_a = db_a.open();
    let store_b = db_b.open();
    let agent = did("did:example:agent-one");
    let other_agent = did("did:example:agent-two");
    let relay = FakeRelay::default();
    let cipher = FakeCipher::new(&["device-a", "device-b"]);
    let sync_a = MemorySyncService::new(&store_a, &cipher, &relay, "device-a");
    let sync_b = MemorySyncService::new(&store_b, &cipher, &relay, "device-b");
    let mem_a = MemoryService::new(&store_a);

    let original = mem_a
        .capture(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Preference,
                "Prefers morning flights".to_owned(),
                MemoryProvenance::UserAuthored,
                t0(),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    let other = mem_a
        .capture(
            MemoryDraft::new(
                other_agent.clone(),
                MemoryKind::Preference,
                "Other agent private".to_owned(),
                MemoryProvenance::UserAuthored,
                t0(),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    let report = sync_a.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((report.enqueued, report.pushed), (1, 1));
    assert_eq!(relay.stored_envelopes().len(), 1);
    let report = sync_b.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((report.pulled, report.applied), (1, 1));
    assert_eq!(
        store_b
            .get(&agent, original.memory_id)
            .await
            .unwrap()
            .content,
        "Prefers morning flights"
    );
    assert!(matches!(
        store_b.get(&other_agent, other.memory_id).await,
        Err(agent_core::memory::MemoryStoreError::NotFound)
    ));

    let report = sync_a.sync_once(&other_agent, t0()).await.unwrap();
    assert_eq!((report.enqueued, report.pushed), (1, 1));
    let report = sync_b.sync_once(&other_agent, t0()).await.unwrap();
    assert_eq!((report.pulled, report.applied), (1, 1));
    assert_eq!(
        store_b
            .get(&other_agent, other.memory_id)
            .await
            .unwrap()
            .content,
        "Other agent private"
    );
    assert!(matches!(
        store_b.get(&agent, other.memory_id).await,
        Err(agent_core::memory::MemoryStoreError::NotFound)
    ));

    // 候选条目补充 supersedes 后确认，旧条目 superseded 状态随同步收敛。
    let mut replacement = mem_a
        .propose(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Preference,
                "Prefers afternoon flights".to_owned(),
                MemoryProvenance::AgentInferred,
                t0() + chrono::TimeDelta::seconds(39),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    replacement.supersedes_id = Some(original.memory_id);
    store_a.upsert(replacement.clone()).await.unwrap();
    let confirmed = mem_a
        .confirm(
            &agent,
            replacement.memory_id,
            t0() + chrono::TimeDelta::seconds(40),
        )
        .await
        .unwrap();
    let report = sync_a.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((report.enqueued, report.pushed), (2, 2));
    let report = sync_b.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((report.pulled, report.applied), (2, 2));
    let old = store_b.get(&agent, original.memory_id).await.unwrap();
    assert_eq!(old.status, agent_core::memory::MemoryStatus::Superseded);
    assert_eq!(old.updated_at, t0() + chrono::TimeDelta::seconds(40));
    let new = store_b.get(&agent, confirmed.memory_id).await.unwrap();
    assert_eq!(new.status, agent_core::memory::MemoryStatus::Active);
    assert_eq!(new.provenance, MemoryProvenance::AgentConfirmed);
    assert_eq!(new.supersedes_id, Some(original.memory_id));
    assert_eq!(new.content, "Prefers afternoon flights");
}

#[test]
fn sql_generated_eligibility_matches_core_rule_across_domain_combinations() {
    let db = Database::new();
    drop(db.open());
    let connection = Connection::open(db.path()).unwrap();
    let agent = did("did:example:matrix-agent");
    let now = t0();
    let provenances = [
        MemoryProvenance::UserAuthored,
        MemoryProvenance::AgentConfirmed,
        MemoryProvenance::Imported,
        MemoryProvenance::AgentInferred,
        MemoryProvenance::ToolObserved,
    ];
    let statuses = [
        MemoryStatus::Candidate,
        MemoryStatus::Active,
        MemoryStatus::Superseded,
        MemoryStatus::Archived,
    ];
    let scopes = [
        MemoryScopeKind::Global,
        MemoryScopeKind::Project,
        MemoryScopeKind::Trip,
        MemoryScopeKind::Session,
    ];
    let sensitivities = [
        MemorySensitivity::Normal,
        MemorySensitivity::Sensitive,
        MemorySensitivity::SecretRef,
    ];
    let mut index = 0usize;
    for provenance in &provenances {
        for status in statuses {
            for scope in scopes {
                for sensitivity in sensitivities {
                    index += 1;
                    let mut item = MemoryItem::new(
                        agent.clone(),
                        MemoryKind::Fact,
                        format!("eligibility-{index}"),
                        provenance.clone(),
                        None,
                        now,
                    )
                    .unwrap();
                    item.status = status;
                    item.scope_kind = scope;
                    item.scope_id =
                        (scope != MemoryScopeKind::Global).then(|| "scope-1".to_owned());
                    item.sensitivity = sensitivity;
                    if sensitivity == MemorySensitivity::SecretRef {
                        item.source_ref = Some("vault:test".to_owned());
                    }
                    item.validate().unwrap();
                    let record = serde_json::to_string(&item).unwrap();
                    connection
                        .execute(
                            "INSERT INTO memory_items
                                 (agent_did, memory_id, record, updated_seconds, updated_nanos)
                             VALUES (?1, ?2, ?3, ?4, ?5)",
                            rusqlite::params![
                                agent.as_str(),
                                Uuid::from(item.memory_id).to_string(),
                                record,
                                now.timestamp(),
                                now.timestamp_subsec_nanos(),
                            ],
                        )
                        .unwrap();
                    let stored: i64 = connection
                        .query_row(
                            "SELECT sync_eligible FROM memory_items
                             WHERE agent_did = ?1 AND memory_id = ?2",
                            rusqlite::params![
                                agent.as_str(),
                                Uuid::from(item.memory_id).to_string(),
                            ],
                            |row| row.get(0),
                        )
                        .unwrap();
                    assert_eq!(
                        stored == 1,
                        memory_sync_eligible(&item),
                        "provenance={provenance:?} status={status:?} scope={scope:?} sensitivity={sensitivity:?}"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn non_global_scoped_memories_stay_local_until_containers_sync() {
    let db_a = Database::new();
    let db_b = Database::new();
    let store_a = db_a.open();
    let store_b = db_b.open();
    let agent = did("did:example:scoped-agent");
    let relay = FakeRelay::default();
    let cipher = FakeCipher::new(&["device-a", "device-b"]);
    let sync_a = MemorySyncService::new(&store_a, &cipher, &relay, "device-a");
    let sync_b = MemorySyncService::new(&store_b, &cipher, &relay, "device-b");
    let mem_a = MemoryService::new(&store_a);
    let global = mem_a
        .capture(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Preference,
                "Global preference".to_owned(),
                MemoryProvenance::UserAuthored,
                t0(),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    let trip = mem_a
        .capture(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Note,
                "Trip-only note".to_owned(),
                MemoryProvenance::UserAuthored,
                t0(),
            )
            .with_scope(MemoryScopeKind::Trip, Some(Uuid::now_v7().to_string()))
            .with_source_ref(None),
        )
        .await
        .unwrap();
    let project = mem_a
        .capture(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Note,
                "Project-only note".to_owned(),
                MemoryProvenance::UserAuthored,
                t0(),
            )
            .with_scope(MemoryScopeKind::Project, Some(Uuid::now_v7().to_string()))
            .with_source_ref(None),
        )
        .await
        .unwrap();
    let report_a = sync_a.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((report_a.enqueued, report_a.pushed), (1, 1));
    assert_eq!(relay.stored_envelopes().len(), 1);
    let report_b = sync_b.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((report_b.pulled, report_b.applied), (1, 1));
    assert_eq!(
        store_b.get(&agent, global.memory_id).await.unwrap().content,
        "Global preference"
    );
    for local_only in [trip.memory_id, project.memory_id] {
        assert!(matches!(
            store_b.get(&agent, local_only).await,
            Err(agent_core::memory::MemoryStoreError::NotFound)
        ));
    }
}

#[tokio::test]
async fn large_local_backlog_survives_remote_apply_without_watermark_loss() {
    let db_a = Database::new();
    let db_b = Database::new();
    let store_a = db_a.open();
    let store_b = db_b.open();
    let agent = did("did:example:backlog-agent");
    let relay = FakeRelay::default();
    let cipher = FakeCipher::new(&["device-a", "device-b"]);
    let sync_a = MemorySyncService::new(&store_a, &cipher, &relay, "device-a");
    let sync_b = MemorySyncService::new(&store_b, &cipher, &relay, "device-b");
    let mem_a = MemoryService::new(&store_a);
    let shared = mem_a
        .capture(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Fact,
                "Initial shared".to_owned(),
                MemoryProvenance::UserAuthored,
                t0(),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    sync_a.sync_once(&agent, t0()).await.unwrap();
    sync_b.sync_once(&agent, t0()).await.unwrap();

    let mut backlog = Vec::new();
    for offset in 0..105 {
        backlog.push(
            mem_a
                .capture(
                    MemoryDraft::new(
                        agent.clone(),
                        MemoryKind::Note,
                        format!("Backlog item {offset}"),
                        MemoryProvenance::UserAuthored,
                        t0() + chrono::TimeDelta::seconds(offset + 1),
                    )
                    .with_source_ref(None),
                )
                .await
                .unwrap(),
        );
    }
    let mut shared_on_b = store_b.get(&agent, shared.memory_id).await.unwrap();
    shared_on_b.content = "Remote newer shared".to_owned();
    shared_on_b.updated_at = t0() + chrono::TimeDelta::seconds(500);
    shared_on_b.revision += 1;
    store_b.upsert(shared_on_b).await.unwrap();
    let report_b = sync_b.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((report_b.enqueued, report_b.pushed), (1, 1));

    // 第一批只入队 100 条；远端应用不得吞掉剩余 5 条本地变更。
    let first_batch = sync_a.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((first_batch.enqueued, first_batch.pushed), (100, 100));
    let second_batch = sync_a.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((second_batch.enqueued, second_batch.pushed), (5, 5));
    let report_b = sync_b.sync_once(&agent, t0()).await.unwrap();
    assert_eq!((report_b.pulled, report_b.applied), (105, 105));
    assert_eq!(
        store_a.get(&agent, shared.memory_id).await.unwrap().content,
        "Remote newer shared"
    );
    for item in backlog {
        assert_eq!(
            store_b.get(&agent, item.memory_id).await.unwrap().content,
            item.content
        );
    }
}

#[tokio::test]
async fn partial_batch_failure_keeps_pull_cursor_and_retries_idempotently() {
    let db_a = Database::new();
    let db_b = Database::new();
    let store_a = db_a.open();
    let store_b = db_b.open();
    let agent = did("did:example:retry-agent");
    let relay = FakeRelay::default();
    let cipher = FakeCipher::new(&["device-a", "device-b"]);
    let sync_a = MemorySyncService::new(&store_a, &cipher, &relay, "device-a");
    let sync_b = MemorySyncService::new(&store_b, &cipher, &relay, "device-b");
    let item = MemoryService::new(&store_a)
        .capture(
            MemoryDraft::new(
                agent.clone(),
                MemoryKind::Fact,
                "First ordered item".to_owned(),
                MemoryProvenance::UserAuthored,
                t0(),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    sync_a.sync_once(&agent, t0()).await.unwrap();
    let bad_id = Uuid::now_v7();
    MemorySyncTransport::push(
        &relay,
        &agent,
        "device-a",
        &[MemorySyncEnvelope {
            envelope_id: bad_id,
            agent_did: agent.clone(),
            origin_device_id: "device-a".to_owned(),
            ciphertext: b"BAD".to_vec(),
        }],
    )
    .await
    .unwrap();

    assert!(matches!(
        sync_b.sync_once(&agent, t0()).await,
        Err(MemorySyncError::InvalidPayload)
    ));
    // 首个文档已落盘，但失败的批次不能推进远端游标。
    assert_eq!(
        store_b.get(&agent, item.memory_id).await.unwrap().content,
        "First ordered item"
    );
    assert_eq!(
        store_b
            .sync_state(&agent, "device-b")
            .await
            .unwrap()
            .last_pull_cursor,
        0
    );

    relay.remove_envelope(bad_id);
    sync_b.sync_once(&agent, t0()).await.unwrap();
    assert_eq!(
        store_b
            .sync_state(&agent, "device-b")
            .await
            .unwrap()
            .last_pull_cursor,
        2
    );
    assert_eq!(
        store_b.get(&agent, item.memory_id).await.unwrap().content,
        "First ordered item"
    );
}
