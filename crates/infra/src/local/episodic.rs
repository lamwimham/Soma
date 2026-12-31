use std::cmp::Reverse;

use agent_core::conversation::ConversationStoreError;
use agent_core::identity::{AgentDid, ConversationId, ProjectId};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use uuid::Uuid;

use super::memory::fts_query;
use super::SqliteAgentStore;

pub const MAX_SESSION_SEARCH_LIMIT: usize = 20;
const MAX_QUERY_BYTES: usize = 512;
const MAX_SNIPPET_CHARS: usize = 240;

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

impl SqliteAgentStore {
    pub async fn search_sessions(
        &self,
        agent_did: &AgentDid,
        query: SessionSearchQuery,
    ) -> Result<Vec<SessionSearchHit>, ConversationStoreError> {
        validate_query(&query)?;
        let agent_did = agent_did.clone();
        self.read(
            || ConversationStoreError::Unavailable,
            move |connection| {
                let text = query.text.trim().to_owned();
                let fts = fts_query(&text);
                let conversation_id = query.conversation_id.map(|id| Uuid::from(id).to_string());
                let project_id = query.project_id.map(|id| Uuid::from(id).to_string());
                let mut hits = search_messages(
                    connection,
                    &agent_did,
                    &text,
                    fts.as_deref(),
                    conversation_id.as_deref(),
                    project_id.as_deref(),
                )?;
                hits.extend(search_checkpoints(
                    connection,
                    &agent_did,
                    &text,
                    fts.as_deref(),
                    conversation_id.as_deref(),
                    project_id.as_deref(),
                )?);
                hits.sort_by_key(|hit| {
                    (
                        Reverse(hit.created_at),
                        match hit.kind {
                            SessionHitKind::Message => 0u8,
                            SessionHitKind::Checkpoint => 1u8,
                        },
                        Reverse(hit.message_id.unwrap_or_default()),
                        Reverse(
                            hit.checkpoint_id
                                .map(|id| id.to_string())
                                .unwrap_or_default(),
                        ),
                    )
                });
                hits.truncate(query.limit);
                Ok(hits)
            },
        )
        .await
    }

    pub async fn session_entry(
        &self,
        agent_did: &AgentDid,
        conversation_id: ConversationId,
        message_id: Option<i64>,
        checkpoint_id: Option<Uuid>,
    ) -> Result<SessionEntry, ConversationStoreError> {
        if message_id.is_some() == checkpoint_id.is_some() {
            return Err(ConversationStoreError::InvalidInput);
        }
        let agent_did = agent_did.clone();
        let conversation_id = Uuid::from(conversation_id).to_string();
        self.read(
            || ConversationStoreError::Unavailable,
            move |connection| {
                if let Some(message_id) = message_id {
                    let row = connection
                        .query_row(
                            "SELECT m.conversation_id, m.role, m.text, m.created_at,
                                EXISTS(
                                    SELECT 1 FROM compaction_checkpoints cp
                                    WHERE cp.agent_did = m.agent_did
                                      AND cp.conversation_id = m.conversation_id
                                      AND m.message_id BETWEEN cp.shadowed_from_message_id
                                                           AND cp.shadowed_to_message_id
                                )
                         FROM conversation_messages m
                         WHERE m.agent_did = ?1 AND m.conversation_id = ?2 AND m.message_id = ?3",
                            params![agent_did.as_str(), conversation_id, message_id],
                            |row| {
                                Ok((
                                    row.get::<_, String>(0)?,
                                    row.get::<_, String>(1)?,
                                    row.get::<_, Option<String>>(2)?,
                                    row.get::<_, String>(3)?,
                                    row.get::<_, bool>(4)?,
                                ))
                            },
                        )
                        .optional()
                        .map_err(|_| ConversationStoreError::Unavailable)?
                        .ok_or(ConversationStoreError::NotFound)?;
                    let created_at = parse_time(&row.3)?;
                    return Ok(SessionEntry {
                        kind: SessionHitKind::Message,
                        conversation_id: parse_id(&row.0)?,
                        message_id: Some(message_id),
                        checkpoint_id: None,
                        role: Some(row.1),
                        content: row.2.unwrap_or_default(),
                        created_at,
                        shadowed: row.4,
                    });
                }
                let checkpoint_id = checkpoint_id.expect("one reference was validated");
                let row = connection
                    .query_row(
                        "SELECT conversation_id, summary, created_at
                     FROM compaction_checkpoints
                     WHERE agent_did = ?1 AND conversation_id = ?2 AND checkpoint_id = ?3",
                        params![
                            agent_did.as_str(),
                            conversation_id,
                            checkpoint_id.to_string()
                        ],
                        |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, String>(2)?,
                            ))
                        },
                    )
                    .optional()
                    .map_err(|_| ConversationStoreError::Unavailable)?
                    .ok_or(ConversationStoreError::NotFound)?;
                Ok(SessionEntry {
                    kind: SessionHitKind::Checkpoint,
                    conversation_id: parse_id(&row.0)?,
                    message_id: None,
                    checkpoint_id: Some(checkpoint_id),
                    role: None,
                    content: row.1,
                    created_at: parse_time(&row.2)?,
                    shadowed: false,
                })
            },
        )
        .await
    }
}

