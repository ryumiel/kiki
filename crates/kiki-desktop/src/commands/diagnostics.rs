use log::error;

use crate::error::DesktopCommandError;

#[tauri::command]
pub fn log_frontend_error(
    message: String,
    source: Option<String>,
    component_stack: Option<String>,
) -> Result<(), DesktopCommandError> {
    let src = source.as_deref().unwrap_or("unknown");
    match component_stack.as_deref() {
        Some(stack) => error!("Frontend error [{src}]: {message}\n{stack}"),
        None => error!("Frontend error [{src}]: {message}"),
    }
    Ok(())
}
