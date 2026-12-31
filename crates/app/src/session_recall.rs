use agent_core::conversation::ConversationStoreError;
use agent_core::identity::{AgentDid, ConversationId};
use agent_core::recall::{SessionEntry, SessionRecallStore, SessionSearchHit, SessionSearchQuery};
use uuid::Uuid;

/// 会话回忆用例：host 工具和后续客户端都通过该端口读取提交历史。
pub struct SessionRecallService<'a> {
    store: &'a dyn SessionRecallStore,
}

impl<'a> SessionRecallService<'a> {
    pub fn new(store: &'a dyn SessionRecallStore) -> Self {
        Self { store }
    }

    pub async fn search(
        &self,
        agent_did: &AgentDid,
        query: SessionSearchQuery,
    ) -> Result<Vec<SessionSearchHit>, ConversationStoreError> {
        query.validate()?;
        self.store.search_sessions(agent_did, query).await
    }

    pub async fn entry(
        &self,
        agent_did: &AgentDid,
        conversation_id: ConversationId,
        message_id: Option<i64>,
        checkpoint_id: Option<Uuid>,
    ) -> Result<SessionEntry, ConversationStoreError> {
        self.store
            .session_entry(agent_did, conversation_id, message_id, checkpoint_id)
            .await
    }
}
