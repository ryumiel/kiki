use log::error;

use crate::error::DesktopCommandError;

const MAX_LOG_LEN: usize = 4096;

fn truncate(s: &str, max: usize) -> &str {
    match s.char_indices().nth(max) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

#[tauri::command]
pub fn log_frontend_error(
    message: String,
    source: Option<String>,
    component_stack: Option<String>,
) -> Result<(), DesktopCommandError> {
    let src = source.as_deref().unwrap_or("unknown");
    let msg = truncate(&message, MAX_LOG_LEN);
    match component_stack.as_deref() {
        Some(stack) => {
            let stack = truncate(stack, MAX_LOG_LEN);
            error!("Frontend error [{src}]: {msg}\n{stack}");
        }
        None => error!("Frontend error [{src}]: {msg}"),
    }
    Ok(())
}