fn validate_query(query: &SessionSearchQuery) -> Result<(), ConversationStoreError> {
    let text = query.text.trim();
    if text.is_empty() || text.len() > MAX_QUERY_BYTES {
        return Err(ConversationStoreError::InvalidInput);
    }
    if !(1..=MAX_SESSION_SEARCH_LIMIT).contains(&query.limit) {
        return Err(ConversationStoreError::InvalidInput);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn search_messages(
    connection: &Connection,
    agent_did: &AgentDid,
    text: &str,
    fts: Option<&str>,
    conversation_id: Option<&str>,
    project_id: Option<&str>,
) -> Result<Vec<SessionSearchHit>, ConversationStoreError> {
    let filter = "FROM conversation_messages m
        JOIN conversations c ON c.agent_did = m.agent_did AND c.conversation_id = m.conversation_id
        WHERE m.agent_did = ?1
          AND m.text IS NOT NULL AND length(trim(m.text)) > 0
          AND (?2 IS NULL OR m.conversation_id = ?2)
          AND (?3 IS NULL OR c.project_id = ?3)";
    let condition = if fts.is_some() {
        "AND (m.message_id IN (SELECT rowid FROM session_fts WHERE session_fts MATCH ?4)
              OR instr(lower(m.text), lower(?5)) > 0)"
    } else {
        "AND instr(lower(m.text), lower(?5)) > 0"
    };
    let sql = format!(
        "SELECT m.message_id, m.conversation_id, m.role, m.text, m.created_at,
                EXISTS(
                    SELECT 1 FROM compaction_checkpoints cp
                    WHERE cp.agent_did = m.agent_did
                      AND cp.conversation_id = m.conversation_id
                      AND m.message_id BETWEEN cp.shadowed_from_message_id
                                           AND cp.shadowed_to_message_id
                ) {filter} {condition}
         ORDER BY m.created_at DESC, m.message_id DESC"
    );
    let mut stmt = connection
        .prepare_cached(&sql)
        .map_err(|_| ConversationStoreError::Unavailable)?;
    let mut rows = stmt
        .query(params![
            agent_did.as_str(),
            conversation_id,
            project_id,
            fts.unwrap_or(""),
            text
        ])
        .map_err(|_| ConversationStoreError::Unavailable)?;
    let mut hits = Vec::new();
    while let Some(row) = rows
        .next()
        .map_err(|_| ConversationStoreError::Unavailable)?
    {
        let message_id: i64 = row
            .get(0)
            .map_err(|_| ConversationStoreError::Unavailable)?;
        let conversation_id: String = row
            .get(1)
            .map_err(|_| ConversationStoreError::Unavailable)?;
        let role: String = row
            .get(2)
            .map_err(|_| ConversationStoreError::Unavailable)?;
        let content: String = row
            .get(3)
            .map_err(|_| ConversationStoreError::Unavailable)?;
        let created_at: String = row
            .get(4)
            .map_err(|_| ConversationStoreError::Unavailable)?;
        let shadowed: bool = row
            .get(5)
            .map_err(|_| ConversationStoreError::Unavailable)?;
        hits.push(SessionSearchHit {
            kind: SessionHitKind::Message,
            conversation_id: parse_id(&conversation_id)?,
            message_id: Some(message_id),
            checkpoint_id: None,
            role: Some(role),
            snippet: snippet(&content, text),
            created_at: parse_time(&created_at)?,
            shadowed,
        });
    }
    Ok(hits)
}

fn search_checkpoints(
    connection: &Connection,
    agent_did: &AgentDid,
    text: &str,
    fts: Option<&str>,
    conversation_id: Option<&str>,
    project_id: Option<&str>,
) -> Result<Vec<SessionSearchHit>, ConversationStoreError> {
    let filter = "FROM compaction_checkpoints cp
        JOIN conversations c ON c.agent_did = cp.agent_did AND c.conversation_id = cp.conversation_id
        WHERE cp.agent_did = ?1
          AND (?2 IS NULL OR cp.conversation_id = ?2)
          AND (?3 IS NULL OR c.project_id = ?3)";
    let condition = if fts.is_some() {
        "AND (-cp.seq IN (SELECT rowid FROM session_fts WHERE session_fts MATCH ?4)
              OR instr(lower(cp.summary), lower(?5)) > 0)"
    } else {
        "AND instr(lower(cp.summary), lower(?5)) > 0"
    };
    let sql = format!(
        "SELECT cp.checkpoint_id, cp.conversation_id, cp.summary, cp.created_at
         {filter} {condition}
         ORDER BY cp.created_at DESC, cp.seq DESC"
    );
    let mut stmt = connection
        .prepare_cached(&sql)
        .map_err(|_| ConversationStoreError::Unavailable)?;
    let mut rows = stmt
        .query(params![
            agent_did.as_str(),
            conversation_id,
            project_id,
            fts.unwrap_or(""),
            text
        ])
        .map_err(|_| ConversationStoreError::Unavailable)?;
    let mut hits = Vec::new();
    while let Some(row) = rows
        .next()
        .map_err(|_| ConversationStoreError::Unavailable)?
    {
        let checkpoint_id: String = row
            .get(0)
            .map_err(|_| ConversationStoreError::Unavailable)?;
        let conversation_id: String = row
            .get(1)
            .map_err(|_| ConversationStoreError::Unavailable)?;
        let summary: String = row
            .get(2)
            .map_err(|_| ConversationStoreError::Unavailable)?;
        let created_at: String = row
            .get(3)
            .map_err(|_| ConversationStoreError::Unavailable)?;
        let checkpoint_id =
            Uuid::parse_str(&checkpoint_id).map_err(|_| ConversationStoreError::Unavailable)?;
        hits.push(SessionSearchHit {
            kind: SessionHitKind::Checkpoint,
            conversation_id: parse_id(&conversation_id)?,
            message_id: None,
            checkpoint_id: Some(checkpoint_id),
            role: None,
            snippet: snippet(&summary, text),
            created_at: parse_time(&created_at)?,
            shadowed: false,
        });
    }
    Ok(hits)
}

