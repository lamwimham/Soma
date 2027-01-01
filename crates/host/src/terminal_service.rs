use super::*;

impl DesktopHost {
    pub(crate) fn action_identity(&self) -> HostActionIdentity {
        HostActionIdentity::new(
            self.config.owner,
            self.config.agent_did.clone(),
            self.config.device_id,
        )
    }

    pub(crate) fn effect_guard(&self) -> EffectGuard<'_> {
        EffectGuard::new(
            self.policy.as_ref(),
            self.audit.as_ref(),
            self.grants.as_ref(),
            self.approver.as_ref(),
        )
    }

    pub(crate) fn host_authorization_error(error: AuthorizationError) -> HostError {
        match error {
            AuthorizationError::Denied
            | AuthorizationError::Expired
            | AuthorizationError::Revoked => HostError::Denied,
            AuthorizationError::Unavailable => HostError::PolicyUnavailable,
        }
    }

    pub(crate) fn prepare_terminal_action(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        action_id: &str,
        parameters: serde_json::Value,
    ) -> Result<PreparedAction, HostError> {
        if scope.agent_did != self.config.agent_did {
            return Err(HostError::Denied);
        }
        if self.policy.revision().is_none() {
            return Err(HostError::PolicyUnavailable);
        }
        prepare_policy_action(
            &self.policy,
            &self.action_identity(),
            HostActionRequest {
                task: TaskId::from(Uuid::now_v7()),
                request_id,
                action_id,
                resource: terminal::RESOURCE.to_owned(),
                destination: ActionDestination::Local,
                data_scope: DataScope::AgentPrivate,
                plugin: None,
                parameters,
            },
        )
        .map_err(|_| HostError::InvalidConfig)
    }

    pub(crate) async fn authorize_terminal_action(
        &self,
        action: &PreparedAction,
    ) -> Result<(), HostError> {
        self.effect_guard()
            .authorize(action, None, true)
            .await
            .map(|_| ())
            .map_err(Self::host_authorization_error)
    }

    pub(crate) fn append_terminal_outcome(
        &self,
        action: &PreparedAction,
        outcome_code: &str,
    ) -> Result<(), HostError> {
        self.effect_guard()
            .record_outcome(action, outcome_code)
            .map_err(|_| HostError::Audit(AuditStoreError::Unavailable))
    }

    /// 应用新的权限模式：在同一把终端锁内更新共享句柄并关闭启动模式宽于新模式的终端。
    ///
    /// 终端输入、读取、缩放与新开终端都在同一把锁内读取当前模式，因此降级期间到达的
    /// 输入不会进入已不合规的终端，降级后新开的终端也不会沿用旧模式；被关闭的会话按
    /// 现有 `terminal.close` 审计契约记录为取消（`terminal_closed`）。
    pub fn set_permission_mode(&self, mode: PermissionMode) -> Result<(), HostError> {
        let closed = {
            let mut terminals = self
                .terminals
                .lock()
                .map_err(|_| TerminalError::Unavailable)?;
            self.config.permission_mode.set(mode);
            terminals.close_exceeding(mode)
        };
        self.audit_closed_terminals(closed);
        Ok(())
    }

    /// 为模式收紧触发的终端关闭写入现有 terminal.close 取消结果，不新增审计事件类型。
    pub(crate) fn audit_closed_terminals(&self, closed: Vec<terminal::ClosedTerminal>) {
        for terminal in closed {
            let Ok(action) = self.prepare_terminal_action(
                &terminal.scope,
                Uuid::now_v7(),
                terminal::CLOSE_ACTION,
                json!({ "terminal_id": terminal.terminal_id }),
            ) else {
                continue;
            };
            let _ = self.append_terminal_outcome(&action, "terminal_closed");
        }
    }

    /// 在授权与权限模式检查后创建 PTY 终端会话。
    pub async fn open_terminal(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        cols: Option<u16>,
        rows: Option<u16>,
    ) -> Result<TerminalOpened, HostError> {
        let (cols, rows) = terminal::normalize_size(cols, rows)?;
        let action = self.prepare_terminal_action(
            scope,
            request_id,
            terminal::OPEN_ACTION,
            json!({ "cols": cols, "rows": rows }),
        )?;
        if self.config.permission_mode.get() == PermissionMode::ReadOnly {
            self.append_terminal_outcome(&action, "permission_denied")?;
            return Err(TerminalError::PermissionDenied.into());
        }
        self.authorize_terminal_action(&action).await?;
        let workspace = self
            .workspace
            .resolve(scope)
            .await
            .map_err(|_| TerminalError::Unavailable)?;
        let (closed, result) = {
            let mut terminals = self
                .terminals
                .lock()
                .map_err(|_| TerminalError::Unavailable)?;
            let requested_mode = self.config.permission_mode.get();
            let closed = terminals.close_exceeding(requested_mode);
            // Worker 在 Full Access 下仍按 Workspace Write 沙箱启动终端。
            let mode = if workspace.role == SessionRole::Worker
                && requested_mode == PermissionMode::FullAccess
            {
                PermissionMode::WorkspaceWrite
            } else {
                requested_mode
            };
            let result = terminals.open(scope, &workspace.root, mode, cols, rows);
            (closed, result)
        };
        self.audit_closed_terminals(closed);
        match result {
            Ok(opened) => {
                self.append_terminal_outcome(&action, "completed")?;
                Ok(opened)
            }
            Err(error) => {
                let _ = self.append_terminal_outcome(&action, error.code());
                Err(error.into())
            }
        }
    }

    /// 读取终端输出快照（按绝对字节游标），并返回运行/退出状态。
    pub fn read_terminal(
        &self,
        scope: &ConversationScope,
        terminal_id: &str,
        cursor: u64,
    ) -> Result<TerminalSnapshot, HostError> {
        let (closed, result) = {
            let mut terminals = self
                .terminals
                .lock()
                .map_err(|_| TerminalError::Unavailable)?;
            let mode = self.config.permission_mode.get();
            let closed = terminals.close_exceeding(mode);
            let result = terminals.snapshot(scope, terminal_id, cursor);
            (closed, result)
        };
        self.audit_closed_terminals(closed);
        Ok(result?)
    }

    /// 向终端会话写入用户输入；只把字节数等元数据送入策略与审计，不记录原文。
    pub async fn input_terminal(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        terminal_id: &str,
        data: &str,
    ) -> Result<(), HostError> {
        let terminal_id = terminal::normalize_id(terminal_id)?;
        terminal::validate_input(data)?;
        let action = self.prepare_terminal_action(
            scope,
            request_id,
            terminal::INPUT_ACTION,
            json!({ "terminal_id": terminal_id, "bytes": data.len() }),
        )?;
        if self.config.permission_mode.get() == PermissionMode::ReadOnly {
            self.append_terminal_outcome(&action, "permission_denied")?;
            return Err(TerminalError::PermissionDenied.into());
        }
        self.authorize_terminal_action(&action).await?;
        let (closed, result) = {
            let mut terminals = self
                .terminals
                .lock()
                .map_err(|_| TerminalError::Unavailable)?;
            let mode = self.config.permission_mode.get();
            let closed = terminals.close_exceeding(mode);
            let result = terminals.input(scope, &terminal_id, data);
            (closed, result)
        };
        self.audit_closed_terminals(closed);
        match result {
            Ok(()) => {
                self.append_terminal_outcome(&action, "completed")?;
                Ok(())
            }
            Err(error) => {
                let _ = self.append_terminal_outcome(&action, error.code());
                Err(error.into())
            }
        }
    }

    /// 调整 PTY 尺寸；只作用于已存在的本会话终端。
    pub fn resize_terminal(
        &self,
        scope: &ConversationScope,
        terminal_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(), HostError> {
        terminal::validate_size(cols, rows)?;
        let terminal_id = terminal::normalize_id(terminal_id)?;
        let (closed, result) = {
            let mut terminals = self
                .terminals
                .lock()
                .map_err(|_| TerminalError::Unavailable)?;
            let mode = self.config.permission_mode.get();
            let closed = terminals.close_exceeding(mode);
            let result = terminals.resize(scope, &terminal_id, cols, rows);
            (closed, result)
        };
        self.audit_closed_terminals(closed);
        Ok(result?)
    }

    /// 关闭终端并清理其进程组；未知或已关闭的终端按幂等成功处理。
    pub async fn close_terminal(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        terminal_id: &str,
    ) -> Result<(), HostError> {
        let terminal_id = terminal::normalize_id(terminal_id)?;
        let action = self.prepare_terminal_action(
            scope,
            request_id,
            terminal::CLOSE_ACTION,
            json!({ "terminal_id": terminal_id }),
        )?;
        self.authorize_terminal_action(&action).await?;
        let existed = self
            .terminals
            .lock()
            .map_err(|_| TerminalError::Unavailable)?
            .close(scope, &terminal_id)?;
        let _ = self.append_terminal_outcome(
            &action,
            if existed {
                "completed"
            } else {
                "terminal_not_found"
            },
        );
        Ok(())
    }
}
