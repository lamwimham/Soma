use super::*;

impl DesktopHost {
    /// 已配置 MCP 服务器的当前状态；未配置的 id 返回 None。
    pub fn mcp_state(&self, id: &McpServerId) -> Option<McpConnectionState> {
        self.mcp.state(id)
    }

    /// 所有 ready 服务器的目录（含来源与协议版本）。
    pub fn mcp_catalogs(&self) -> Vec<McpServerCatalog> {
        self.mcp.catalog()
    }

    /// 绑定到当前 Agent 的 MCP 状态与目录（应用层只读视图）。
    pub fn mcp_context(&self) -> AgentMcpContext {
        AgentMcpContext::new(
            self.config.agent_did.clone(),
            self.mcp
                .statuses()
                .into_iter()
                .map(|(server_id, state, catalog)| McpServerStatus {
                    server_id,
                    state,
                    catalog,
                })
                .collect(),
        )
    }

    /// 取出待处理的生命周期/目录事件。
    pub fn mcp_take_events(&self) -> Vec<McpCatalogEvent> {
        self.mcp.take_events()
    }

    pub async fn mcp_connect(&self, id: &McpServerId) -> Result<(), HostError> {
        self.mcp.connect(id).await?;
        self.sync_mcp_tools();
        Ok(())
    }

    pub async fn mcp_disconnect(&self, id: &McpServerId) -> Result<(), HostError> {
        self.mcp.disconnect(id).await?;
        self.sync_mcp_tools();
        Ok(())
    }

    pub async fn mcp_reconnect(&self, id: &McpServerId) -> Result<(), HostError> {
        self.mcp.reconnect(id).await?;
        self.sync_mcp_tools();
        Ok(())
    }

    pub async fn mcp_disable(&self, id: &McpServerId) -> Result<(), HostError> {
        self.mcp.disable(id).await?;
        self.sync_mcp_tools();
        Ok(())
    }

    pub async fn mcp_enable(&self, id: &McpServerId) -> Result<(), HostError> {
        self.mcp.enable(id).await?;
        self.sync_mcp_tools();
        Ok(())
    }

    pub async fn mcp_remove(&self, id: &McpServerId) -> Result<(), HostError> {
        self.mcp.remove_server(id).await?;
        self.sync_mcp_tools();
        Ok(())
    }

    /// 凭据变更后关闭受影响连接并清理目录，返回受影响的服务器。
    pub async fn mcp_credential_changed(&self, credential_id: Uuid) -> Vec<McpServerId> {
        let affected = self.mcp.credential_changed(credential_id).await;
        self.sync_mcp_tools();
        affected
    }

    /// 关闭全部 MCP 连接并清理目录（应用关闭时调用）。
    pub async fn mcp_shutdown(&self) {
        self.mcp.shutdown().await;
        self.sync_mcp_tools();
    }

