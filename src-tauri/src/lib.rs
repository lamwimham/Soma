mod approval;
mod commands;
mod credential_store;
mod desktop;
#[cfg(target_os = "macos")]
mod first_click;
mod mcp_config;
mod mobile;
mod private_file;

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            #[cfg(target_os = "macos")]
            first_click::install();
            desktop::init(app.handle())?;
            mobile::init(app.handle())?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::bootstrap,
            commands::choose_workspace_folder,
            commands::set_workspace_root,
            commands::set_permission_mode,
            commands::configure_provider,
            commands::use_development_provider,
            commands::send_message,
            commands::retry_turn,
            commands::cancel_turn,
            commands::history,
            commands::context_checkpoint,
            commands::projects_overview,
            commands::project_session,
            commands::create_project,
            commands::update_project,
            commands::delete_project,
            commands::duplicate_project,
            commands::merge_projects,
            commands::questions,
            commands::answer_question,
            commands::decline_question,
            commands::question_batches,
            commands::save_question_batch,
            commands::submit_question_batch,
            commands::terminal_open,
            commands::terminal_read,
            commands::terminal_input,
            commands::terminal_resize,
            commands::terminal_close,
            commands::workspace_list,
            commands::workspace_read,
            commands::open_workspace_file,
            commands::open_workspace_file_with,
            commands::list_open_with_applications,
            commands::memory_search,
            commands::memory_scope_options,
            commands::memory_capture,
            commands::memory_inspect,
            commands::memory_update,
            commands::memory_delete,
            commands::memory_candidates,
            commands::memory_confirm,
            commands::memory_dismiss,
            commands::memory_export,
            commands::memory_forget,
            commands::trip_contract,
            commands::trips_list,
            commands::trip_dossier,
            commands::trip_update,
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
