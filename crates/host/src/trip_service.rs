use super::*;

impl DesktopHost {
    pub async fn list_trips(&self, limit: usize) -> Result<Vec<Trip>, HostError> {
        let limit = limit.clamp(1, MAX_TRIP_QUERY_LIMIT);
        let service = TripService::new(&self.store, &self.store);
        Ok(service.list_trips(&self.config.agent_did, limit).await?)
    }

    pub async fn trip_dossier(
        &self,
        trip_id: TripId,
        limit: usize,
    ) -> Result<TripDossier, HostError> {
        let limit = limit.clamp(1, MAX_TRIP_QUERY_LIMIT);
        Ok(trips::load_dossier(&self.store, &self.config.agent_did, trip_id, limit).await?)
    }

    /// 桌面 IPC 的 typed 行程写入入口，与模型工具共享同一 `TripService::apply_operation` 用例。
    pub async fn apply_trip_operation(
        &self,
        operation: TripOperation,
    ) -> Result<TripOperationResult, HostError> {
        let now = self.now()?;
        let service = TripService::new(&self.store, &self.store);
        Ok(service
            .apply_operation(self.config.agent_did.clone(), now, operation)
            .await?)
    }
}
