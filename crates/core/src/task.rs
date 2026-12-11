use serde::{Deserialize, Serialize};
use thiserror::Error;

/// 桌面任务的生命周期。序列化值与 ERD 的 `Task.status` 对应。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    #[default]
    Pending,
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("invalid task transition from {from:?} to {to:?}")]
pub struct InvalidTaskTransition {
    pub from: TaskStatus,
    pub to: TaskStatus,
}

impl TaskStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Failed)
    }

    pub fn transition(self, to: Self) -> Result<Self, InvalidTaskTransition> {
        // 终态保留原执行结果。重复投递应在应用层去重，不能重新打开任务。
        match (self, to) {
            (Self::Pending, Self::Running) | (Self::Running, Self::Done | Self::Failed) => Ok(to),
            (from, to) => Err(InvalidTaskTransition { from, to }),
        }
    }
}
