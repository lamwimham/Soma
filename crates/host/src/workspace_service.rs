use super::*;

impl DesktopHost {
    /// 按 Session 的 Project 归属只读列出工作区目录。
    pub async fn workspace_list_for(
        &self,
        scope: &ConversationScope,
        relative: Option<&str>,
    ) -> Result<Vec<WorkspaceEntry>, HostError> {
        let root = self.scoped_workspace_root(scope).await?;
        Ok(workspace::list_entries(&root, relative)?)
    }

    /// 按 Session 的 Project 归属解析工作区内的普通文件。
    pub async fn workspace_resolve_file_for(
        &self,
        scope: &ConversationScope,
        relative: &str,
    ) -> Result<PathBuf, HostError> {
        let root = self.scoped_workspace_root(scope).await?;
        Ok(workspace::resolve_file(&root, relative)?)
    }

    /// 按 Session 的 Project 归属只读读取工作区内的文本文件。
    pub async fn workspace_read_for(
        &self,
        scope: &ConversationScope,
        relative: &str,
    ) -> Result<WorkspaceFile, HostError> {
        let root = self.scoped_workspace_root(scope).await?;
        Ok(workspace::read_file(&root, relative)?)
    }

    async fn scoped_workspace_root(&self, scope: &ConversationScope) -> Result<PathBuf, HostError> {
        self.ensure_agent(scope)?;
        Ok(self.workspace.resolve_root(scope).await?)
    }

    pub(crate) fn ensure_agent(&self, scope: &ConversationScope) -> Result<(), HostError> {
        if scope.agent_did != self.config.agent_did {
            return Err(HostError::Denied);
        }
        Ok(())
    }
}
