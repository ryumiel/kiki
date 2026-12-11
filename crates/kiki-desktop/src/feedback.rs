//! Immutable application-local originals. No conversation, repository or publisher state.
use crate::error::{DesktopCommandError, DesktopErrorCode};
use chrono::{DateTime, Utc};
use kiki_desktop_contracts::feedback::{FeedbackDraft, FeedbackRecord};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};
use tauri::Manager;
use uuid::Uuid;

const LIMIT: usize = 16 * 1024;
type Result<T> = std::result::Result<T, DesktopCommandError>;

fn invalid(message: &'static str) -> DesktopCommandError {
    DesktopCommandError::validation(DesktopErrorCode::FeedbackInvalid, message)
}

fn main_only(label: &str) -> Result<()> {
    if label != "main" {
        return Err(DesktopCommandError::state(
            DesktopErrorCode::CommandUnavailable,
            "Open Report a problem in the main window.",
        ));
    }
    Ok(())
}

fn directory(window: &tauri::Webview) -> Result<PathBuf> {
    main_only(window.label())?;
    Ok(window
        .path()
        .app_local_data_dir()
        .map_err(io_error)?
        .join("feedback"))
}

fn io_error(_: impl std::fmt::Display) -> DesktopCommandError {
    DesktopCommandError::io(
        DesktopErrorCode::FeedbackStorage,
        "Cannot confirm local feedback. Check the outbox and retry.",
    )
}

// Bind creation time to the original attempt, including retries after a lost reply.
fn new_id() -> String {
    format!("{}-{}", Utc::now().timestamp_millis(), Uuid::new_v4())
}

fn created(id: &str) -> Result<DateTime<Utc>> {
    let invalid_id = || invalid("Invalid feedback record ID.");
    let (ms, uuid) = id.split_once('-').ok_or_else(invalid_id)?;
    let time = ms
        .parse::<i64>()
        .ok()
        .and_then(DateTime::from_timestamp_millis)
        .ok_or_else(invalid_id)?;
    let parsed = Uuid::parse_str(uuid).map_err(|_| invalid_id())?;
    if parsed.get_version_num() != 4
        || uuid != parsed.to_string()
        || ms != time.timestamp_millis().to_string()
    {
        return Err(invalid_id());
    }
    Ok(time)
}

fn serialize(draft: &FeedbackDraft) -> Result<String> {
    let time = created(&draft.record_id)?.to_rfc3339();
    if draft.title.trim().is_empty()
        || draft.title.contains(['\r', '\n'])
        || draft.observation.trim().is_empty()
    {
        return Err(invalid("Enter a one-line title and an observation."));
    }
    let mut text = format!(
        "Feedback-Version: 1\nRecord-ID: {}\nCreated: {time}\n",
        draft.record_id
    );
    if let Some(id) = &draft.corrects {
        created(id)?;
        if id == &draft.record_id {
            return Err(invalid("A correction needs a new record ID."));
        }
        text.push_str(&format!("Corrects: {id}\n"));
    }
    text.push_str(&format!("\n# {}\n\n{}\n", draft.title, draft.observation));
    for (heading, value) in [
        ("Expected behavior", &draft.expected),
        ("Reproduction", &draft.reproduction),
    ] {
        if !value.is_empty() {
            text.push_str(&format!("\n## {heading}\n\n{value}\n"));
        }
    }
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    if text.len() > LIMIT || text.contains('\0') {
        return Err(invalid(
            "Shorten the record to 16 KiB including headers and remove any NUL characters.",
        ));
    }
    Ok(text)
}

fn receipt(path: &Path, id: &str, bytes: &[u8]) -> FeedbackRecord {
    FeedbackRecord {
        record_id: id.into(),
        path: path.to_string_lossy().into_owned(),
        bytes: bytes.len() as u32,
        sha256: format!("{:x}", Sha256::digest(bytes)),
    }
}

fn read_original(path: &Path) -> Result<Vec<u8>> {
    if !path.symlink_metadata().map_err(io_error)?.is_file() {
        return Err(invalid("Expected a regular local feedback file."));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(io_error)?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() > LIMIT {
        return Err(invalid("Oversized local feedback file."));
    }
    Ok(bytes)
}

fn check_outbox(root: &Path) -> Result<()> {
    if !root.symlink_metadata().map_err(io_error)?.is_dir() {
        return Err(invalid("Expected an application-local feedback directory."));
    }
    Ok(())
}

#[cfg(windows)]
fn publish(staged: tempfile::NamedTempFile, path: &Path) -> std::io::Result<()> {
    use windows::{
        core::HSTRING,
        Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH},
    };
    // Clear FILE_ATTRIBUTE_TEMPORARY before the final flush. Retain cleanup on failure.
    let (file, from) = staged.keep().map_err(|error| error.error)?;
    let from = tempfile::TempPath::from_path(from);
    file.sync_all()?;
    let source = HSTRING::from(from.as_os_str());
    let destination = HSTRING::from(path.as_os_str());
    // SAFETY: both strings live through the call. No REPLACE_EXISTING flag.
    unsafe { MoveFileExW(&source, &destination, MOVEFILE_WRITE_THROUGH) }
        .map_err(|error| std::io::Error::from_raw_os_error(error.code().0 & 0xffff))
}

#[cfg(unix)]
fn publish(staged: tempfile::NamedTempFile, path: &Path) -> std::io::Result<()> {
    staged.as_file().sync_all()?;
    staged
        .persist_noclobber(path)
        .map_err(|error| error.error)?;
    Ok(())
}