fn snippet(content: &str, needle: &str) -> String {
    let collapsed = content.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_SNIPPET_CHARS {
        return collapsed;
    }
    let lowered = collapsed.to_lowercase();
    let needle_lower = needle.to_lowercase();
    let match_byte = lowered
        .find(&needle_lower)
        .filter(|byte| collapsed.is_char_boundary(*byte))
        .unwrap_or(0);
    let match_char = collapsed[..match_byte].chars().count();
    let start_char = match_char.saturating_sub(60);
    let text = collapsed
        .chars()
        .skip(start_char)
        .take(MAX_SNIPPET_CHARS)
        .collect::<String>();
    let mut result = String::new();
    if start_char > 0 {
        result.push('…');
    }
    result.push_str(&text);
    if collapsed.chars().count() > start_char + MAX_SNIPPET_CHARS {
        result.push('…');
    }
    result
}

fn parse_id(value: &str) -> Result<ConversationId, ConversationStoreError> {
    Uuid::parse_str(value)
        .map(ConversationId::from)
        .map_err(|_| ConversationStoreError::Unavailable)
}

fn parse_time(value: &str) -> Result<DateTime<Utc>, ConversationStoreError> {
    DateTime::parse_from_rfc3339(value)
        .map(|time| time.with_timezone(&Utc))
        .map_err(|_| ConversationStoreError::Unavailable)
}
