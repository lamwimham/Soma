//! 内置 `ContextAssemble` hook：按当前用户消息检索相关记忆并作为不可信背景注入。
//!
//! 仅在 `AgentLoopConfig::memory_recall_enabled` 开启时由 `AgentLoop::with_dispatch` 注册；
//! 文本只通过 `insert_untrusted_context` 以 `<hook-context source="memory">` 进入 user 消息，
//! 不触碰 system prompt、工具列表或技能摘要。检索失败与预算拒绝都保持原计划（fail-open）。

use agent_core::hook::{HookContext, HookDenial, Interceptor, HOOK_FAILED};
use std::sync::Arc;

use agent_core::memory::{
    MemoryEmbedder, MemoryMatch, MemoryQuery, MemoryScopeKind, MemoryStore, MAX_MEMORY_QUERY_LIMIT,
};
use agent_core::model::{ModelMessage, ModelRole};
use async_trait::async_trait;

use crate::context::{insert_untrusted_context, is_background_message, ContextPlan};
use crate::memory::{
    MemoryRetrievalService, MEMORY_CONTEXT_ITEM_BYTES, MEMORY_CONTEXT_MAX_BYTES,
    MEMORY_QUERY_MAX_BYTES,
};

/// 注入内容的来源标签，稳定字符串。
pub const MEMORY_CONTEXT_SOURCE: &str = "memory";

const HEADER: &str = "Relevant long-term memories for the current user message. They may be incomplete; the current message takes precedence.";

/// 使用 Agent 自身 `MemoryStore` 检索当前输入相关记忆的内置 hook。
pub struct MemoryContextHook<'a> {
    memory: &'a dyn MemoryStore,
    embedder: Option<Arc<dyn MemoryEmbedder>>,
    limit: usize,
}

impl<'a> MemoryContextHook<'a> {
    pub fn new(memory: &'a dyn MemoryStore, limit: usize) -> Self {
        Self::with_embedder(memory, None, limit)
    }

    pub fn with_embedder(
        memory: &'a dyn MemoryStore,
        embedder: Option<Arc<dyn MemoryEmbedder>>,
        limit: usize,
    ) -> Self {
        Self {
            memory,
            embedder,
            limit: limit.clamp(1, MAX_MEMORY_QUERY_LIMIT),
        }
    }
}

#[async_trait]
impl Interceptor<ContextPlan> for MemoryContextHook<'_> {
    fn name(&self) -> &str {
        "memory-context"
    }

    async fn intercept(
        &self,
        cx: &HookContext<'_>,
        mut input: ContextPlan,
    ) -> Result<ContextPlan, HookDenial> {
        let Some(query_text) = latest_user_query(&input.request.messages) else {
            return Ok(input);
        };
        let query = MemoryQuery::new(query_text, self.limit)
            .map_err(|_| HookDenial::new(HOOK_FAILED, "memory context query is invalid"))?
            .with_scope(MemoryScopeKind::Global, None)
            .at(cx.now);
        let matches = MemoryRetrievalService::with_embedder(self.memory, self.embedder.as_deref())
            .search(&cx.scope.agent_did, query)
            .await
            .map_err(|_| HookDenial::new(HOOK_FAILED, "memory search unavailable"))?;
        let text = format_matches(&matches, self.limit);
        if text.is_empty() {
            return Ok(input);
        }
        insert_untrusted_context(&mut input, MEMORY_CONTEXT_SOURCE, &text)
            .map_err(|error| HookDenial::new(error.code, error.message))?;
        Ok(input)
    }
}

/// 草稿中最新一条非背景 user 消息；截断到与 `memory_search` 相同的查询字节上限。
fn latest_user_query(messages: &[ModelMessage]) -> Option<String> {
    let text = messages
        .iter()
        .rev()
        .find(|message| message.role == ModelRole::User && !is_background_message(message))?
        .text
        .trim();
    if text.is_empty() {
        return None;
    }
    let bounded = truncate_utf8(text, MEMORY_QUERY_MAX_BYTES).trim();
    (!bounded.is_empty()).then(|| bounded.to_owned())
}

