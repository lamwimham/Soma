use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::conversation::ConversationScope;
use crate::identity::{AgentDid, ConversationId, ProjectId};

pub const MAX_PROJECT_NAME_BYTES: usize = 120;
pub const MAX_PROJECT_ALIASES: usize = 16;
pub const MAX_PROJECT_ALIAS_BYTES: usize = 120;
pub const MAX_PROJECT_SUMMARY_BYTES: usize = 4096;
pub const MAX_PROJECT_WORKSPACE_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectStatus {
    Draft,
    Active,
    Archived,
}

impl ProjectStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Active => "active",
            Self::Archived => "archived",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "draft" => Some(Self::Draft),
            "active" => Some(Self::Active),
            "archived" => Some(Self::Archived),
            _ => None,
        }
    }
}

/// 一个持续事项的轻量项目容器；Inbox 不是项目，由 `SessionAssignment.project_id = None` 表示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub project_id: ProjectId,
    pub agent_did: AgentDid,
    pub name: String,
    pub aliases: Vec<String>,
    pub summary: String,
    pub workspace_root: Option<String>,
    pub status: ProjectStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Project {
    pub fn new(
        agent_did: AgentDid,
        name: impl Into<String>,
        summary: Option<&str>,
        aliases: Vec<String>,
        workspace_root: Option<&str>,
        status: ProjectStatus,
        now: DateTime<Utc>,
    ) -> Result<Self, ProjectStoreError> {
        let project = Self {
            project_id: ProjectId::from(Uuid::now_v7()),
            agent_did,
            name: name.into().trim().to_owned(),
            aliases: aliases
                .into_iter()
                .map(|alias| alias.trim().to_owned())
                .collect(),
            summary: summary.unwrap_or_default().trim().to_owned(),
            workspace_root: workspace_root.map(str::to_owned),
            status,
            created_at: now,
            updated_at: now,
        };
        project.validate()?;
        Ok(project)
    }

    pub fn validate(&self) -> Result<(), ProjectStoreError> {
        let name = self.name.trim();
        if name.is_empty()
            || name.len() > MAX_PROJECT_NAME_BYTES
            || name.chars().any(char::is_control)
        {
            return Err(ProjectStoreError::InvalidInput);
        }
        if self.aliases.len() > MAX_PROJECT_ALIASES
            || self.aliases.iter().any(|alias| {
                let alias = alias.trim();
                alias.is_empty()
                    || alias.len() > MAX_PROJECT_ALIAS_BYTES
                    || alias.chars().any(char::is_control)
            })
        {
            return Err(ProjectStoreError::InvalidInput);
        }
        if self.summary.len() > MAX_PROJECT_SUMMARY_BYTES {
            return Err(ProjectStoreError::InvalidInput);
        }
        if let Some(root) = &self.workspace_root {
            if root.trim().is_empty()
                || root.len() > MAX_PROJECT_WORKSPACE_BYTES
                || root.chars().any(char::is_control)
            {
                return Err(ProjectStoreError::InvalidInput);
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionRole {
    Lead,
    Worker,
}

impl SessionRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lead => "lead",
            Self::Worker => "worker",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "lead" => Some(Self::Lead),
            "worker" => Some(Self::Worker),
            _ => None,
        }
    }
}

/// Session 的项目归属与角色；`project_id = None` 表示 Inbox。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionAssignment {
    pub project_id: Option<ProjectId>,
    pub role: SessionRole,
}

