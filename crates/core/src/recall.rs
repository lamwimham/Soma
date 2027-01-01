use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::conversation::ConversationStoreError;
use crate::identity::{AgentDid, ConversationId, ProjectId};

pub const MAX_SESSION_SEARCH_LIMIT: usize = 20;
pub const MAX_SESSION_QUERY_BYTES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionHitKind {
    Message,
    Checkpoint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSearchQuery {
    pub text: String,
    pub limit: usize,
    pub conversation_id: Option<ConversationId>,
    pub project_id: Option<ProjectId>,
}

impl SessionSearchQuery {
    pub fn validate(&self) -> Result<(), ConversationStoreError> {
        let text = self.text.trim();
        if text.is_empty() || text.len() > MAX_SESSION_QUERY_BYTES {
            return Err(ConversationStoreError::InvalidInput);
        }
        if !(1..=MAX_SESSION_SEARCH_LIMIT).contains(&self.limit) {
            return Err(ConversationStoreError::InvalidInput);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSearchHit {
    pub kind: SessionHitKind,
    pub conversation_id: ConversationId,
    pub message_id: Option<i64>,
    pub checkpoint_id: Option<Uuid>,
    pub role: Option<String>,
    pub snippet: String,
    pub created_at: DateTime<Utc>,
    pub shadowed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEntry {
    pub kind: SessionHitKind,
    pub conversation_id: ConversationId,
    pub message_id: Option<i64>,
    pub checkpoint_id: Option<Uuid>,
    pub role: Option<String>,
    pub content: String,
    pub created_at: DateTime<Utc>,
    pub shadowed: bool,
}

/// 只读 episodic 回忆端口：已提交消息与压缩摘要的检索与引用读取。
#[async_trait]
pub trait SessionRecallStore: Send + Sync {
    async fn search_sessions(
        &self,
        agent_did: &AgentDid,
        query: SessionSearchQuery,
    ) -> Result<Vec<SessionSearchHit>, ConversationStoreError>;
    async fn session_entry(
        &self,
        agent_did: &AgentDid,
        conversation_id: ConversationId,
        message_id: Option<i64>,
        checkpoint_id: Option<Uuid>,
    ) -> Result<SessionEntry, ConversationStoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_session_search_query_bounds() {
        let valid = SessionSearchQuery {
            text: "Kyoto".to_owned(),
            limit: 5,
            conversation_id: None,
            project_id: None,
        };
        assert!(valid.validate().is_ok());
        for query in [
            SessionSearchQuery {
                text: "  ".to_owned(),
                ..valid.clone()
            },
            SessionSearchQuery {
                text: "a".repeat(MAX_SESSION_QUERY_BYTES + 1),
                ..valid.clone()
            },
            SessionSearchQuery {
                limit: 0,
                ..valid.clone()
            },
            SessionSearchQuery {
                limit: MAX_SESSION_SEARCH_LIMIT + 1,
                ..valid
            },
        ] {
            assert_eq!(query.validate(), Err(ConversationStoreError::InvalidInput));
        }
    }
}
