use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

use crate::identity::{AgentDid, ConversationId, ExecutionId, QuestionBatchId, QuestionId, TaskId};
use crate::question::{QuestionReply, QuestionResolution, QuestionStoreError};
use crate::question_batch::{BatchAnswers, QuestionBatchReply};

pub const MAX_HISTORY_PAGE: u32 = 100;
/// 存储层对单个 checkpoint 摘要的硬上限；应用层配置通常更小。
pub const MAX_COMPACTION_SUMMARY_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationScope {
    pub agent_did: AgentDid,
    pub conversation_id: ConversationId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnInput {
    UserMessage(String),
    QuestionReply {
        question_id: QuestionId,
        resolution: QuestionResolution,
    },
    QuestionBatchReply {
        batch_id: QuestionBatchId,
        revision: u32,
        answers: BatchAnswers,
    },
    Retry(ExecutionId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    Started(Execution),
    Existing(Execution),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionStop {
    Failed,
    Cancelled,
    TimedOut,
    Interrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionState {
    Running,
    Completed,
    Stopped(ExecutionStop),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Execution {
    pub execution_id: ExecutionId,
    pub task_id: TaskId,
    pub request_id: Uuid,
    pub input_message_id: i64,
    pub previous_execution_id: Option<ExecutionId>,
    pub revision: u32,
    pub state: ExecutionState,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolOutcome {
    Result { value: Value },
    Error { code: String },
}

/// 每条记录拥有一个已完成的调用和结果。供应商的调用 ID 在同一次执行内唯一。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallRecord {
    pub call_id: String,
    pub name: String,
    pub arguments: Value,
    pub outcome: ToolOutcome,
    /// 工具实际执行耗时；未执行或历史旧记录为 None。
    pub duration_ms: Option<u64>,
}

/// 助手消息的有序展示块；模型上下文仍只消费 `text` 与 `tool_calls`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AssistantBlock {
    Reasoning { text: String },
    Text { text: String },
    ToolCall { call_id: String },
}

/// 将已提交的推理、文本与工具调用整理为展示块；旧记录可用相同顺序合成。
pub fn assistant_blocks(
    reasoning: Option<&str>,
    text: Option<&str>,
    tool_calls: &[ToolCallRecord],
) -> Vec<AssistantBlock> {
    let mut blocks = Vec::new();
    if let Some(reasoning) = reasoning.filter(|value| !value.trim().is_empty()) {
        blocks.push(AssistantBlock::Reasoning {
            text: reasoning.to_owned(),
        });
    }
    if let Some(text) = text.filter(|value| !value.trim().is_empty()) {
        blocks.push(AssistantBlock::Text {
            text: text.to_owned(),
        });
    }
    for call in tool_calls {
        blocks.push(AssistantBlock::ToolCall {
            call_id: call.call_id.clone(),
        });
    }
    blocks
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageBody {
    User(String),
    QuestionReply(QuestionReply),
    QuestionBatchReply(QuestionBatchReply),
    Assistant {
        text: Option<String>,
        tool_calls: Vec<ToolCallRecord>,
        blocks: Vec<AssistantBlock>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationMessage {
    pub message_id: i64,
    pub execution_id: ExecutionId,
    pub body: MessageBody,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnUpdate {
    ToolStep {
        assistant_text: Option<String>,
        reasoning: Option<String>,
        calls: Vec<ToolCallRecord>,
        /// 等待用户输入时关闭当前执行，后续回复接纳为新的 Turn。
        awaiting_input: bool,
    },
    Complete {
        reply: String,
        reasoning: Option<String>,
    },
    Stop(ExecutionStop),
}

/// 一条已持久化的压缩 checkpoint；原始消息保持不可变，只有较新的 checkpoint 生效。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionCheckpoint {
    pub checkpoint_id: Uuid,
    pub previous_checkpoint_id: Option<Uuid>,
    pub execution_id: Option<ExecutionId>,
    pub shadowed_from_message_id: i64,
    pub shadowed_to_message_id: i64,
    pub summary: String,
    pub summary_bytes: u32,
    pub model: String,
    pub prompt_version: u32,
    pub input_tokens: Option<u32>,
    pub output_tokens: Option<u32>,
    pub created_at: DateTime<Utc>,
}

/// 待提交的 checkpoint 内容；摘要大小由存储层根据内容计算。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionDraft {
    pub execution_id: Option<ExecutionId>,
    pub shadowed_from_message_id: i64,
    pub shadowed_to_message_id: i64,
    pub summary: String,
    pub model: String,
    pub prompt_version: u32,
    pub input_tokens: Option<u32>,
    pub output_tokens: Option<u32>,
}

/// 模型可见的活动上下文：最新 checkpoint（若有）加未被遮蔽的消息尾部。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveHistory {
    pub checkpoint: Option<CompactionCheckpoint>,
    pub messages: Vec<ConversationMessage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ConversationStoreError {
    #[error("conversation or execution was not found")]
    NotFound,
    #[error("conversation already has an active execution")]
    ActiveExecution,
    #[error("request ID was already used for different input")]
    RequestConflict,
    #[error("execution revision is stale or the execution has stopped")]
    StaleExecution,
    #[error("execution cannot be retried")]
    InvalidRetry,
    #[error("turn input, update, or history limit is invalid")]
    InvalidInput,
    #[error("compaction checkpoint is stale or invalid")]
    InvalidCompaction,
    #[error("local conversation storage is unavailable")]
    Unavailable,
    #[error(transparent)]
    Question(#[from] QuestionStoreError),
}

#[async_trait]
pub trait ConversationStore: Send + Sync {
    /// 接纳输入和启动执行原子提交。同一 Agent 下的请求 ID 可重放，必须对应原输入。
    async fn admit(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        input: TurnInput,
        now: DateTime<Utc>,
    ) -> Result<Admission, ConversationStoreError>;

    async fn latest_execution(
        &self,
        scope: &ConversationScope,
    ) -> Result<Execution, ConversationStoreError>;

    /// 仅当前运行中的版本可推进。每一步原子提交，提交结果用于模型续跑和本地恢复。
    async fn commit(
        &self,
        scope: &ConversationScope,
        execution_id: ExecutionId,
        expected_revision: u32,
        update: TurnUpdate,
        now: DateTime<Utc>,
    ) -> Result<Execution, ConversationStoreError>;

    /// 读取游标之前最近的一页，按消息 ID 正序返回，调用与结果始终成对。
    async fn history(
        &self,
        scope: &ConversationScope,
        before: Option<i64>,
        limit: u32,
    ) -> Result<Vec<ConversationMessage>, ConversationStoreError>;

    /// 读取当前最新 checkpoint 元数据（若有），不加载历史消息。
    async fn latest_checkpoint(
        &self,
        scope: &ConversationScope,
    ) -> Result<Option<CompactionCheckpoint>, ConversationStoreError>;

    /// 读取当前模型可见的活动历史：最新 checkpoint（若有）与未被遮蔽的最近消息尾部。
    async fn active_history(
        &self,
        scope: &ConversationScope,
        limit: u32,
    ) -> Result<ActiveHistory, ConversationStoreError>;

    /// 原子提交新 checkpoint：校验乐观并发与连续遮蔽区间，不改动原始消息。
    async fn commit_compaction(
        &self,
        scope: &ConversationScope,
        expected_previous: Option<Uuid>,
        draft: CompactionDraft,
        now: DateTime<Utc>,
    ) -> Result<CompactionCheckpoint, ConversationStoreError>;
}

/// 外部副作用调用的派发尝试。派发前写入 pending，确认结果后标记 confirmed。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolAttempt {
    pub execution_id: ExecutionId,
    pub call_id: String,
    pub tool_name: String,
    pub started_at: DateTime<Utc>,
}

/// 一条派发记录：attempt 描述调用，outcome 为 None 时仍待解决。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchRecord {
    pub attempt: ToolAttempt,
    pub outcome: Option<ToolOutcome>,
}

/// 副作用派发日志；与执行记录同一事务边界，崩溃后仍可发现未确认的尝试。
#[async_trait]
pub trait DispatchJournal: Send + Sync {
    /// 派发前写入尝试。同一调用重复 begin 是幂等的；已确认的调用不可重新开始。
    async fn begin_dispatch(
        &self,
        scope: &ConversationScope,
        attempt: &ToolAttempt,
    ) -> Result<(), ConversationStoreError>;

    /// 记录已确认的目标结果；缺少 pending 尝试或重复确认为错误。
    async fn finish_dispatch(
        &self,
        scope: &ConversationScope,
        attempt: &ToolAttempt,
        outcome: &ToolOutcome,
    ) -> Result<(), ConversationStoreError>;

    /// 返回该执行的全部派发记录（含已确认结果），按开始时间与 call_id 排序。
    async fn dispatches(
        &self,
        scope: &ConversationScope,
        execution_id: ExecutionId,
    ) -> Result<Vec<DispatchRecord>, ConversationStoreError>;
}