/// 一次读取得到的会话工作区归属：无会话记录时视为 Inbox Lead。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionWorkspace {
    pub project_id: Option<ProjectId>,
    pub role: SessionRole,
    pub workspace_root: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionFilter {
    Inbox,
    Project(ProjectId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub conversation_id: ConversationId,
    pub project_id: Option<ProjectId>,
    pub role: SessionRole,
    pub started_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ProjectStoreError {
    #[error("project or session was not found")]
    NotFound,
    #[error("project input is invalid")]
    InvalidInput,
    #[error("project is archived")]
    Archived,
    #[error("local project storage is unavailable")]
    Unavailable,
}

#[async_trait]
pub trait ProjectStore: Send + Sync {
    /// 返回该 Agent 的全部项目（含归档），按最近更新时间倒序。
    async fn list_projects(&self, agent_did: &AgentDid) -> Result<Vec<Project>, ProjectStoreError>;

    async fn get_project(
        &self,
        agent_did: &AgentDid,
        project_id: ProjectId,
    ) -> Result<Project, ProjectStoreError>;

    async fn create_project(&self, project: Project) -> Result<Project, ProjectStoreError>;

    /// 更新可变字段并刷新 `updated_at`；`project_id`、`agent_did` 与创建时间不可改。
    async fn update_project(&self, project: Project) -> Result<Project, ProjectStoreError>;

    /// 删除项目记录并将其 Session 解绑到 Inbox，保留会话与历史；同一事务内取消项目待处理提问。
    async fn delete_project(
        &self,
        agent_did: &AgentDid,
        project_id: ProjectId,
        now: DateTime<Utc>,
    ) -> Result<(), ProjectStoreError>;

    /// 在单个事务内把 source 的 Session 迁移到 target（保留角色）、取消 source 的待处理提问并归档
    /// source；任何一步失败都回滚整个合并。
    async fn merge_project(
        &self,
        agent_did: &AgentDid,
        source_id: ProjectId,
        target_id: ProjectId,
        now: DateTime<Utc>,
    ) -> Result<Project, ProjectStoreError>;

    /// 创建或更新 Session 归属；归档项目拒绝新的绑定。
    async fn assign_session(
        &self,
        scope: &ConversationScope,
        project_id: Option<ProjectId>,
        role: SessionRole,
        now: DateTime<Utc>,
    ) -> Result<(), ProjectStoreError>;

    async fn session_assignment(
        &self,
        scope: &ConversationScope,
    ) -> Result<Option<SessionAssignment>, ProjectStoreError>;

    /// 用单次查询读取归属、角色与项目根，避免两次读取之间项目变更产生混合结果。
    async fn session_workspace(
        &self,
        scope: &ConversationScope,
    ) -> Result<SessionWorkspace, ProjectStoreError>;

    async fn list_sessions(
        &self,
        agent_did: &AgentDid,
        filter: SessionFilter,
    ) -> Result<Vec<SessionSummary>, ProjectStoreError>;

    async fn default_project(
        &self,
        agent_did: &AgentDid,
    ) -> Result<Option<Project>, ProjectStoreError>;

    /// 返回默认项目；不存在时创建，并在提供时绑定当前工作区目录。
    async fn ensure_default_project(
        &self,
        agent_did: &AgentDid,
        workspace_root: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<Project, ProjectStoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::AgentDid;

    fn time() -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).unwrap()
    }

    #[test]
    fn validates_project_fields() {
        let agent = AgentDid::try_from("did:web:local.soma".to_owned()).unwrap();
        let project = Project::new(
            agent.clone(),
            "  Tokyo Trip  ",
            Some("family"),
            vec!["  tokyo ".into(), "japan".into()],
            Some("/tmp/tokyo"),
            ProjectStatus::Active,
            time(),
        )
        .unwrap();
        assert_eq!(project.name, "Tokyo Trip");
        assert_eq!(project.aliases, vec!["tokyo", "japan"]);
        assert!(Project::new(
            agent.clone(),
            " ",
            None,
            Vec::new(),
            None,
            ProjectStatus::Draft,
            time()
        )
        .is_err());
        assert!(Project::new(
            agent.clone(),
            "bad\nname",
            None,
            Vec::new(),
            None,
            ProjectStatus::Draft,
            time()
        )
        .is_err());
        assert!(Project::new(
            agent.clone(),
            "ok",
            None,
            Vec::new(),
            Some(" "),
            ProjectStatus::Draft,
            time()
        )
        .is_err());
        assert!(Project::new(
            agent,
            "ok",
            None,
            vec!["".into()],
            None,
            ProjectStatus::Draft,
            time()
        )
        .is_err());
    }
}
