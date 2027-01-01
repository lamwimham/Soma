//! Project 应用用例：创建/更新/复制/合并的结果归一化与默认项目解析。
//!
//! 命令层只传用户输入；项目状态迁移、复制命名、默认项目标记由本模块统一处理。

use std::path::PathBuf;

use agent_core::identity::ProjectId;
use agent_core::project::{Project, ProjectStatus};
use async_trait::async_trait;
use thiserror::Error;

use crate::catalog::Translator;

/// 创建或更新 Project 时的应用输入；工作区目录省略时由宿主分配唯一子目录。
#[derive(Debug, Clone)]
pub struct ProjectDraft {
    pub name: String,
    pub summary: String,
    pub aliases: Vec<String>,
    pub workspace_root: Option<PathBuf>,
    pub status: ProjectStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectOverview {
    pub projects: Vec<Project>,
    pub default_project_id: Option<ProjectId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectMutation {
    pub project: Project,
    pub default_project_id: Option<ProjectId>,
}

/// Project 领域操作端口；宿主负责工作区目录分配、校验与持久化。
#[async_trait]
pub trait ProjectOperations: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    async fn list_projects(&self) -> Result<Vec<Project>, Self::Error>;
    async fn default_project(&self) -> Result<Option<Project>, Self::Error>;
    async fn project(&self, project_id: ProjectId) -> Result<Project, Self::Error>;
    async fn create_project(&self, draft: ProjectDraft) -> Result<Project, Self::Error>;
    async fn update_project(
        &self,
        project_id: ProjectId,
        draft: ProjectDraft,
    ) -> Result<Project, Self::Error>;
    async fn delete_project(&self, project_id: ProjectId) -> Result<(), Self::Error>;
    async fn merge_projects(
        &self,
        source_id: ProjectId,
        target_id: ProjectId,
    ) -> Result<Project, Self::Error>;
}

#[derive(Debug, Error)]
pub enum ProjectUseCaseError<E: std::error::Error + Send + Sync + 'static> {
    #[error("project input is invalid")]
    InvalidInput,
    #[error(transparent)]
    Executor(E),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProjectStatusInputError {
    InvalidInput,
}

/// 解析更新命令传入的状态；省略保持原状态，非法值拒绝。
fn project_status_input(
    existing: ProjectStatus,
    status: Option<&str>,
) -> Result<ProjectStatus, ProjectStatusInputError> {
    match status {
        Some(value) => ProjectStatus::parse(value).ok_or(ProjectStatusInputError::InvalidInput),
        None => Ok(existing),
    }
}

pub struct ProjectService;

impl ProjectService {
    pub async fn overview<E: ProjectOperations>(
        ops: &E,
    ) -> Result<ProjectOverview, ProjectUseCaseError<E::Error>> {
        let projects = ops
            .list_projects()
            .await
            .map_err(ProjectUseCaseError::Executor)?;
        let default_project_id = default_project_id(ops).await?;
        Ok(ProjectOverview {
            projects,
            default_project_id,
        })
    }

    pub async fn create<E: ProjectOperations>(
        ops: &E,
        name: String,
        summary: String,
        aliases: Vec<String>,
    ) -> Result<ProjectMutation, ProjectUseCaseError<E::Error>> {
        let name = name.trim();
        if name.is_empty() {
            return Err(ProjectUseCaseError::InvalidInput);
        }
        let project = ops
            .create_project(ProjectDraft {
                name: name.to_owned(),
                summary,
                aliases,
                workspace_root: None,
                status: ProjectStatus::Active,
            })
            .await
            .map_err(ProjectUseCaseError::Executor)?;
        Ok(ProjectMutation {
            project,
            default_project_id: default_project_id(ops).await?,
        })
    }

