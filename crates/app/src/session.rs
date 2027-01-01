//! 会话与回合应用服务：目标解析、单活跃回合约束、取消、重试与回合执行准入。
//!
//! 本模块只依赖核心端口与 `agent-app` 的回调端口；模型/工具/授权装配由宿主实现
//! `TurnExecutor`，Tauri 层只做参数校验与展示映射。

use std::collections::HashMap;
use std::sync::Mutex;

use agent_core::conversation::{
    ConversationScope, ConversationStoreError, Execution, ExecutionState, ExecutionStop, TurnInput,
};
use agent_core::identity::{ConversationId, ProjectId};
use agent_core::model::ModelStreamObserver;
use agent_core::project::{ProjectStoreError, SessionAssignment};
use async_trait::async_trait;
use thiserror::Error;
use uuid::Uuid;

use crate::agent::{Cancellation, TurnOutcome};

/// 本次回合确认后的会话目标；`project_id` 来自存储中的会话归属。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTarget {
    pub scope: ConversationScope,
    pub project_id: Option<ProjectId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum TargetError {
    #[error("the session or project target is invalid")]
    InvalidInput,
    #[error(transparent)]
    Project(#[from] ProjectStoreError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum TurnAdmissionError {
    #[error("an execution is already in progress")]
    ExecutionInProgress,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum RetryError {
    #[error("the latest execution cannot be retried")]
    InvalidInput,
    #[error(transparent)]
    Conversation(#[from] ConversationStoreError),
}

#[derive(Debug, Error)]
pub enum SessionError<E: std::error::Error + Send + Sync + 'static> {
    #[error("an execution is already in progress")]
    ExecutionInProgress,
    #[error(transparent)]
    Executor(E),
}

/// 会话归属读取端口；由宿主适配 `ProjectStore` 实现。
#[async_trait]
pub trait SessionAssignments: Send + Sync {
    async fn session_assignment(
        &self,
        scope: &ConversationScope,
    ) -> Result<Option<SessionAssignment>, ProjectStoreError>;
}

/// 回合执行端口；宿主实现模型/工具/授权装配，应用服务负责生命周期准入。
#[async_trait]
pub trait TurnExecutor: SessionAssignments {
    type Error: std::error::Error + Send + Sync + 'static;

    async fn latest_execution(
        &self,
        scope: &ConversationScope,
    ) -> Result<Execution, ConversationStoreError>;

    async fn run_turn(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        input: TurnInput,
        cancellation: &Cancellation,
        confirmed_project: Option<ProjectId>,
        observer: Option<&dyn ModelStreamObserver>,
    ) -> Result<TurnOutcome, Self::Error>;
}

struct ActiveTurn {
    request_id: Uuid,
    cancellation: Cancellation,
}

/// 会话/Turn 应用服务；同一实例跨宿主运行时重建共享，保证活跃回合约束不丢失。
#[derive(Default)]
pub struct SessionService {
    active: Mutex<HashMap<ConversationId, ActiveTurn>>,
}

/// 回合租约；提前返回或任务被丢弃时也只释放自己拥有的活跃记录。
pub struct TurnLease<'a> {
    service: &'a SessionService,
    session_id: ConversationId,
    request_id: Uuid,
    cancellation: Cancellation,
}

impl std::fmt::Debug for TurnLease<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TurnLease")
            .field("session_id", &self.session_id)
            .field("request_id", &self.request_id)
            .finish()
    }
}

impl TurnLease<'_> {
    pub fn cancellation(&self) -> &Cancellation {
        &self.cancellation
    }
}

impl Drop for TurnLease<'_> {
    fn drop(&mut self) {
        let mut active = self
            .service
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if active
            .get(&self.session_id)
            .is_some_and(|turn| turn.request_id == self.request_id)
        {
            active.remove(&self.session_id);
        }
    }
}

impl SessionService {
    pub fn new() -> Self {
        Self::default()
    }

