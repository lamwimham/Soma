use agent_core::conversation::ConversationScope;
use agent_core::identity::{AgentDid, ConversationId, ProjectId};
use agent_core::project::{
    Project, ProjectStatus, ProjectStore, ProjectStoreError, SessionAssignment, SessionFilter,
    SessionRole, SessionSummary, SessionWorkspace,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use uuid::Uuid;

use super::{question, question_batch, SqliteAgentStore};

const PROJECT_COLUMNS: &str =
    "agent_did, project_id, name, aliases, summary, workspace_root, status, created_at, updated_at";

#[async_trait]
impl ProjectStore for SqliteAgentStore {
    async fn list_projects(&self, agent_did: &AgentDid) -> Result<Vec<Project>, ProjectStoreError> {
        let agent_did = agent_did.clone();
        self.run(unavailable, move |connection| {
            list_projects_in(connection, &agent_did)
        })
        .await
    }

    async fn get_project(
        &self,
        agent_did: &AgentDid,
        project_id: ProjectId,
    ) -> Result<Project, ProjectStoreError> {
        let agent_did = agent_did.clone();
        self.run(unavailable, move |connection| {
            get_project(connection, &agent_did, project_id)
        })
        .await
    }

    async fn create_project(&self, project: Project) -> Result<Project, ProjectStoreError> {
        project.validate()?;
        let project = project.clone();
        self.run(unavailable, move |connection| {
            write(connection, |tx| {
                insert_project(tx, &project, false)?;
                Ok(project)
            })
        })
        .await
    }

    async fn update_project(&self, project: Project) -> Result<Project, ProjectStoreError> {
        project.validate()?;
        let project = project.clone();
        self.run(unavailable, move |connection| {
            write(connection, |tx| {
                update_project_row(tx, &project)?;
                if project.status == ProjectStatus::Archived {
                    question::cancel_project_questions(
                        tx,
                        &project.agent_did,
                        project.project_id,
                        project.updated_at,
                    )
                    .map_err(|_| unavailable())?;
                }
                Ok(project)
            })
        })
        .await
    }

    async fn delete_project(
        &self,
        agent_did: &AgentDid,
        project_id: ProjectId,
        now: DateTime<Utc>,
    ) -> Result<(), ProjectStoreError> {
        let agent_did = agent_did.clone();
        self.run(unavailable, move |connection| {
            write(connection, |tx| {
                get_project(tx, &agent_did, project_id)?;
                question::cancel_project_questions(tx, &agent_did, project_id, now)
                    .map_err(|_| unavailable())?;
                tx.execute(
                    "UPDATE conversations
                     SET project_id = NULL
                     WHERE agent_did = ?1 AND project_id = ?2",
                    params![agent_did.as_str(), Uuid::from(project_id).to_string()],
                )
                .map_err(|_| unavailable())?;
                let deleted = tx
                    .execute(
                        "DELETE FROM projects WHERE agent_did = ?1 AND project_id = ?2",
                        params![agent_did.as_str(), Uuid::from(project_id).to_string()],
                    )
                    .map_err(|_| unavailable())?;
                if deleted == 0 {
                    return Err(ProjectStoreError::NotFound);
                }
                Ok(())
            })
        })
        .await
    }

    async fn merge_project(
        &self,
        agent_did: &AgentDid,
        source_id: ProjectId,
        target_id: ProjectId,
        now: DateTime<Utc>,
    ) -> Result<Project, ProjectStoreError> {
        if source_id == target_id {
            return Err(ProjectStoreError::InvalidInput);
        }
        let agent_did = agent_did.clone();
        self.run(unavailable, move |connection| {
            write(connection, |tx| {
                let source = get_project(tx, &agent_did, source_id)?;
                let target = get_project(tx, &agent_did, target_id)?;
                if target.status == ProjectStatus::Archived {
                    return Err(ProjectStoreError::Archived);
                }
                if default_project(tx, &agent_did)?
                    .is_some_and(|project| project.project_id == source_id)
                {
                    return Err(ProjectStoreError::InvalidInput);
                }
                question::cancel_project_questions(tx, &agent_did, source_id, now)
                    .map_err(|_| unavailable())?;
                tx.execute(
                    "UPDATE conversations
                     SET project_id = ?3
                     WHERE agent_did = ?1 AND project_id = ?2",
                    params![
                        agent_did.as_str(),
                        Uuid::from(source_id).to_string(),
                        Uuid::from(target_id).to_string()
                    ],
                )
                .map_err(|_| unavailable())?;
                let mut archived = source;
                archived.status = ProjectStatus::Archived;
                archived.updated_at = now;
                update_project_row(tx, &archived)?;
                Ok(target)
            })
        })
        .await
    }

    async fn assign_session(
        &self,
        scope: &ConversationScope,
        project_id: Option<ProjectId>,
        role: SessionRole,
        now: DateTime<Utc>,
    ) -> Result<(), ProjectStoreError> {
        let scope = scope.clone();
        self.run(unavailable, move |connection| {
            write(connection, |tx| {
                if let Some(project_id) = project_id {
                    let project = get_project(tx, &scope.agent_did, project_id)?;
                    if project.status == ProjectStatus::Archived {
                        return Err(ProjectStoreError::Archived);
                    }
                }
                let conversation = Uuid::from(scope.conversation_id).to_string();
                tx.execute(
                    "INSERT INTO conversations
                         (agent_did, conversation_id, started_at, project_id, role)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (agent_did, conversation_id) DO UPDATE SET
                         project_id = excluded.project_id,
                         role = excluded.role",
                    params![
                        scope.agent_did.as_str(),
                        conversation,
                        now.to_rfc3339(),
                        project_id.map(|id| Uuid::from(id).to_string()),
                        role.as_str(),
                    ],
                )
                .map_err(|_| unavailable())?;
                question_batch::cancel_for_changed_assignment(
                    tx,
                    &scope,
                    project_id,
                    role == SessionRole::Lead,
                )
                .map_err(|_| unavailable())?;
                Ok(())
            })
        })
        .await
    }

    async fn session_assignment(
        &self,
        scope: &ConversationScope,
    ) -> Result<Option<SessionAssignment>, ProjectStoreError> {
        let scope = scope.clone();
        self.run(unavailable, move |connection| {
            let row = connection
                .query_row(
                    "SELECT project_id, role FROM conversations
                     WHERE agent_did = ?1 AND conversation_id = ?2",
                    params![
                        scope.agent_did.as_str(),
                        Uuid::from(scope.conversation_id).to_string()
                    ],
                    |row| {
                        let project: Option<String> = row.get(0)?;
                        let role: String = row.get(1)?;
                        Ok((project, role))
                    },
                )
                .optional()
                .map_err(|_| unavailable())?;
            let Some((project, role)) = row else {
                return Ok(None);
            };
            let project_id = project
                .map(|value| parse_uuid::<ProjectId>(&value))
                .transpose()?;
            let role = SessionRole::parse(&role).ok_or(ProjectStoreError::Unavailable)?;
            Ok(Some(SessionAssignment { project_id, role }))
        })
        .await
    }

    async fn session_workspace(
        &self,
        scope: &ConversationScope,
    ) -> Result<SessionWorkspace, ProjectStoreError> {
        let scope = scope.clone();
        self.run(unavailable, move |connection| {
            // 以单行派生表驱动 LEFT JOIN：无会话记录时仍返回一行 Inbox Lead。
            connection
                .query_row(
                    "SELECT c.project_id, c.role, p.workspace_root
                     FROM (SELECT ?1 AS agent_did, ?2 AS conversation_id) AS requested
                     LEFT JOIN conversations c
                        ON c.agent_did = requested.agent_did
                       AND c.conversation_id = requested.conversation_id
                     LEFT JOIN projects p
                        ON p.agent_did = c.agent_did
                       AND p.project_id = c.project_id",
                    params![
                        scope.agent_did.as_str(),
                        Uuid::from(scope.conversation_id).to_string()
                    ],
                    |row| {
                        let project: Option<String> = row.get(0)?;
                        let role: Option<String> = row.get(1)?;
                        let workspace_root: Option<String> = row.get(2)?;
                        Ok((project, role, workspace_root))
                    },
                )
                .map_err(|_| unavailable())
                .and_then(|(project, role, workspace_root)| {
                    let project_id = project
                        .map(|value| parse_uuid::<ProjectId>(&value))
                        .transpose()?;
                    let role = match role {
                        Some(role) => {
                            SessionRole::parse(&role).ok_or(ProjectStoreError::Unavailable)?
                        }
                        None => SessionRole::Lead,
                    };
                    Ok(SessionWorkspace {
                        project_id,
                        role,
                        workspace_root,
                    })
                })
        })
        .await
    }

    async fn list_sessions(
        &self,
        agent_did: &AgentDid,
        filter: SessionFilter,
    ) -> Result<Vec<SessionSummary>, ProjectStoreError> {
        let agent_did = agent_did.clone();
        self.run(unavailable, move |connection| {
            let mut sessions = Vec::new();
            let (sql, values): (&str, Vec<String>) = match filter {
                SessionFilter::Inbox => (
                    "SELECT conversation_id, project_id, role, started_at
                     FROM conversations
                     WHERE agent_did = ?1 AND project_id IS NULL
                     ORDER BY started_at DESC, conversation_id",
                    vec![agent_did.as_str().to_owned()],
                ),
                SessionFilter::Project(project_id) => (
                    "SELECT conversation_id, project_id, role, started_at
                     FROM conversations
                     WHERE agent_did = ?1 AND project_id = ?2
                     ORDER BY started_at DESC, conversation_id",
                    vec![
                        agent_did.as_str().to_owned(),
                        Uuid::from(project_id).to_string(),
                    ],
                ),
            };
            let mut statement = connection.prepare_cached(sql).map_err(|_| unavailable())?;
            let mut rows = statement
                .query(rusqlite::params_from_iter(values.iter()))
                .map_err(|_| unavailable())?;
            while let Some(row) = rows.next().map_err(|_| unavailable())? {
                let conversation: String = row.get(0).map_err(|_| unavailable())?;
                let project: Option<String> = row.get(1).map_err(|_| unavailable())?;
                let role: String = row.get(2).map_err(|_| unavailable())?;
                let started_at: String = row.get(3).map_err(|_| unavailable())?;
                sessions.push(SessionSummary {
                    conversation_id: parse_uuid::<ConversationId>(&conversation)?,
                    project_id: project
                        .map(|value| parse_uuid::<ProjectId>(&value))
                        .transpose()?,
                    role: SessionRole::parse(&role).ok_or(ProjectStoreError::Unavailable)?,
                    started_at: parse_time(&started_at)?,
                });
            }
            Ok(sessions)
        })
        .await
    }

    async fn default_project(
        &self,
        agent_did: &AgentDid,
    ) -> Result<Option<Project>, ProjectStoreError> {
        let agent_did = agent_did.clone();
        self.run(unavailable, move |connection| {
            default_project(connection, &agent_did)
        })
        .await
    }

    async fn ensure_default_project(
        &self,
        agent_did: &AgentDid,
        workspace_root: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<Project, ProjectStoreError> {
        let agent_did = agent_did.clone();
        let workspace_root = workspace_root.map(str::to_owned);
        self.run(unavailable, move |connection| {
            ensure_default_project_in(connection, &agent_did, workspace_root.as_deref(), now)
        })
        .await
    }
}

impl SqliteAgentStore {
    /// 同步读取项目列表：宿主启动阶段在异步运行时之外校验工作区根。
    pub fn list_projects_blocking(
        &self,
        agent_did: &AgentDid,
    ) -> Result<Vec<Project>, ProjectStoreError> {
        let connection = self.connection.lock().map_err(|_| unavailable())?;
        list_projects_in(&connection, agent_did)
    }

    /// 同步读取默认项目：宿主启动阶段用于排除当前默认项目的重叠校验。
    pub fn default_project_blocking(
        &self,
        agent_did: &AgentDid,
    ) -> Result<Option<Project>, ProjectStoreError> {
        let connection = self.connection.lock().map_err(|_| unavailable())?;
        default_project(&connection, agent_did)
    }

    /// 同步版本：宿主启动时在异步运行时之外确保默认项目存在并绑定工作区。
    pub fn ensure_default_project_blocking(
        &self,
        agent_did: &AgentDid,
        workspace_root: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<Project, ProjectStoreError> {
        let mut connection = self.connection.lock().map_err(|_| unavailable())?;
        ensure_default_project_in(&mut connection, agent_did, workspace_root, now)
    }
}

fn list_projects_in(
    connection: &Connection,
    agent_did: &AgentDid,
) -> Result<Vec<Project>, ProjectStoreError> {
    let mut statement = connection
        .prepare_cached(
            "SELECT agent_did, project_id, name, aliases, summary, workspace_root, status,
                    created_at, updated_at
             FROM projects
             WHERE agent_did = ?1
             ORDER BY updated_at DESC, project_id",
        )
        .map_err(|_| unavailable())?;
    let rows = statement
        .query_map(params![agent_did.as_str()], read_project)
        .map_err(|_| unavailable())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|_| unavailable())
}

fn ensure_default_project_in(
    connection: &mut Connection,
    agent_did: &AgentDid,
    workspace_root: Option<&str>,
    now: DateTime<Utc>,
) -> Result<Project, ProjectStoreError> {
    write(connection, |tx| {
        if let Some(mut project) = default_project(tx, agent_did)? {
            if let Some(root) = workspace_root {
                if project.workspace_root.as_deref() != Some(root) {
                    project.workspace_root = Some(root.to_owned());
                    project.updated_at = now;
                    project.validate()?;
                    update_project_row(tx, &project)?;
                }
            }
            return Ok(project);
        }
        let project = Project::new(
            agent_did.clone(),
            "Default Project",
            None,
            Vec::new(),
            workspace_root,
            ProjectStatus::Active,
            now,
        )?;
        insert_project(tx, &project, true)?;
        Ok(project)
    })
}

fn write<T>(
    connection: &mut Connection,
    operation: impl FnOnce(&Connection) -> Result<T, ProjectStoreError>,
) -> Result<T, ProjectStoreError> {
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| unavailable())?;
    let output = operation(&tx)?;
    tx.commit().map_err(|_| unavailable())?;
    Ok(output)
}

fn insert_project(
    connection: &Connection,
    project: &Project,
    is_default: bool,
) -> Result<(), ProjectStoreError> {
    let aliases = aliases_json(project)?;
    connection
        .execute(
            "INSERT INTO projects
                 (agent_did, project_id, name, aliases, summary, workspace_root, status,
                  is_default, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                project.agent_did.as_str(),
                Uuid::from(project.project_id).to_string(),
                project.name,
                aliases,
                project.summary,
                project.workspace_root,
                project.status.as_str(),
                i64::from(is_default),
                project.created_at.to_rfc3339(),
                project.updated_at.to_rfc3339(),
            ],
        )
        .map_err(|_| unavailable())?;
    Ok(())
}

fn update_project_row(connection: &Connection, project: &Project) -> Result<(), ProjectStoreError> {
    let aliases = aliases_json(project)?;
    let changed = connection
        .execute(
            "UPDATE projects
             SET name = ?3, aliases = ?4, summary = ?5, workspace_root = ?6, status = ?7,
                 updated_at = ?8
             WHERE agent_did = ?1 AND project_id = ?2",
            params![
                project.agent_did.as_str(),
                Uuid::from(project.project_id).to_string(),
                project.name,
                aliases,
                project.summary,
                project.workspace_root,
                project.status.as_str(),
                project.updated_at.to_rfc3339(),
            ],
        )
        .map_err(|_| unavailable())?;
    if changed == 0 {
        return Err(ProjectStoreError::NotFound);
    }
    Ok(())
}

fn get_project(
    connection: &Connection,
    agent_did: &AgentDid,
    project_id: ProjectId,
) -> Result<Project, ProjectStoreError> {
    connection
        .query_row(
            &format!(
                "SELECT {PROJECT_COLUMNS} FROM projects WHERE agent_did = ?1 AND project_id = ?2"
            ),
            params![agent_did.as_str(), Uuid::from(project_id).to_string()],
            read_project,
        )
        .optional()
        .map_err(|_| unavailable())?
        .ok_or(ProjectStoreError::NotFound)
}

fn default_project(
    connection: &Connection,
    agent_did: &AgentDid,
) -> Result<Option<Project>, ProjectStoreError> {
    connection
        .query_row(
            &format!(
                "SELECT {PROJECT_COLUMNS} FROM projects
                 WHERE agent_did = ?1 AND is_default = 1"
            ),
            params![agent_did.as_str()],
            read_project,
        )
        .optional()
        .map_err(|_| unavailable())
}

fn read_project(row: &Row<'_>) -> rusqlite::Result<Project> {
    let agent: String = row.get(0)?;
    let project_id: String = row.get(1)?;
    let aliases: String = row.get(3)?;
    let status: String = row.get(6)?;
    let created_at: String = row.get(7)?;
    let updated_at: String = row.get(8)?;
    Ok(Project {
        agent_did: AgentDid::try_from(agent).map_err(|_| rusqlite::Error::InvalidQuery)?,
        project_id: Uuid::parse_str(&project_id)
            .map(ProjectId::from)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        name: row.get(2)?,
        aliases: serde_json::from_str(&aliases).map_err(|_| rusqlite::Error::InvalidQuery)?,
        summary: row.get(4)?,
        workspace_root: row.get(5)?,
        status: ProjectStatus::parse(&status).ok_or(rusqlite::Error::InvalidQuery)?,
        created_at: parse_rfc3339(&created_at)?,
        updated_at: parse_rfc3339(&updated_at)?,
    })
}

fn aliases_json(project: &Project) -> Result<String, ProjectStoreError> {
    serde_json::to_string(&project.aliases).map_err(|_| ProjectStoreError::InvalidInput)
}

fn parse_rfc3339(value: &str) -> rusqlite::Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .map(|value| value.with_timezone(&Utc))
        .map_err(|_| rusqlite::Error::InvalidQuery)
}

fn parse_time(value: &str) -> Result<DateTime<Utc>, ProjectStoreError> {
    parse_rfc3339(value).map_err(|_| ProjectStoreError::Unavailable)
}

fn parse_uuid<T: From<Uuid>>(value: &str) -> Result<T, ProjectStoreError> {
    Uuid::parse_str(value)
        .map(T::from)
        .map_err(|_| ProjectStoreError::Unavailable)
}

fn unavailable() -> ProjectStoreError {
    ProjectStoreError::Unavailable
}