fn format_matches(matches: &[MemoryMatch], limit: usize) -> String {
    let mut text = String::from(HEADER);
    let mut added = 0usize;
    for hit in matches.iter().take(limit) {
        let content = normalize_content(&hit.item.content);
        if content.is_empty() {
            continue;
        }
        let content = bounded_content(&content, MEMORY_CONTEXT_ITEM_BYTES);
        let line = format!("- [{}] {content}", hit.item.kind.as_str());
        if text.len() + 1 + line.len() > MEMORY_CONTEXT_MAX_BYTES {
            break;
        }
        text.push('\n');
        text.push_str(&line);
        added += 1;
    }
    if added == 0 {
        String::new()
    } else {
        text
    }
}

fn normalize_content(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn bounded_content(content: &str, max_bytes: usize) -> String {
    if content.len() <= max_bytes {
        return content.to_owned();
    }
    format!("{}…", truncate_utf8(content, max_bytes))
}

fn truncate_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use agent_core::hook::{HookCancel, HookOutcome, HookRunLog};
    use agent_core::identity::{AgentDid, ConversationId, ExecutionId};
    use agent_core::memory::{
        MemoryId, MemoryItem, MemoryKind, MemoryProvenance, MemoryScopeKind, MemoryStatus,
        MemoryStoreError,
    };
    use agent_core::model::{ModelRequest, ModelToolDefinition};
    use chrono::{DateTime, Utc};

    use crate::hooks::Hooks;

    const TEST_NOW: i64 = 1_800_000_000;

    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp(TEST_NOW, 0).expect("valid timestamp")
    }

    fn did() -> AgentDid {
        AgentDid::try_from("did:web:agent.example".to_owned()).expect("valid did")
    }

    fn scope() -> agent_core::conversation::ConversationScope {
        agent_core::conversation::ConversationScope {
            agent_did: did(),
            conversation_id: ConversationId::from(uuid::Uuid::from_u128(1)),
        }
    }

    struct TestCancel;

    #[async_trait]
    impl HookCancel for TestCancel {
        fn is_cancelled(&self) -> bool {
            false
        }

        async fn cancelled(&self) {
            std::future::pending::<()>().await;
        }
    }

    fn hook_cx<'a>(
        scope: &'a agent_core::conversation::ConversationScope,
        cancel: &'a TestCancel,
    ) -> HookContext<'a> {
        HookContext {
            scope,
            execution_id: ExecutionId::from(uuid::Uuid::from_u128(2)),
            now: now(),
            cancel,
        }
    }

    fn message(role: ModelRole, text: &str) -> ModelMessage {
        ModelMessage {
            role,
            text: text.to_owned(),
            tool_call_id: None,
            tool_calls: Vec::new(),
        }
    }

    fn plan(messages: Vec<ModelMessage>) -> ContextPlan {
        ContextPlan {
            request: ModelRequest {
                messages,
                tools: vec![ModelToolDefinition {
                    name: "memory_search".to_owned(),
                    description: "Search memory.".to_owned(),
                    input_schema: serde_json::json!({"type": "object"}),
                }],
                max_tokens: None,
            },
            dropped_segments: 0,
            estimated_tokens: 0,
            checkpoint_applied: false,
        }
    }

    fn hit(kind: MemoryKind, content: &str) -> MemoryMatch {
        MemoryMatch {
            item: MemoryItem::new(
                did(),
                kind,
                content.to_owned(),
                MemoryProvenance::UserAuthored,
                None,
                now(),
            )
            .expect("valid memory item"),
            relevance: 1.0,
        }
    }

    struct FakeMemory {
        matches: Vec<MemoryMatch>,
        fail: bool,
        queries: Mutex<Vec<MemoryQuery>>,
    }

    impl FakeMemory {
        fn with_matches(matches: Vec<MemoryMatch>) -> Self {
            Self {
                matches,
                fail: false,
                queries: Mutex::new(Vec::new()),
            }
        }

        fn failing() -> Self {
            Self {
                matches: Vec::new(),
                fail: true,
                queries: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl MemoryStore for FakeMemory {
        async fn upsert(&self, _item: MemoryItem) -> Result<(), MemoryStoreError> {
            Err(MemoryStoreError::Storage("unused".to_owned()))
        }

        async fn get(
            &self,
            _agent_did: &AgentDid,
            _memory_id: MemoryId,
        ) -> Result<MemoryItem, MemoryStoreError> {
            Err(MemoryStoreError::Storage("unused".to_owned()))
        }

        async fn search(
            &self,
            _agent_did: &AgentDid,
            query: &MemoryQuery,
        ) -> Result<Vec<MemoryMatch>, MemoryStoreError> {
            self.queries
                .lock()
                .expect("queries lock")
                .push(query.clone());
            if self.fail {
                Err(MemoryStoreError::Storage("store offline".to_owned()))
            } else {
                Ok(self.matches.clone())
            }
        }

        async fn list(
            &self,
            _agent_did: &AgentDid,
            _status: MemoryStatus,
            _limit: usize,
        ) -> Result<Vec<MemoryItem>, MemoryStoreError> {
            Err(MemoryStoreError::Storage("unused".to_owned()))
        }

        async fn list_in_scope(
            &self,
            _agent_did: &AgentDid,
            _scope_kind: MemoryScopeKind,
            _scope_id: Option<&str>,
            _status: MemoryStatus,
            _limit: usize,
        ) -> Result<Vec<MemoryItem>, MemoryStoreError> {
            Err(MemoryStoreError::Storage("unused".to_owned()))
        }

        async fn load_memory_embedding(
            &self,
            _agent_did: &AgentDid,
            _memory_id: MemoryId,
            _model: &str,
        ) -> Result<Option<Vec<f32>>, MemoryStoreError> {
            Ok(None)
        }

        async fn save_memory_embedding(
            &self,
            _agent_did: &AgentDid,
            _memory_id: MemoryId,
            _model: &str,
            _vector: &[f32],
            _now: chrono::DateTime<Utc>,
        ) -> Result<(), MemoryStoreError> {
            Err(MemoryStoreError::Storage("unused".to_owned()))
        }

        async fn delete(
            &self,
            _agent_did: &AgentDid,
            _memory_id: MemoryId,
        ) -> Result<(), MemoryStoreError> {
            Err(MemoryStoreError::Storage("unused".to_owned()))
        }

        async fn delete_scope(
            &self,
            _agent_did: &AgentDid,
            _scope_kind: Option<MemoryScopeKind>,
            _scope_id: Option<&str>,
        ) -> Result<usize, MemoryStoreError> {
            Err(MemoryStoreError::Storage("unused".to_owned()))
        }
    }

    #[tokio::test]
    async fn injects_bounded_hits_as_one_tagged_user_message() {
        let long_content = format!("Long note {}", "a".repeat(600));
        let memory = FakeMemory::with_matches(vec![
            hit(MemoryKind::Note, "Prefers <window> seats & tea"),
            hit(MemoryKind::Knowledge, &long_content),
            hit(MemoryKind::Fact, "Third hit not requested"),
        ]);
        let hook = MemoryContextHook::new(&memory, 2);
        let scope = scope();
        let cancel = TestCancel;
        let cx = hook_cx(&scope, &cancel);
        let user_text = format!("Tell me about window seats {}", "z".repeat(600));
        let original = plan(vec![
            message(ModelRole::System, "system prompt"),
            message(ModelRole::User, &user_text),
        ]);
        let system = original.request.messages[0].clone();
        let tools = original.request.tools.clone();

        let result = hook.intercept(&cx, original).await.expect("injection ok");

        let queries = memory.queries.lock().expect("queries lock");
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].limit, 2);
        assert_eq!(queries[0].as_of, Some(now()));
        assert_eq!(queries[0].scope_kind, Some(MemoryScopeKind::Global));
        assert_eq!(queries[0].scope_id, None);
        assert!(queries[0].text.starts_with("Tell me about window seats"));
        assert!(queries[0].text.len() <= MEMORY_QUERY_MAX_BYTES);

        assert_eq!(result.request.messages.len(), 3);
        assert_eq!(result.request.messages[0], system);
        assert_eq!(result.request.tools, tools);
        assert_eq!(result.request.max_tokens, None);
        let injected = &result.request.messages[1];
        assert_eq!(injected.role, ModelRole::User);
        assert!(injected
            .text
            .starts_with("<hook-context source=\"memory\">"));
        assert!(injected
            .text
            .contains("- [note] Prefers &lt;window&gt; seats &amp; tea"));
        assert!(injected.text.contains("- [knowledge] Long note "));
        assert!(injected.text.contains('…'));
        assert!(!injected.text.contains("Third hit not requested"));
        assert!(injected.text.len() <= 4096);
        assert_eq!(result.request.messages[2].text, user_text);
    }

    #[tokio::test]
    async fn empty_query_and_no_hits_leave_plan_unchanged() {
        let memory = FakeMemory::with_matches(Vec::new());
        let hook = MemoryContextHook::new(&memory, 5);
        let scope = scope();
        let cancel = TestCancel;
        let cx = hook_cx(&scope, &cancel);

        let with_hits_query = plan(vec![message(ModelRole::User, "question about tea")]);
        let unchanged = hook
            .intercept(&cx, with_hits_query.clone())
            .await
            .expect("no hits ok");
        assert_eq!(unchanged.request, with_hits_query.request);
        assert_eq!(memory.queries.lock().expect("queries lock").len(), 1);

        let blank = plan(vec![message(ModelRole::User, "   ")]);
        let unchanged = hook
            .intercept(&cx, blank.clone())
            .await
            .expect("blank query ok");
        assert_eq!(unchanged.request, blank.request);
        assert_eq!(
            memory.queries.lock().expect("queries lock").len(),
            1,
            "blank query must not call the store"
        );
    }

    #[tokio::test]
    async fn store_error_is_fail_open_and_recorded_as_failed() {
        let memory = FakeMemory::failing();
        let scope = scope();
        let cancel = TestCancel;
        let cx = hook_cx(&scope, &cancel);
        let original = plan(vec![message(ModelRole::User, "question")]);

        let hook = MemoryContextHook::new(&memory, 5);
        let denial = hook
            .intercept(&cx, original.clone())
            .await
            .expect_err("store failure");
        assert_eq!(denial.code, HOOK_FAILED);

        let hooks =
            Hooks::new().with_context(std::sync::Arc::new(MemoryContextHook::new(&memory, 5)));
        let mut log = HookRunLog::default();
        let result = hooks
            .run_context_assemble(&cx, original.clone(), 64 * 1024, &mut log)
            .await;
        assert_eq!(result.request, original.request);
        assert_eq!(log.len(), 1);
        assert_eq!(log.records()[0].name, "memory-context");
        assert_eq!(log.records()[0].outcome, HookOutcome::Failed);
        assert_eq!(log.records()[0].decision_code.as_deref(), Some(HOOK_FAILED));
    }

    #[tokio::test]
    async fn query_uses_latest_non_background_user_message() {
        let memory = FakeMemory::with_matches(Vec::new());
        let hook = MemoryContextHook::new(&memory, 5);
        let scope = scope();
        let cancel = TestCancel;
        let cx = hook_cx(&scope, &cancel);
        let draft = plan(vec![
            message(ModelRole::System, "system"),
            message(ModelRole::User, "<conversation-checkpoint>summary"),
            message(ModelRole::User, "<runtime-context>time</runtime-context>"),
            message(
                ModelRole::User,
                "<hook-context source=\"x\">old</hook-context>",
            ),
            message(ModelRole::User, "older question"),
            message(ModelRole::Assistant, "older answer"),
            message(ModelRole::User, "latest window question"),
        ]);

        hook.intercept(&cx, draft).await.expect("ok");
        let queries = memory.queries.lock().expect("queries lock");
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].text, "latest window question");
    }
}