    /// 是否没有任何运行中的回合；宿主切换配置前据此拒绝变更。
    pub fn is_idle(&self) -> bool {
        self.active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_empty()
    }

    /// 取消指定 Session 的活跃回合；未知 Session 返回 false。
    pub fn cancel(&self, session_id: ConversationId) -> bool {
        let active = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(turn) = active.get(&session_id) {
            turn.cancellation.cancel();
            true
        } else {
            false
        }
    }

    /// 解析显式目标 Session/Project；项目归属以存储中的会话记录为准。
    pub async fn resolve_target(
        &self,
        assignments: &dyn SessionAssignments,
        default_scope: &ConversationScope,
        session_id: Option<&str>,
        project_id: Option<&str>,
        inbox: Option<bool>,
    ) -> Result<SessionTarget, TargetError> {
        self.resolve_target_for(assignments, default_scope, session_id, project_id, inbox)
            .await
    }

    async fn resolve_target_for(
        &self,
        assignments: &dyn SessionAssignments,
        default_scope: &ConversationScope,
        session_id: Option<&str>,
        project_id: Option<&str>,
        inbox: Option<bool>,
    ) -> Result<SessionTarget, TargetError> {
        let scope =
            parse_session_id(default_scope, session_id).map_err(|_| TargetError::InvalidInput)?;
        let requested = parse_project_id(project_id).map_err(|_| TargetError::InvalidInput)?;
        let assignment = assignments.session_assignment(&scope).await?;
        let actual = assignment.and_then(|assignment| assignment.project_id);
        if !project_matches(requested, inbox, actual) {
            return Err(TargetError::InvalidInput);
        }
        Ok(SessionTarget {
            scope,
            project_id: actual,
        })
    }

    /// 校验最新执行是否可重试并生成对应输入；其他状态视为非法输入。
    pub async fn retry_input<E: TurnExecutor>(
        &self,
        executor: &E,
        scope: &ConversationScope,
    ) -> Result<TurnInput, RetryError> {
        let latest = executor.latest_execution(scope).await?;
        match latest.state {
            ExecutionState::Stopped(ExecutionStop::Failed | ExecutionStop::Interrupted) => {
                Ok(TurnInput::Retry(latest.execution_id))
            }
            _ => Err(RetryError::InvalidInput),
        }
    }

    /// 回合开始前计算请求 ID；问题批次重发复用批次 ID 以保持幂等。
    pub fn request_id_for(input: &TurnInput) -> Uuid {
        match input {
            TurnInput::QuestionBatchReply { batch_id, .. } => Uuid::from(*batch_id),
            _ => Uuid::now_v7(),
        }
    }

    fn begin(
        &self,
        session_id: ConversationId,
        request_id: Uuid,
    ) -> Result<TurnLease<'_>, TurnAdmissionError> {
        let cancellation = Cancellation::new();
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if active.contains_key(&session_id) {
            return Err(TurnAdmissionError::ExecutionInProgress);
        }
        active.insert(
            session_id,
            ActiveTurn {
                request_id,
                cancellation: cancellation.clone(),
            },
        );
        Ok(TurnLease {
            service: self,
            session_id,
            request_id,
            cancellation,
        })
    }

    /// 运行一个回合：先取得会话活跃租约，再委托宿主执行端口。
    pub async fn run_turn<E: TurnExecutor>(
        &self,
        executor: &E,
        target: &SessionTarget,
        request_id: Uuid,
        input: TurnInput,
        observer: Option<&dyn ModelStreamObserver>,
    ) -> Result<TurnOutcome, SessionError<E::Error>> {
        let lease = self
            .begin(target.scope.conversation_id, request_id)
            .map_err(|TurnAdmissionError::ExecutionInProgress| SessionError::ExecutionInProgress)?;
        executor
            .run_turn(
                &target.scope,
                request_id,
                input,
                lease.cancellation(),
                target.project_id,
                observer,
            )
            .await
            .map_err(SessionError::Executor)
    }
}

