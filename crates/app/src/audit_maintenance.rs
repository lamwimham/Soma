//! 用户操作的本地审计维护：保留报告、按 Agent 导出与整链清除。
//!
//! 这些是宿主用例，不是 Agent 工具或插件能力。导出只在本地生成结构化文档，由宿主以
//! 原子文件写入；不清除记录、不请求远程服务。整链清除必须由用户显式确认。

use agent_core::audit::{
    AuditChainAttestation, AuditExportDocument, AuditLifecycle, AuditQuery, AuditRetentionPolicy,
    AuditRetentionStatus, AuditStoreError, MAX_AUDIT_PAGE, MAX_EXPORT_RECORDS,
};
use agent_core::identity::AgentDid;
use chrono::{DateTime, Utc};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AuditMaintenanceError {
    #[error(transparent)]
    Store(#[from] AuditStoreError),
    #[error("the audit export exceeds the local record limit")]
    ExportTooLarge,
}

/// 宿主展示的保留状态：是否达到策略阈值只影响提示，不触发自动删除。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditRetentionReport {
    pub status: AuditRetentionStatus,
    pub exceeded: bool,
}

pub fn retention_report(
    store: &dyn AuditLifecycle,
    policy: &AuditRetentionPolicy,
    now: DateTime<Utc>,
) -> Result<AuditRetentionReport, AuditMaintenanceError> {
    let status = store.retention_status()?;
    Ok(AuditRetentionReport {
        exceeded: policy.exceeded(&status, now),
        status,
    })
}

/// 生成当前 Agent 范围的导出文档。先校验整链，损坏时拒绝导出且不返回部分结果。
pub fn export_audit(
    store: &dyn AuditLifecycle,
    agent_did: &AgentDid,
    generated_at: DateTime<Utc>,
) -> Result<AuditExportDocument, AuditMaintenanceError> {
    let verification = store.verify(None)?;
    let checkpoint = store.checkpoint()?;

    let mut after_seq = None;
    let mut records = Vec::new();
    loop {
        let mut query = AuditQuery::new(agent_did.clone(), MAX_AUDIT_PAGE)
            .map_err(|_| AuditMaintenanceError::Store(AuditStoreError::InvalidQuery))?;
        if let Some(seq) = after_seq {
            query = query.after_seq(seq);
        }
        let page = store.query(&query)?;
        let Some(last) = page.last().map(|record| record.seq) else {
            break;
        };
        after_seq = Some(last);
        records.extend(page);
        if records.len() > MAX_EXPORT_RECORDS {
            return Err(AuditMaintenanceError::ExportTooLarge);
        }
    }

    AuditExportDocument::new(
        agent_did.clone(),
        generated_at,
        records,
        AuditChainAttestation {
            checkpoint,
            verification,
        },
    )
    .map_err(|_| AuditMaintenanceError::Store(AuditStoreError::InvalidEvent))
}

