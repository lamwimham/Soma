use super::*;

impl DesktopHost {
    pub async fn projects(&self) -> Result<Vec<Project>, HostError> {
        Ok(self.store.list_projects(&self.config.agent_did).await?)
    }

    pub async fn project(&self, project_id: ProjectId) -> Result<Project, HostError> {
        Ok(self
            .store
            .get_project(&self.config.agent_did, project_id)
            .await?)
    }

    pub async fn default_project(&self) -> Result<Option<Project>, HostError> {
        Ok(self.store.default_project(&self.config.agent_did).await?)
    }

    /// 为 Project（或 Inbox）取得/创建一个 Lead Session；归档项目拒绝新会话。
    pub async fn ensure_lead_session(
        &self,
        project_id: Option<ProjectId>,
    ) -> Result<ConversationScope, HostError> {
        let now = self.now()?;
        let filter = match project_id {
            Some(project_id) => {
                let project = self
                    .store
                    .get_project(&self.config.agent_did, project_id)
                    .await?;
                if project.status == ProjectStatus::Archived {
                    return Err(ProjectStoreError::Archived.into());
                }
                SessionFilter::Project(project_id)
            }
            None => SessionFilter::Inbox,
        };
        let sessions = self
            .store
            .list_sessions(&self.config.agent_did, filter)
            .await?;
        if let Some(session) = sessions
            .into_iter()
            .find(|session| session.role == SessionRole::Lead)
        {
            return Ok(ConversationScope {
                agent_did: self.config.agent_did.clone(),
                conversation_id: session.conversation_id,
            });
        }
        let scope = ConversationScope {
            agent_did: self.config.agent_did.clone(),
            conversation_id: ConversationId::from(Uuid::now_v7()),
        };
        self.store
            .assign_session(&scope, project_id, SessionRole::Lead, now)
            .await?;
        Ok(scope)
    }

    /// 把 source 项目的 Session 迁移到 target 并归档 source；不移动磁盘文件。
    pub async fn merge_projects(
        &self,
        source_id: ProjectId,
        target_id: ProjectId,
    ) -> Result<Project, HostError> {
        if source_id == target_id {
            return Err(ProjectStoreError::InvalidInput.into());
        }
        let now = self.now()?;
        self.store
            .get_project(&self.config.agent_did, source_id)
            .await?;
        let target = self
            .store
            .get_project(&self.config.agent_did, target_id)
            .await?;
        if target.status == ProjectStatus::Archived {
            return Err(ProjectStoreError::Archived.into());
        }
        if self
            .store
            .default_project(&self.config.agent_did)
            .await?
            .is_some_and(|project| project.project_id == source_id)
        {
            return Err(ProjectStoreError::InvalidInput.into());
        }
        Ok(self
            .store
            .merge_project(&self.config.agent_did, source_id, target_id, now)
            .await?)
    }

    pub async fn create_project(&self, draft: ProjectDraft) -> Result<Project, HostError> {
        let now = self.now()?;
        let mut project = Project::new(
            self.config.agent_did.clone(),
            draft.name,
            Some(draft.summary.as_str()),
            draft.aliases,
            None,
            draft.status,
            now,
        )?;
        let root = match draft.workspace_root.as_deref() {
            Some(path) => workspace::validate_existing_root(path)?,
            None => workspace::managed_project_root(
                &self.config.conversation_database,
                project.project_id,
            )?,
        };
        let projects = self.store.list_projects(&self.config.agent_did).await?;
        workspace::validate_no_overlap(&root, &projects, None)?;
        project.workspace_root = Some(root.to_str().ok_or(WorkspaceError::InvalidPath)?.to_owned());
        project.validate()?;
        Ok(self.store.create_project(project).await?)
    }

    pub async fn update_project(
        &self,
        project_id: ProjectId,
        draft: ProjectDraft,
    ) -> Result<Project, HostError> {
        let now = self.now()?;
        let existing = self
            .store
            .get_project(&self.config.agent_did, project_id)
            .await?;
        let mut project = Project {
            project_id: existing.project_id,
            agent_did: existing.agent_did,
            name: draft.name.trim().to_owned(),
            aliases: draft
                .aliases
                .into_iter()
                .map(|alias| alias.trim().to_owned())
                .collect(),
            summary: draft.summary.trim().to_owned(),
            workspace_root: existing.workspace_root.clone(),
            status: draft.status,
            created_at: existing.created_at,
            updated_at: now,
        };
        let root = match draft.workspace_root.as_deref() {
            Some(path) => Some(workspace::validate_existing_root(path)?),
            None if project.workspace_root.is_none() => Some(workspace::managed_project_root(
                &self.config.conversation_database,
                project_id,
            )?),
            None => None,
        };
        if let Some(root) = root {
            let projects = self.store.list_projects(&self.config.agent_did).await?;
            workspace::validate_no_overlap(&root, &projects, Some(project_id))?;
            project.workspace_root =
                Some(root.to_str().ok_or(WorkspaceError::InvalidPath)?.to_owned());
        }
        project.validate()?;
        Ok(self.store.update_project(project).await?)
    }

    /// 删除项目记录并将其 Session 解绑到 Inbox；保留磁盘上的工作区文件。
    pub async fn delete_project(&self, project_id: ProjectId) -> Result<(), HostError> {
        let now = self.now()?;
        Ok(self
            .store
            .delete_project(&self.config.agent_did, project_id, now)
            .await?)
    }

    pub async fn assign_session(
        &self,
        scope: &ConversationScope,
        project_id: Option<ProjectId>,
        role: SessionRole,
    ) -> Result<(), HostError> {
        self.ensure_agent(scope)?;
        let now = self.now()?;
        Ok(self
            .store
            .assign_session(scope, project_id, role, now)
            .await?)
    }

    pub async fn session_assignment(
        &self,
        scope: &ConversationScope,
    ) -> Result<Option<SessionAssignment>, HostError> {
        self.ensure_agent(scope)?;
        Ok(self.store.session_assignment(scope).await?)
    }

    pub async fn sessions(&self, filter: SessionFilter) -> Result<Vec<SessionSummary>, HostError> {
        Ok(self
            .store
            .list_sessions(&self.config.agent_did, filter)
            .await?)
    }
}