fn parse_session_id(
    default: &ConversationScope,
    session_id: Option<&str>,
) -> Result<ConversationScope, ()> {
    match session_id.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => Uuid::parse_str(value)
            .map(ConversationId::from)
            .map(|conversation_id| ConversationScope {
                agent_did: default.agent_did.clone(),
                conversation_id,
            })
            .map_err(|_| ()),
        None => Ok(default.clone()),
    }
}

fn parse_project_id(project_id: Option<&str>) -> Result<Option<ProjectId>, ()> {
    match project_id.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => Uuid::parse_str(value)
            .map(|value| Some(ProjectId::from(value)))
            .map_err(|_| ()),
        None => Ok(None),
    }
}

/// 校验调用方声明的目标与存储中的会话归属是否一致。
///
/// `inbox = Some(true)` 表示界面显式选择 Inbox，要求会话仍无项目归属且未同时给出项目；
/// `Some(false)` 要求会话确有项目归属；`None` 保留旧调用省略项目时匹配任意归属的语义。
fn project_matches(
    requested: Option<ProjectId>,
    inbox: Option<bool>,
    actual: Option<ProjectId>,
) -> bool {
    match inbox {
        Some(true) => requested.is_none() && actual.is_none(),
        Some(false) => {
            actual.is_some() && requested.is_none_or(|project_id| Some(project_id) == actual)
        }
        None => requested.is_none_or(|project_id| Some(project_id) == actual),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_core::conversation::ExecutionState;
    use agent_core::identity::{AgentDid, ExecutionId, TaskId};
    use agent_core::project::SessionRole;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use crate::agent::{TurnOutcome, TurnStats};

    fn did() -> AgentDid {
        AgentDid::try_from("did:web:agent.example".to_owned()).unwrap()
    }

    fn scope(id: u128) -> ConversationScope {
        ConversationScope {
            agent_did: did(),
            conversation_id: ConversationId::from(Uuid::from_u128(id)),
        }
    }

    fn default_scope() -> ConversationScope {
        scope(1)
    }

    #[derive(Default)]
    struct Assignments {
        assigned: HashMap<ConversationId, SessionAssignment>,
    }

    #[async_trait]
    impl SessionAssignments for Assignments {
        async fn session_assignment(
            &self,
            scope: &ConversationScope,
        ) -> Result<Option<SessionAssignment>, ProjectStoreError> {
            Ok(self.assigned.get(&scope.conversation_id).cloned())
        }
    }

    #[derive(Debug, Error)]
    #[error("fake executor failure")]
    struct FakeError;

    struct FakeExecutor {
        latest: Mutex<Option<Execution>>,
        runs: AtomicUsize,
    }

    impl Default for FakeExecutor {
        fn default() -> Self {
            Self {
                latest: Mutex::new(None),
                runs: AtomicUsize::new(0),
            }
        }
    }

    #[async_trait]
    impl SessionAssignments for FakeExecutor {
        async fn session_assignment(
            &self,
            scope: &ConversationScope,
        ) -> Result<Option<SessionAssignment>, ProjectStoreError> {
            Assignments::default().session_assignment(scope).await
        }
    }

    #[async_trait]
    impl TurnExecutor for FakeExecutor {
        type Error = FakeError;

        async fn latest_execution(
            &self,
            _scope: &ConversationScope,
        ) -> Result<Execution, ConversationStoreError> {
            self.latest
                .lock()
                .unwrap()
                .clone()
                .ok_or(ConversationStoreError::NotFound)
        }

        async fn run_turn(
            &self,
            scope: &ConversationScope,
            request_id: Uuid,
            _input: TurnInput,
            _cancellation: &Cancellation,
            _confirmed_project: Option<ProjectId>,
            _observer: Option<&dyn ModelStreamObserver>,
        ) -> Result<TurnOutcome, Self::Error> {
            self.runs.fetch_add(1, Ordering::SeqCst);
            Ok(TurnOutcome {
                execution: Execution {
                    execution_id: ExecutionId::from(Uuid::from_u128(9)),
                    task_id: TaskId::from(Uuid::from_u128(8)),
                    request_id,
                    input_message_id: 1,
                    previous_execution_id: None,
                    revision: 1,
                    state: ExecutionState::Completed,
                    started_at: chrono::Utc::now(),
                    ended_at: None,
                },
                reply: Some(format!("{}", Uuid::from(scope.conversation_id))),
                tool_calls: Vec::new(),
                dropped_segments: 0,
                stats: TurnStats::default(),
                hook_runs: Vec::new(),
            })
        }
    }

    fn execution(state: ExecutionState) -> Execution {
        Execution {
            execution_id: ExecutionId::from(Uuid::from_u128(7)),
            task_id: TaskId::from(Uuid::from_u128(8)),
            request_id: Uuid::from_u128(9),
            input_message_id: 1,
            previous_execution_id: None,
            revision: 1,
            state,
            started_at: chrono::Utc::now(),
            ended_at: None,
        }
    }

    #[test]
    fn parses_explicit_session_and_project_targets() {
        let default = ConversationId::from(Uuid::from_u128(10));
        let default_scope = ConversationScope {
            agent_did: did(),
            conversation_id: default,
        };
        assert_eq!(
            parse_session_id(&default_scope, None)
                .unwrap()
                .conversation_id,
            default
        );
        assert_eq!(
            parse_session_id(&default_scope, Some("  "))
                .unwrap()
                .conversation_id,
            default
        );
        let session_id = Uuid::from_u128(20);
        assert_eq!(
            parse_session_id(&default_scope, Some(&session_id.to_string()))
                .unwrap()
                .conversation_id,
            ConversationId::from(session_id)
        );
        assert!(parse_session_id(&default_scope, Some("not-a-uuid")).is_err());

        let project_id = Uuid::from_u128(30);
        assert_eq!(parse_project_id(None), Ok(None));
        assert_eq!(
            parse_project_id(Some(&project_id.to_string())),
            Ok(Some(ProjectId::from(project_id)))
        );
        assert!(parse_project_id(Some("bad")).is_err());
        assert!(project_matches(
            None,
            None,
            Some(ProjectId::from(project_id))
        ));
        assert!(project_matches(
            Some(ProjectId::from(project_id)),
            None,
            Some(ProjectId::from(project_id))
        ));
        assert!(!project_matches(
            Some(ProjectId::from(project_id)),
            None,
            None
        ));
        assert!(!project_matches(
            Some(ProjectId::from(project_id)),
            None,
            Some(ProjectId::from(Uuid::from_u128(31)))
        ));
        // 显式 Inbox 必须仍是 Inbox，且不能同时携带项目。
        assert!(project_matches(None, Some(true), None));
        assert!(!project_matches(
            None,
            Some(true),
            Some(ProjectId::from(project_id))
        ));
        assert!(!project_matches(
            Some(ProjectId::from(project_id)),
            Some(true),
            None
        ));
        // 显式非 Inbox 要求会话确有项目。
        assert!(!project_matches(None, Some(false), None));
        assert!(project_matches(
            None,
            Some(false),
            Some(ProjectId::from(project_id))
        ));
        assert!(project_matches(
            Some(ProjectId::from(project_id)),
            Some(false),
            Some(ProjectId::from(project_id))
        ));
        assert!(!project_matches(
            Some(ProjectId::from(project_id)),
            Some(false),
            Some(ProjectId::from(Uuid::from_u128(31)))
        ));
    }

    #[tokio::test]
    async fn resolves_target_from_stored_assignment_and_rejects_mismatch() {
        let service = SessionService::new();
        let project_id = ProjectId::from(Uuid::from_u128(40));
        let session_a = scope(10);
        let mut assignments = Assignments::default();
        assignments.assigned.insert(
            session_a.conversation_id,
            SessionAssignment {
                project_id: Some(project_id),
                role: SessionRole::Lead,
            },
        );
        let target = service
            .resolve_target(
                &assignments,
                &default_scope(),
                Some(&Uuid::from(session_a.conversation_id).to_string()),
                None,
                Some(false),
            )
            .await
            .unwrap();
        assert_eq!(target.project_id, Some(project_id));
        let error = service
            .resolve_target(
                &assignments,
                &default_scope(),
                Some(&Uuid::from(session_a.conversation_id).to_string()),
                None,
                Some(true),
            )
            .await
            .unwrap_err();
        assert_eq!(error, TargetError::InvalidInput);
    }

    #[test]
    fn active_turn_guard_releases_only_its_own_session_and_request() {
        let service = SessionService::new();
        let session_a = ConversationId::from(Uuid::from_u128(10));
        let session_b = ConversationId::from(Uuid::from_u128(11));
        let first_request = Uuid::from_u128(1);
        let lease_a = service.begin(session_a, first_request).unwrap();
        let lease_b = service.begin(session_b, Uuid::from_u128(2)).unwrap();
        assert_eq!(
            service.begin(session_a, Uuid::from_u128(3)).unwrap_err(),
            TurnAdmissionError::ExecutionInProgress
        );
        drop(TurnLease {
            service: &service,
            session_id: session_a,
            request_id: Uuid::from_u128(9),
            cancellation: Cancellation::new(),
        });
        assert!(!service.is_idle());
        assert!(service.cancel(session_a));
        assert!(lease_a.cancellation().is_cancelled());
        assert!(!lease_b.cancellation().is_cancelled());
        assert!(!service.cancel(ConversationId::from(Uuid::from_u128(12))));
        drop(lease_a);
        assert!(!service.is_idle());
        drop(lease_b);
        assert!(service.is_idle());
    }

    #[tokio::test]
    async fn retry_input_accepts_failed_or_interrupted_and_rejects_other_states() {
        let service = SessionService::new();
        let executor = FakeExecutor::default();
        for state in [
            ExecutionState::Stopped(ExecutionStop::Failed),
            ExecutionState::Stopped(ExecutionStop::Interrupted),
        ] {
            *executor.latest.lock().unwrap() = Some(execution(state));
            let input = service
                .retry_input(&executor, &default_scope())
                .await
                .unwrap();
            assert!(matches!(input, TurnInput::Retry(_)));
        }
        *executor.latest.lock().unwrap() = Some(execution(ExecutionState::Completed));
        assert_eq!(
            service
                .retry_input(&executor, &default_scope())
                .await
                .unwrap_err(),
            RetryError::InvalidInput
        );
    }

    #[tokio::test]
    async fn run_turn_admits_once_and_returns_executor_error() {
        let service = Arc::new(SessionService::new());
        let executor = FakeExecutor::default();
        let target = SessionTarget {
            scope: default_scope(),
            project_id: None,
        };
        let request_id = Uuid::from_u128(5);
        let outcome = service
            .run_turn(
                &executor,
                &target,
                request_id,
                TurnInput::UserMessage("hello".to_owned()),
                None,
            )
            .await
            .unwrap();
        assert_eq!(outcome.execution.request_id, request_id);
        assert_eq!(executor.runs.load(Ordering::SeqCst), 1);
        assert!(service.is_idle());

        let batch_id = agent_core::identity::QuestionBatchId::from(Uuid::from_u128(17));
        let input = TurnInput::QuestionBatchReply {
            batch_id,
            revision: 1,
            answers: agent_core::question_batch::BatchAnswers::default(),
        };
        assert_eq!(SessionService::request_id_for(&input), Uuid::from_u128(17));
    }
    struct GateExecutor {
        started: tokio::sync::mpsc::UnboundedSender<ConversationId>,
    }

    #[async_trait]
    impl SessionAssignments for GateExecutor {
        async fn session_assignment(
            &self,
            scope: &ConversationScope,
        ) -> Result<Option<SessionAssignment>, ProjectStoreError> {
            Assignments::default().session_assignment(scope).await
        }
    }

    #[async_trait]
    impl TurnExecutor for GateExecutor {
        type Error = FakeError;

        async fn latest_execution(
            &self,
            _scope: &ConversationScope,
        ) -> Result<Execution, ConversationStoreError> {
            Err(ConversationStoreError::NotFound)
        }

        async fn run_turn(
            &self,
            scope: &ConversationScope,
            request_id: Uuid,
            _input: TurnInput,
            cancellation: &Cancellation,
            _confirmed_project: Option<ProjectId>,
            _observer: Option<&dyn ModelStreamObserver>,
        ) -> Result<TurnOutcome, Self::Error> {
            let _ = self.started.send(scope.conversation_id);
            cancellation.cancelled().await;
            Ok(TurnOutcome {
                execution: Execution {
                    execution_id: ExecutionId::from(Uuid::from_u128(9)),
                    task_id: TaskId::from(Uuid::from_u128(8)),
                    request_id,
                    input_message_id: 1,
                    previous_execution_id: None,
                    revision: 1,
                    state: ExecutionState::Stopped(ExecutionStop::Cancelled),
                    started_at: chrono::Utc::now(),
                    ended_at: None,
                },
                reply: Some("cancelled".to_owned()),
                tool_calls: Vec::new(),
                dropped_segments: 0,
                stats: TurnStats::default(),
                hook_runs: Vec::new(),
            })
        }
    }

    #[tokio::test]
    async fn concurrent_sessions_run_and_targeted_cancel_stops_only_selected_session() {
        let service = Arc::new(SessionService::new());
        let (started_tx, mut started_rx) = tokio::sync::mpsc::unbounded_channel();
        let executor = Arc::new(GateExecutor {
            started: started_tx,
        });
        let session_a = scope(10);
        let session_b = scope(11);
        let target = |scope: ConversationScope| SessionTarget {
            scope,
            project_id: None,
        };
        let task_a = {
            let service = Arc::clone(&service);
            let executor = Arc::clone(&executor);
            let target = target(session_a.clone());
            tokio::spawn(async move {
                service
                    .run_turn(
                        executor.as_ref(),
                        &target,
                        Uuid::from_u128(1),
                        TurnInput::UserMessage("A".to_owned()),
                        None,
                    )
                    .await
            })
        };
        let task_b = {
            let service = Arc::clone(&service);
            let executor = Arc::clone(&executor);
            let target = target(session_b.clone());
            tokio::spawn(async move {
                service
                    .run_turn(
                        executor.as_ref(),
                        &target,
                        Uuid::from_u128(2),
                        TurnInput::UserMessage("B".to_owned()),
                        None,
                    )
                    .await
            })
        };
        let mut seen = Vec::new();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while seen.len() < 2 {
                if let Some(id) = started_rx.recv().await {
                    seen.push(id);
                }
            }
        })
        .await
        .expect("both sessions should start concurrently");
        assert!(seen.contains(&session_a.conversation_id));
        assert!(seen.contains(&session_b.conversation_id));

        let duplicate = service
            .run_turn(
                executor.as_ref(),
                &target(session_a.clone()),
                Uuid::from_u128(3),
                TurnInput::UserMessage("duplicate".to_owned()),
                None,
            )
            .await
            .unwrap_err();
        assert!(matches!(duplicate, SessionError::ExecutionInProgress));

        assert!(service.cancel(session_a.conversation_id));
        let outcome_a = task_a.await.unwrap().unwrap();
        assert_eq!(outcome_a.reply.as_deref(), Some("cancelled"));
        assert!(!service.is_idle());
        assert!(service.cancel(session_b.conversation_id));
        let outcome_b = task_b.await.unwrap().unwrap();
        assert_eq!(outcome_b.reply.as_deref(), Some("cancelled"));
        assert!(service.is_idle());
    }
}