/// 整链一次性清除。调用方必须先确认用户意图，通常先导出再清除。
pub fn erase_audit(store: &dyn AuditLifecycle) -> Result<(), AuditMaintenanceError> {
    store.erase_all().map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_core::audit::{
        AuditCheckpoint, AuditCheckpointStatus, AuditIntegrity, AuditRecord, AuditSink, AuditStore,
        AuditVerification,
    };
    use chrono::TimeDelta;

    struct FakeLifecycle {
        status: AuditRetentionStatus,
        verification: Result<AuditVerification, AuditStoreError>,
        records: Vec<AuditRecord>,
        checkpoint: AuditCheckpoint,
        erased: std::sync::atomic::AtomicBool,
        query_error: Option<AuditStoreError>,
    }

    impl AuditSink for FakeLifecycle {
        fn append(
            &self,
            _draft: agent_core::audit::AuditEventDraft,
        ) -> Result<AuditRecord, AuditStoreError> {
            Err(AuditStoreError::Unavailable)
        }
    }

    impl AuditStore for FakeLifecycle {
        fn query(&self, _query: &AuditQuery) -> Result<Vec<AuditRecord>, AuditStoreError> {
            if let Some(error) = &self.query_error {
                return Err(error.clone());
            }
            Ok(self.records.clone())
        }

        fn checkpoint(&self) -> Result<AuditCheckpoint, AuditStoreError> {
            Ok(self.checkpoint.clone())
        }

        fn verify(
            &self,
            _checkpoint: Option<&AuditCheckpoint>,
        ) -> Result<AuditVerification, AuditStoreError> {
            self.verification.clone()
        }
    }

    impl AuditLifecycle for FakeLifecycle {
        fn retention_status(&self) -> Result<AuditRetentionStatus, AuditStoreError> {
            Ok(self.status.clone())
        }

        fn erase_all(&self) -> Result<(), AuditStoreError> {
            self.erased.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
    }

    fn status(count: u64, oldest: Option<DateTime<Utc>>) -> AuditRetentionStatus {
        AuditRetentionStatus {
            record_count: count,
            head_hash: "a".repeat(64),
            oldest_recorded_at: oldest,
            estimated_bytes: 4096,
        }
    }

    fn lifecycle(verification: Result<AuditVerification, AuditStoreError>) -> FakeLifecycle {
        FakeLifecycle {
            status: status(0, None),
            verification,
            records: Vec::new(),
            checkpoint: AuditCheckpoint::new(0, "0".repeat(64)).unwrap(),
            erased: std::sync::atomic::AtomicBool::new(false),
            query_error: None,
        }
    }

    #[test]
    fn retention_policy_only_reports_thresholds() {
        let now = "2026-06-01T00:00:00Z".parse().unwrap();
        let mut lifecycle = lifecycle(Ok(AuditVerification {
            record_count: 0,
            head_hash: "0".repeat(64),
            checkpoint: AuditCheckpointStatus::NotProvided,
        }));
        lifecycle.status = status(150_000, Some(now - TimeDelta::days(1)));
        let report = retention_report(&lifecycle, &AuditRetentionPolicy::default(), now).unwrap();
        assert!(report.exceeded);
        assert!(
            !lifecycle.erased.load(std::sync::atomic::Ordering::SeqCst),
            "reporting must not delete anything"
        );

        lifecycle.status = status(10, Some(now - TimeDelta::days(1)));
        let report = retention_report(&lifecycle, &AuditRetentionPolicy::default(), now).unwrap();
        assert!(!report.exceeded);

        let policy = AuditRetentionPolicy::new(100, TimeDelta::days(1)).unwrap();
        lifecycle.status = status(10, Some(now - TimeDelta::days(2)));
        assert!(retention_report(&lifecycle, &policy, now).unwrap().exceeded);
        assert!(AuditRetentionPolicy::new(0, TimeDelta::days(1)).is_err());
    }

    #[test]
    fn export_refuses_a_broken_chain() {
        let lifecycle = lifecycle(Err(AuditStoreError::Integrity(
            AuditIntegrity::BrokenLink { seq: 2 },
        )));
        let agent = AgentDid::try_from("did:web:agent.example".to_owned()).unwrap();
        let result = export_audit(&lifecycle, &agent, "2026-06-01T00:00:00Z".parse().unwrap());
        assert!(matches!(
            result,
            Err(AuditMaintenanceError::Store(AuditStoreError::Integrity(
                AuditIntegrity::BrokenLink { .. }
            )))
        ));
    }

    #[test]
    fn erase_is_delegated_and_reported() {
        let lifecycle = lifecycle(Ok(AuditVerification {
            record_count: 0,
            head_hash: "0".repeat(64),
            checkpoint: AuditCheckpointStatus::NotProvided,
        }));
        erase_audit(&lifecycle).unwrap();
        assert!(lifecycle.erased.load(std::sync::atomic::Ordering::SeqCst));
    }
}
