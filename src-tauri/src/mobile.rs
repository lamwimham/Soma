//! Mobile bridge placeholder.
//!
//! The desktop host loads native code through the composition in `desktop.rs`. The mobile
//! Wasm/MCP bridge must stay in a separate adapter and is not part of the desktop build.

use tauri::AppHandle;

pub fn init(_app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    Ok(())
}