    pub async fn update<E: ProjectOperations>(
        ops: &E,
        project_id: ProjectId,
        name: String,
        summary: Option<String>,
        aliases: Option<Vec<String>>,
        status: Option<&str>,
    ) -> Result<ProjectMutation, ProjectUseCaseError<E::Error>> {
        let existing = ops
            .project(project_id)
            .await
            .map_err(ProjectUseCaseError::Executor)?;
        let status = project_status_input(existing.status, status)
            .map_err(|ProjectStatusInputError::InvalidInput| ProjectUseCaseError::InvalidInput)?;
        let project = ops
            .update_project(
                project_id,
                ProjectDraft {
                    name,
                    summary: summary.unwrap_or(existing.summary),
                    aliases: aliases.unwrap_or(existing.aliases),
                    workspace_root: None,
                    status,
                },
            )
            .await
            .map_err(ProjectUseCaseError::Executor)?;
        Ok(ProjectMutation {
            project,
            default_project_id: default_project_id(ops).await?,
        })
    }

    pub async fn duplicate<E: ProjectOperations>(
        ops: &E,
        translator: &Translator,
        project_id: ProjectId,
    ) -> Result<ProjectMutation, ProjectUseCaseError<E::Error>> {
        let existing = ops
            .project(project_id)
            .await
            .map_err(ProjectUseCaseError::Executor)?;
        let name = translator.translate(
            "ui.project.duplicate_name",
            &[("name", existing.name.as_str())],
        );
        let project = ops
            .create_project(ProjectDraft {
                name,
                summary: existing.summary,
                aliases: existing.aliases,
                workspace_root: None,
                status: ProjectStatus::Active,
            })
            .await
            .map_err(ProjectUseCaseError::Executor)?;
        Ok(ProjectMutation {
            project,
            default_project_id: default_project_id(ops).await?,
        })
    }

    pub async fn delete<E: ProjectOperations>(
        ops: &E,
        project_id: ProjectId,
    ) -> Result<(), ProjectUseCaseError<E::Error>> {
        ops.delete_project(project_id)
            .await
            .map_err(ProjectUseCaseError::Executor)
    }

