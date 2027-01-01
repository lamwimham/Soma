//! Tauri IPC 命令：只做输入校验、用例调用与展示数据映射。

pub(crate) use std::collections::{BTreeMap, HashSet};
pub(crate) use std::ffi::OsString;
pub(crate) use std::path::{Path, PathBuf};
pub(crate) use std::process::Command;
pub(crate) use std::sync::Arc;

pub(crate) use agent_app::agent::AgentLoopError;
pub(crate) use agent_app::catalog::{CatalogError, Translator};
pub(crate) use agent_app::memory::{MemoryDraft, MemoryServiceError};
pub(crate) use agent_app::session::{
    RetryError, SessionError, SessionService, SessionTarget, TargetError,
};
pub(crate) use agent_app::skill::{SkillLoadError, SkillResolveError};
pub(crate) use agent_app::trip::{TripOperation, DEFAULT_TRIP_QUERY_LIMIT, MAX_TRIP_QUERY_LIMIT};
pub(crate) use agent_core::conversation::{
    assistant_blocks, AssistantBlock, CompactionCheckpoint, ConversationMessage, ConversationScope,
    ConversationStoreError, DispatchRecord, ExecutionState, ExecutionStop, MessageBody,
    ToolCallRecord, ToolOutcome, TurnInput,
};
pub(crate) use agent_core::hook::HookRunRecord;
pub(crate) use agent_core::identity::{ExecutionId, ProjectId, QuestionBatchId, QuestionId};
pub(crate) use agent_core::mcp::{McpConnectionState, McpServerCatalog, McpServerId};
pub(crate) use agent_core::memory::{
    MemoryId, MemoryItem, MemoryKind, MemoryProvenance, MemoryQuery, MemoryScopeKind,
    MemorySensitivity, MemoryStoreError,
};
pub(crate) use agent_core::model::{ModelProviderError, ModelStreamObserver};
pub(crate) use agent_core::project::{Project, ProjectStoreError};
pub(crate) use agent_core::question::{
    QuestionAnswer, QuestionReplyOutcome, QuestionResolution, QuestionStoreError, UserQuestion,
};
pub(crate) use agent_core::question_batch::{
    BatchAnswer, BatchAnswers, BatchQuestion, BatchStatus, QuestionBatch,
};
pub(crate) use agent_core::security::PermissionMode;
pub(crate) use agent_core::skill::{SkillId, SkillScope};
pub(crate) use agent_core::trip::{Trip, TripId};
pub(crate) use agent_host::{
    trip_error_ipc, DesktopHost, HostError, TerminalError, TerminalSnapshot, TripContract,
    TripDossier,
};
pub(crate) use agent_infra::mcp::{
    McpLoadedRemoteSkill, McpPromptResult, McpRemoteSkill, McpRemoteSkillFileContent,
    McpResourceContent, McpResourceItem,
};
pub(crate) use serde::{Deserialize, Serialize};
pub(crate) use tauri::{Emitter, Manager, State, WebviewWindow};
pub(crate) use tauri_plugin_dialog::DialogExt;
pub(crate) use uuid::Uuid;

pub(crate) use crate::desktop::{AppState, ProviderInput, ProviderStatus};

mod dispatch;
mod errors;
mod keys;
mod mcp;
mod memory;
mod projects;
mod settings;
mod skills;
mod terminal;
mod turns;
mod views;
mod workspace;

#[cfg(test)]
mod dispatch_ipc_tests;
#[cfg(test)]
mod tests;

pub(crate) use dispatch::*;
pub(crate) use errors::*;
pub(crate) use keys::*;
pub(crate) use mcp::*;
pub(crate) use memory::*;
pub(crate) use projects::*;
pub(crate) use settings::*;
pub(crate) use skills::*;
pub(crate) use terminal::*;
pub(crate) use turns::*;
pub(crate) use views::*;
pub(crate) use workspace::*;