#[cfg(unix)]
fn ensure_directory(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.try_exists()? {
            ensure_directory(parent)?;
        }
        match fs::create_dir(path) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists && path.is_dir() => (),
            result => result?,
        }
        fs::File::open(parent)?.sync_all()?;
    }
    Ok(())
}

pub(crate) fn save(root: &Path, draft: &FeedbackDraft) -> Result<FeedbackRecord> {
    let text = serialize(draft)?;
    let path = root.join(format!("{}.md", draft.record_id));
    #[cfg(windows)]
    fs::create_dir_all(root).map_err(io_error)?;
    #[cfg(unix)]
    ensure_directory(root).map_err(io_error)?;
    check_outbox(root)?;
    let mut staged = tempfile::NamedTempFile::new_in(root).map_err(io_error)?;
    staged.write_all(text.as_bytes()).map_err(io_error)?;
    if let Err(error) = publish(staged, &path) {
        if error.kind() != ErrorKind::AlreadyExists {
            return Err(io_error(error));
        }
        if read_original(&path)? != text.as_bytes() {
            return Err(DesktopCommandError::state(
                DesktopErrorCode::FeedbackConflict,
                "Record ID conflict. Original preserved. Start a new record to correct it.",
            ));
        }
    }
    #[cfg(unix)]
    fs::File::open(root)
        .and_then(|dir| dir.sync_all())
        .map_err(io_error)?;
    Ok(receipt(&path, &draft.record_id, text.as_bytes()))
}

fn list(root: &Path) -> Result<Vec<FeedbackRecord>> {
    if !root.try_exists().map_err(io_error)? {
        return Ok(vec![]);
    }
    check_outbox(root)?;
    let entries = fs::read_dir(root).map_err(io_error)?;
    let mut records = vec![];
    for entry in entries {
        let path = entry.map_err(io_error)?.path();
        let Some(id) = path
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_suffix(".md"))
        else {
            continue;
        };
        if created(id).is_ok() {
            records.push(receipt(&path, id, &read_original(&path)?));
        }
    }
    records.sort_unstable_by(|a, b| b.record_id.cmp(&a.record_id));
    Ok(records)
}

#[tauri::command]
pub(crate) fn begin_feedback(window: tauri::Webview) -> Result<String> {
    main_only(window.label())?;
    Ok(new_id())
}

#[tauri::command]
pub(crate) async fn save_feedback(
    window: tauri::Webview,
    draft: FeedbackDraft,
) -> Result<FeedbackRecord> {
    let root = directory(&window)?;
    tokio::task::spawn_blocking(move || save(&root, &draft))
        .await
        .map_err(io_error)?
}

#[tauri::command]
pub(crate) async fn list_feedback(window: tauri::Webview) -> Result<Vec<FeedbackRecord>> {
    let root = directory(&window)?;
    tokio::task::spawn_blocking(move || list(&root))
        .await
        .map_err(io_error)?
}

#[cfg(test)]
pub(crate) fn sample() -> FeedbackDraft {
    FeedbackDraft {
        record_id: new_id(),
        title: "Input".into(),
        observation: "Unexpected\r\nstate\r관찰".into(),
        expected: String::new(),
        reproduction: String::new(),
        corrects: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_restart_lost_reply_and_conflict() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("outbox");
        assert!(list(&root).unwrap().is_empty());
        let mut draft = sample();
        let saved = save(&root, &draft).unwrap();
        let bytes = fs::read(&saved.path).unwrap();
        assert!(!bytes.contains(&b'\r'));
        assert_eq!(saved.sha256, format!("{:x}", Sha256::digest(&bytes)));
        fs::write(root.join(".tmp-partial"), b"incomplete").unwrap();
        assert_eq!(save(&root, &draft).unwrap(), saved);
        assert_eq!(list(&root).unwrap(), [saved]);
        draft.observation.push('!');
        assert_eq!(
            save(&root, &draft).unwrap_err().code,
            DesktopErrorCode::FeedbackConflict
        );
        let old = draft.record_id;
        assert_eq!(fs::read(root.join(format!("{old}.md"))).unwrap(), bytes);
        draft.record_id = new_id();
        draft.corrects = Some(old);
        save(&root, &draft).unwrap();
        assert_eq!(list(&root).unwrap().len(), 2);
    }

    #[test]
    fn feedback_error_wire_shape() {
        let error = serde_json::to_value(main_only("settings").unwrap_err()).unwrap();
        assert_eq!(error["kind"], "state");
        assert_eq!(error["code"], "command_unavailable");
        assert!(error["message"].is_string());
    }

    #[test]
    fn feedback_limits_and_staging_failure() {
        assert!(main_only("settings").is_err());
        assert!(main_only("main").is_ok());
        let temp = tempfile::tempdir().unwrap();
        let mut draft = sample();
        let remaining = LIMIT - serialize(&draft).unwrap().len();
        draft.observation.push_str(&"x".repeat(remaining));
        assert_eq!(serialize(&draft).unwrap().len(), LIMIT);
        draft.observation.push('!');
        assert_eq!(
            save(temp.path(), &draft).unwrap_err().code,
            DesktopErrorCode::FeedbackInvalid
        );
        draft.observation.pop();
        let blocked = temp.path().join("blocked");
        fs::write(&blocked, b"keep").unwrap();
        assert_eq!(
            save(&blocked, &draft).unwrap_err().code,
            DesktopErrorCode::FeedbackStorage
        );
        assert_eq!(fs::read(blocked).unwrap(), b"keep");
        assert_eq!(save(temp.path(), &draft).unwrap().bytes, LIMIT as u32);
        draft.record_id = "../outside".into();
        assert!(serialize(&draft).is_err());
    }
}