    pub async fn merge<E: ProjectOperations>(
        ops: &E,
        source_id: ProjectId,
        target_id: ProjectId,
    ) -> Result<ProjectMutation, ProjectUseCaseError<E::Error>> {
        let project = ops
            .merge_projects(source_id, target_id)
            .await
            .map_err(ProjectUseCaseError::Executor)?;
        Ok(ProjectMutation {
            project,
            default_project_id: default_project_id(ops).await?,
        })
    }
}

async fn default_project_id<E: ProjectOperations>(
    ops: &E,
) -> Result<Option<ProjectId>, ProjectUseCaseError<E::Error>> {
    Ok(ops
        .default_project()
        .await
        .map_err(ProjectUseCaseError::Executor)?
        .map(|project| project.project_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_core::identity::AgentDid;
    use chrono::{TimeZone, Utc};
    use std::sync::Mutex;

    fn project(name: &str, status: ProjectStatus, default: bool) -> Project {
        let now = Utc.timestamp_opt(1_800_000_000, 0).unwrap();
        let mut project = Project::new(
            AgentDid::try_from("did:web:agent.example".to_owned()).unwrap(),
            name,
            None,
            Vec::new(),
            None,
            status,
            now,
        )
        .unwrap();
        project.project_id = ProjectId::from(uuid::Uuid::from_u128(if default { 1 } else { 2 }));
        project
    }

    #[derive(Debug, Error)]
    #[error("fake project error")]
    struct FakeError;

    #[derive(Default)]
    struct FakeProjects {
        projects: Mutex<Vec<Project>>,
        default_id: Mutex<Option<ProjectId>>,
        deletes: Mutex<usize>,
    }

    #[async_trait]
    impl ProjectOperations for FakeProjects {
        type Error = FakeError;

        async fn list_projects(&self) -> Result<Vec<Project>, Self::Error> {
            Ok(self.projects.lock().unwrap().clone())
        }

        async fn default_project(&self) -> Result<Option<Project>, Self::Error> {
            let default_id = *self.default_id.lock().unwrap();
            Ok(self
                .projects
                .lock()
                .unwrap()
                .iter()
                .find(|project| Some(project.project_id) == default_id)
                .cloned())
        }

        async fn project(&self, project_id: ProjectId) -> Result<Project, Self::Error> {
            self.projects
                .lock()
                .unwrap()
                .iter()
                .find(|project| project.project_id == project_id)
                .cloned()
                .ok_or(FakeError)
        }

        async fn create_project(&self, mut draft: ProjectDraft) -> Result<Project, Self::Error> {
            let mut project = project(&draft.name, draft.status, false);
            project.summary = draft.summary;
            project.aliases = std::mem::take(&mut draft.aliases);
            self.projects.lock().unwrap().push(project.clone());
            Ok(project)
        }

        async fn update_project(
            &self,
            project_id: ProjectId,
            draft: ProjectDraft,
        ) -> Result<Project, Self::Error> {
            let mut projects = self.projects.lock().unwrap();
            let project = projects
                .iter_mut()
                .find(|project| project.project_id == project_id)
                .ok_or(FakeError)?;
            project.name = draft.name;
            project.summary = draft.summary;
            project.aliases = draft.aliases;
            project.status = draft.status;
            Ok(project.clone())
        }

        async fn delete_project(&self, _project_id: ProjectId) -> Result<(), Self::Error> {
            *self.deletes.lock().unwrap() += 1;
            Ok(())
        }

        async fn merge_projects(
            &self,
            _source_id: ProjectId,
            target_id: ProjectId,
        ) -> Result<Project, Self::Error> {
            self.project(target_id).await
        }
    }

    #[test]
    fn project_status_input_maps_explicit_values_and_keeps_existing() {
        assert_eq!(
            project_status_input(ProjectStatus::Active, Some("draft")),
            Ok(ProjectStatus::Draft)
        );
        assert_eq!(
            project_status_input(ProjectStatus::Draft, Some("archived")),
            Ok(ProjectStatus::Archived)
        );
        assert_eq!(
            project_status_input(ProjectStatus::Archived, Some("active")),
            Ok(ProjectStatus::Active)
        );
        assert_eq!(
            project_status_input(ProjectStatus::Active, None),
            Ok(ProjectStatus::Active)
        );
        assert_eq!(
            project_status_input(ProjectStatus::Active, Some("bogus")),
            Err(ProjectStatusInputError::InvalidInput)
        );
    }

    #[tokio::test]
    async fn overview_create_update_duplicate_and_merge_resolve_default_project_once() {
        let default = project("Default", ProjectStatus::Active, true);
        let default_id = default.project_id;
        let ops = FakeProjects {
            projects: Mutex::new(vec![default.clone()]),
            default_id: Mutex::new(Some(default_id)),
            deletes: Mutex::new(0),
        };

        let overview = ProjectService::overview(&ops).await.unwrap();
        assert_eq!(overview.default_project_id, Some(default_id));
        assert_eq!(overview.projects.len(), 1);

        let created = ProjectService::create(
            &ops,
            " Trip ".to_owned(),
            "summary".to_owned(),
            vec!["jp".to_owned()],
        )
        .await
        .unwrap();
        assert_eq!(created.project.name, "Trip");
        assert_eq!(created.default_project_id, Some(default_id));
        assert_eq!(
            ProjectService::create(&ops, "  ".to_owned(), String::new(), Vec::new())
                .await
                .unwrap_err()
                .to_string(),
            "project input is invalid"
        );

        let updated = ProjectService::update(
            &ops,
            created.project.project_id,
            "Renamed".to_owned(),
            None,
            None,
            Some("draft"),
        )
        .await
        .unwrap();
        assert_eq!(updated.project.status, ProjectStatus::Draft);
        assert_eq!(updated.default_project_id, Some(default_id));
        assert!(ProjectService::update(
            &ops,
            created.project.project_id,
            "Renamed".to_owned(),
            None,
            None,
            Some("bogus"),
        )
        .await
        .is_err());

        let duplicated =
            ProjectService::duplicate(&ops, &Translator::default(), created.project.project_id)
                .await
                .unwrap();
        assert_eq!(duplicated.project.name, "Renamed copy");

        let merged = ProjectService::merge(&ops, created.project.project_id, default_id)
            .await
            .unwrap();
        assert_eq!(merged.project.project_id, default_id);
        assert_eq!(merged.default_project_id, Some(default_id));
        ProjectService::delete(&ops, default_id).await.unwrap();
        assert_eq!(*ops.deletes.lock().unwrap(), 1);
    }
}
