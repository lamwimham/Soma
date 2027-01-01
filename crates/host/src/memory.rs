use super::*;

impl DesktopHost {
    pub async fn capture_memory(&self, mut draft: MemoryDraft) -> Result<MemoryItem, HostError> {
        if draft.agent_did != self.config.agent_did {
            return Err(HostError::Denied);
        }
        draft.now = self.now()?;
        Ok(MemoryService::new(&self.store).capture(draft).await?)
    }

    pub async fn search_memory(
        &self,
        mut query: MemoryQuery,
    ) -> Result<Vec<MemoryMatch>, HostError> {
        if query.as_of.is_none() {
            query.as_of = Some(self.now()?);
        }
        Ok(MemoryRetrievalService::with_embedder(
            &self.store,
            self.config.loop_config.memory_embedder.as_deref(),
        )
        .search(&self.config.agent_did, query)
        .await?)
    }

    pub async fn memory_scope_options(&self) -> Result<Vec<MemoryScopeOption>, HostError> {
        let mut options = vec![
            MemoryScopeOption {
                scope_kind: None,
                scope_id: None,
                name: None,
            },
            MemoryScopeOption {
                scope_kind: Some(MemoryScopeKind::Global),
                scope_id: None,
                name: None,
            },
        ];
        for project in self.store.list_projects(&self.config.agent_did).await? {
            options.push(MemoryScopeOption {
                scope_kind: Some(MemoryScopeKind::Project),
                scope_id: Some(Uuid::from(project.project_id).to_string()),
                name: Some(project.name),
            });
        }
        let trips = TripService::new(&self.store, &self.store)
            .list_trips(&self.config.agent_did, MAX_TRIP_LIST_LIMIT)
            .await?;
        for trip in trips {
            options.push(MemoryScopeOption {
                scope_kind: Some(MemoryScopeKind::Trip),
                scope_id: Some(Uuid::from(trip.trip_id).to_string()),
                name: Some(trip.title),
            });
        }
        Ok(options)
    }

    pub async fn list_memory_candidates(&self, limit: usize) -> Result<Vec<MemoryItem>, HostError> {
        Ok(MemoryService::new(&self.store)
            .list_candidates(&self.config.agent_did, limit)
            .await?)
    }

    pub async fn confirm_memory(&self, memory_id: MemoryId) -> Result<MemoryItem, HostError> {
        let now = self.now()?;
        Ok(MemoryService::new(&self.store)
            .confirm(&self.config.agent_did, memory_id, now)
            .await?)
    }

    pub async fn dismiss_memory(&self, memory_id: MemoryId) -> Result<MemoryItem, HostError> {
        let now = self.now()?;
        Ok(MemoryService::new(&self.store)
            .dismiss(&self.config.agent_did, memory_id, now)
            .await?)
    }

    pub async fn inspect_memory(&self, memory_id: MemoryId) -> Result<MemoryItem, HostError> {
        Ok(MemoryService::new(&self.store)
            .inspect(&self.config.agent_did, memory_id)
            .await?)
    }

    pub async fn update_memory(
        &self,
        memory_id: MemoryId,
        content: String,
        sensitivity: MemorySensitivity,
    ) -> Result<MemoryItem, HostError> {
        let now = self.now()?;
        Ok(MemoryService::new(&self.store)
            .update(&self.config.agent_did, memory_id, content, sensitivity, now)
            .await?)
    }

    pub async fn delete_memory(&self, memory_id: MemoryId) -> Result<(), HostError> {
        Ok(MemoryService::new(&self.store)
            .delete(&self.config.agent_did, memory_id)
            .await?)
    }

    pub async fn export_memory(
        &self,
        scope_kind: Option<MemoryScopeKind>,
        scope_id: Option<String>,
        limit: usize,
    ) -> Result<Vec<MemoryItem>, HostError> {
        Ok(MemoryService::new(&self.store)
            .export_scope(
                &self.config.agent_did,
                scope_kind,
                scope_id.as_deref(),
                limit.clamp(1, 100),
            )
            .await?)
    }

    pub async fn forget_memory(
        &self,
        scope_kind: Option<MemoryScopeKind>,
        scope_id: Option<String>,
    ) -> Result<usize, HostError> {
        Ok(MemoryService::new(&self.store)
            .forget_scope(&self.config.agent_did, scope_kind, scope_id.as_deref())
            .await?)
    }
}
