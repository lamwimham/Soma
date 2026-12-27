mod approval;
mod approval_ui;
mod commands;
mod credential_store;
mod desktop;
mod mcp_config;
mod mobile;
mod private_file;

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            desktop::init(app.handle())?;
            mobile::init(app.handle())?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::bootstrap,
            commands::set_permission_mode,
            commands::configure_provider,
            commands::use_development_provider,
            commands::respond_approval,
            commands::approval_session,
            commands::revoke_approval_session,
            commands::send_message,
            commands::retry_turn,
            commands::cancel_turn,
            commands::history,
            commands::memory_search,
            commands::memory_capture,
            commands::memory_inspect,
            commands::memory_delete,
            commands::list_skills,
            commands::refresh_skills,
            commands::skill_content,
            commands::mcp_servers,
            commands::mcp_config_error,
            commands::mcp_connect,
            commands::mcp_disconnect,
            commands::mcp_reconnect,
            commands::mcp_enable,
            commands::mcp_disable,
            commands::mcp_remove,
            commands::mcp_read_resource,
            commands::mcp_get_prompt,
            commands::mcp_load_remote_skill,
            commands::mcp_read_remote_skill_file,
            commands::translate,
            commands::dispatches,
            commands::resolve_dispatch,
        ])
        .run(tauri::generate_context!())
        .expect("failed to run Soma desktop");
}
