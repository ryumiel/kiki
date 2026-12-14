//! Main-window access to the selected paired Rio. No client file access.
use crate::error::{DesktopCommandError, DesktopErrorCode};
use kiki_desktop_contracts::feedback::{FeedbackDraft, FeedbackReply};
#[cfg(any(windows, target_os = "macos"))]
use tauri::Manager;

#[tauri::command]
pub(crate) async fn rio_feedback(
    window: tauri::Webview,
    connection: String,
    action: FeedbackDraft,
) -> Result<FeedbackReply, DesktopCommandError> {
    if window.label() != "main" {
        return Err(DesktopCommandError::state(
            DesktopErrorCode::CommandUnavailable,
            "Open Feedback in the main window.",
        ));
    }
    #[cfg(any(windows, target_os = "macos"))]
    if let Some(client) = window.try_state::<crate::client::ClientState>() {
        return client.feedback(connection, action).await;
    }
    let _ = (connection, action);
    Ok(FeedbackReply {
        result: "offline".into(),
        ..Default::default()
    })
}
