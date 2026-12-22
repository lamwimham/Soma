mod approval;
mod commands;
mod credential_store;
mod desktop;
mod mobile;

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            desktop::init(app.handle())?;
            mobile::init(app.handle())?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::bootstrap,
            commands::send_message,
            commands::retry_turn,
            commands::cancel_turn,
            commands::history,
            commands::memory_search,
            commands::memory_capture,
            commands::memory_inspect,
            commands::memory_delete,
            commands::list_skills,
            commands::translate,
            commands::dispatches,
            commands::resolve_dispatch,
        ])
        .run(tauri::generate_context!())
        .expect("failed to run Soma desktop");
}