    /// 按当前目录重建 MCP 工具：先注销全部已登记的 MCP 工具，再为 ready 服务器的工具注册执行器。
    /// 工具名使用 server 作用域命名空间，destination 记录在宿主映射中供策略评估使用。
    fn sync_mcp_tools(&self) {
        let Ok(mut tools) = self.tools.lock() else {
            return;
        };
        let old_names = self
            .mcp_tools
            .lock()
            .map(|map| map.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        for name in old_names {
            tools.remove(&name);
        }
        let mut registered = HashMap::new();
        let serde_action = ActionId::try_from("mcp.invoke".to_owned());
        if let Ok(action) = serde_action {
            for (server_id, state, catalog) in self.mcp.statuses() {
                if state != McpConnectionState::Ready {
                    continue;
                }
                let Some(catalog) = catalog else {
                    continue;
                };
                let destination = self.mcp_read_destination(&server_id);
                for capability in catalog
                    .capabilities
                    .iter()
                    .filter(|capability| capability.kind == McpCapabilityKind::Tool)
                {
                    let route = McpToolRoute::new(server_id.as_str(), &capability.name);
                    let definition = route.definition(
                        &capability.description,
                        capability
                            .input_schema
                            .clone()
                            .unwrap_or_else(|| json!({"type": "object"})),
                    );
                    let executor = Arc::new(McpToolExecutor {
                        manager: Arc::clone(&self.mcp),
                        server_id: server_id.clone(),
                        tool: capability.name.clone(),
                    });
                    if tools
                        .register(
                            definition,
                            action.clone(),
                            route.resource,
                            ToolEffect::SideEffecting,
                            executor,
                        )
                        .is_ok()
                    {
                        registered.insert(route.name, destination.clone());
                    }
                }
            }
        }
        if let Ok(mut map) = self.mcp_tools.lock() {
            *map = registered;
        }
    }

    fn mcp_read_destination(&self, server_id: &McpServerId) -> ActionDestination {
        self.config
            .mcp
            .servers
            .iter()
            .find(|server| server.id == *server_id)
            .map(|server| match &server.transport {
                agent_infra::mcp::McpTransportConfig::Http { endpoint } => {
                    ActionDestination::Https(endpoint.clone())
                }
                agent_infra::mcp::McpTransportConfig::Stdio { .. } => ActionDestination::Local,
            })
            .unwrap_or(ActionDestination::Local)
    }

    fn mcp_check_readable(
        &self,
        server_id: &McpServerId,
        kind: McpCapabilityKind,
        name: &str,
    ) -> Result<(), McpError> {
        match self.mcp.state(server_id) {
            None => return Err(McpError::NotFound),
            Some(state) if state != McpConnectionState::Ready => {
                return Err(McpError::Unavailable);
            }
            Some(_) => {}
        }
        let catalog = self
            .mcp
            .server_catalog(server_id)
            .ok_or(McpError::Unavailable)?;
        if !catalog
            .capabilities
            .iter()
            .any(|capability| capability.kind == kind && capability.name == name)
        {
            return Err(McpError::UnknownCapability);
        }
        Ok(())
    }

    /// 资源/prompt/远端 Skill 读取统一走 `mcp.read` 动作与共享授权路径；不进入工具目录。
    async fn authorize_mcp_read(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        server_id: &McpServerId,
        kind: &str,
        name: &str,
        arguments: serde_json::Value,
    ) -> Result<(), HostError> {
        if scope.agent_did != self.config.agent_did {
            return Err(HostError::InvalidConfig);
        }
        if self.policy.revision().is_none() {
            return Err(HostError::PolicyUnavailable);
        }
        let action = prepare_policy_action(
            &self.policy,
            &self.action_identity(),
            HostActionRequest {
                task: TaskId::from(Uuid::now_v7()),
                request_id,
                action_id: "mcp.read",
                resource: format!("mcp/{server_id}"),
                destination: self.mcp_read_destination(server_id),
                data_scope: DataScope::AgentPrivate,
                plugin: None,
                parameters: json!({ "kind": kind, "name": name, "arguments": arguments }),
            },
        )
        .map_err(|_| HostError::InvalidConfig)?;
        let guard = self.effect_guard();
        guard
            .authorize(&action, None, true)
            .await
            .map_err(Self::host_authorization_error)?;
        // 审计只记录服务器来源/版本与能力标识，不记录 URL、头或内容。
        let catalog = self.mcp.server_catalog(server_id);
        let server_name = catalog
            .as_ref()
            .map(|catalog| catalog.server_name.clone())
            .unwrap_or_default();
        let server_version = catalog
            .as_ref()
            .map(|catalog| catalog.server_version.clone())
            .unwrap_or_default();
        guard
            .record_event(
                &action,
                AuditEventBody::McpCapability {
                    server_id: server_id.as_str().to_owned(),
                    server_name,
                    server_version,
                    capability_kind: kind.to_owned(),
                    name: name.to_owned(),
                },
            )
            .map_err(|_| HostError::PolicyUnavailable)?;
        Ok(())
    }

    /// 读取目录中声明的 MCP 资源；先校验能力，再经 `mcp.read` 授权，拒绝路径不触达服务器。
    pub async fn mcp_read_resource(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        server_id: &McpServerId,
        uri: &str,
    ) -> Result<McpResourceContent, HostError> {
        self.mcp_check_readable(server_id, McpCapabilityKind::Resource, uri)?;
        self.authorize_mcp_read(scope, request_id, server_id, "resource", uri, json!({}))
            .await?;
        Ok(self.mcp.read_resource(server_id, uri).await?)
    }

    /// 取得目录中声明的 MCP prompt；先校验能力与参数，再经 `mcp.read` 授权。
    pub async fn mcp_get_prompt(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        server_id: &McpServerId,
        name: &str,
        arguments: serde_json::Value,
    ) -> Result<McpPromptResult, HostError> {
        if !arguments.is_object() {
            return Err(HostError::Mcp(McpError::InvalidArguments));
        }
        self.mcp_check_readable(server_id, McpCapabilityKind::Prompt, name)?;
        self.authorize_mcp_read(
            scope,
            request_id,
            server_id,
            "prompt",
            name,
            arguments.clone(),
        )
        .await?;
        Ok(self.mcp.get_prompt(server_id, name, arguments).await?)
    }

    /// 按需加载目录中声明的远端 Skill；先校验能力，再经 `mcp.read` 授权。
    pub async fn mcp_load_remote_skill(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        server_id: &McpServerId,
        name: &str,
    ) -> Result<McpLoadedRemoteSkill, HostError> {
        self.mcp_check_readable(server_id, McpCapabilityKind::Skill, name)?;
        self.authorize_mcp_read(scope, request_id, server_id, "skill", name, json!({}))
            .await?;
        Ok(self.mcp.load_remote_skill(server_id, name).await?)
    }

    /// 读取远端 Skill 清单内的文件；未列路径在授权前即失败关闭。
    pub async fn mcp_read_remote_skill_file(
        &self,
        scope: &ConversationScope,
        request_id: Uuid,
        server_id: &McpServerId,
        name: &str,
        path: &str,
    ) -> Result<McpRemoteSkillFileContent, HostError> {
        self.mcp_check_readable(server_id, McpCapabilityKind::Skill, name)?;
        let files = self
            .mcp
            .remote_skill_files(server_id, name)
            .ok_or(HostError::Mcp(McpError::UnknownCapability))?;
        if !files.iter().any(|file| file.path == path) {
            return Err(HostError::Mcp(McpError::UnlistedSkillFile));
        }
        self.authorize_mcp_read(
            scope,
            request_id,
            server_id,
            "skill_file",
            name,
            json!({ "path": path }),
        )
        .await?;
        Ok(self
            .mcp
            .read_remote_skill_file(server_id, name, path)
            .await?)
    }
}
