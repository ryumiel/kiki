use crate::error::{DesktopCommandError, DesktopErrorCode};
use crate::RuntimeState;
use kiki_core::session_log::open_history_file;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader};

/// A single session event returned by `get_session_events`.
///
/// Fields are flattened from the JSONL format:
/// `{ "timestamp_ms": u64, "kind": "ToolExecuted"|"Error", ...variant fields }`
#[derive(serde::Serialize, Clone, Debug)]
pub struct SessionEventDto {
    pub timestamp_ms: u64,
    pub kind: String,
    /// For ToolExecuted: the intent ID string.
    pub intent: Option<String>,
    /// Legacy success flag: also true for queued admission. Prefer outcome.
    pub executed: Option<bool>,
    pub outcome: Option<String>,
    pub blocked_reason: Option<String>,
    /// For ToolExecuted: optional trace ID linking to UX events.
    pub trace_id: Option<String>,
    /// For Error: the error message.
    pub message: Option<String>,
}

/// Query persisted session events from the JSONL event log.
///
/// Only `ToolExecuted` and `Error` events are persisted; voice/PTT/transcript
/// data is available only in the live `useSessionStore` ring buffer.
///
/// Pages visit session filenames in descending order and matching records
/// in reverse append order within each file. Increasing the offset retrieves
/// older matches while the logs are unchanged. The timeline sorts loaded
/// records chronologically for display.
///
/// Parameters:
/// - `filter`: optional kind filter: `"ToolExecuted"` or `"Error"`. `None` returns both.
/// - `search`: optional case-insensitive text search applied to intent, message, trace_id.
/// - `offset`: skip the first N matching events (0-based).
/// - `limit`: max events to return (capped at 500).
/// - `session_id`: optional JSONL filename stem (e.g. "1709654321000-a1b2") to restrict
///   results to a single session file. `None` queries all sessions.
#[tauri::command]
pub fn get_session_events(
    state: RuntimeState,
    filter: Option<String>,
    search: Option<String>,
    offset: u32,
    limit: u32,
    session_id: Option<String>,
) -> Result<Vec<SessionEventDto>, DesktopCommandError> {
    read_session_events(
        state.session_dir.as_deref(),
        filter.as_deref(),
        search.as_deref(),
        offset,
        limit,
        session_id.as_deref(),
    )
}

/// Read persisted event records from the session directory captured at startup.
///
/// The directory is supplied by runtime wiring rather than reconstructed here,
/// so historical reads use the same `AppPaths.sessions` value as `EventLogger`.
fn read_session_events(
    session_dir: Option<&std::path::Path>,
    filter: Option<&str>,
    search: Option<&str>,
    offset: u32,
    limit: u32,
    session_id: Option<&str>,
) -> Result<Vec<SessionEventDto>, DesktopCommandError> {
    let session_logs_dir = session_dir.ok_or_else(|| {
        DesktopCommandError::io(
            DesktopErrorCode::ReadSessionLogsDir,
            "Session log directory was unavailable during runtime startup",
        )
    })?;
    let directory = std::fs::read_dir(session_logs_dir).map_err(|e| {
        DesktopCommandError::io(
            DesktopErrorCode::ReadSessionLogsDir,
            format!("Failed to read session log directory {session_logs_dir:?}: {e}"),
        )
    })?;

    // Enumerate before honoring zero limit so unavailable storage cannot look empty.
    let mut jsonl_files = Vec::new();
    for entry in directory {
        let entry = entry.map_err(|e| {
            DesktopCommandError::io(
                DesktopErrorCode::ReadSessionLogsDir,
                format!("Failed to enumerate session log directory {session_logs_dir:?}: {e}"),
            )
        })?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let file_type = entry.file_type().map_err(|e| {
            DesktopCommandError::io(
                DesktopErrorCode::ReadSessionLogsDir,
                format!("Failed to inspect session log {path:?}: {e}"),
            )
        })?;
        if file_type.is_file() {
            jsonl_files.push(path);
        }
    }

    // Sort by filename descending (newest session first)
    jsonl_files.sort_by(|a, b| b.file_name().cmp(&a.file_name()));

    // When session_id is provided, restrict to the matching file only
    if let Some(sid) = session_id {
        jsonl_files.retain(|p| p.file_stem().and_then(|s| s.to_str()) == Some(sid));
    }

    let limit = limit.min(500) as usize;
    if limit == 0 {
        return Ok(Vec::new());
    }
    let mut remaining_skip = offset as usize;
    let search_lower = search.map(str::to_lowercase);
    let filter_kind = filter;
    let mut result: Vec<SessionEventDto> = Vec::new();

    for path in &jsonl_files {
        let file = open_history_file(path).map_err(|e| {
            DesktopCommandError::io(
                DesktopErrorCode::ReadSessionLogsDir,
                format!("Failed to open session log {path:?}: {e}"),
            )
        })?;

        // Logs append oldest first. Keep only the suffix that could contribute
        // to this page, without preallocating from a caller-supplied offset.
        let window = remaining_skip.saturating_add(limit - result.len());
        let mut tail = VecDeque::new();
        let reader = BufReader::new(file);
        for line in reader.lines() {
            let line = match line {
                Ok(l) if !l.trim().is_empty() => l,
                Ok(_) => continue,
                Err(e) => {
                    return Err(DesktopCommandError::io(
                        DesktopErrorCode::ReadSessionLogsDir,
                        format!("Failed to read session log {path:?}: {e}"),
                    ));
                }
            };

            let val: serde_json::Value = match serde_json::from_str(&line) {
                Ok(v) => v,
                Err(_) => continue,
            };

            let kind = match val.get("kind").and_then(|k| k.as_str()) {
                Some(k) => k.to_string(),
                None => continue,
            };

            // Apply kind filter
            if let Some(fk) = filter_kind {
                if !kind.eq_ignore_ascii_case(fk) {
                    continue;
                }
            }

            let timestamp_ms = val
                .get("timestamp_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);

            let intent = val
                .get("intent")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let executed = val.get("executed").and_then(|v| v.as_bool());
            let trace_id = val
                .get("trace_id")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let message = val
                .get("message")
                .and_then(|v| v.as_str())
                .map(str::to_string);

            // Apply text search
            if let Some(ref needle) = search_lower {
                let haystack = format!(
                    "{} {} {}",
                    intent.as_deref().unwrap_or(""),
                    trace_id.as_deref().unwrap_or(""),
                    message.as_deref().unwrap_or(""),
                )
                .to_lowercase();
                if !haystack.contains(needle.as_str()) {
                    continue;
                }
            }

            if tail.len() == window {
                tail.pop_front();
            }
            tail.push_back(SessionEventDto {
                timestamp_ms,
                kind,
                intent,
                executed,
                outcome: val
                    .get("outcome")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                blocked_reason: val
                    .get("blocked_reason")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                trace_id,
                message,
            });
        }

        let skip = remaining_skip.min(tail.len());
        remaining_skip -= skip;
        result.extend(tail.into_iter().rev().skip(skip));
        if result.len() == limit {
            break;
        }
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// Create an isolated per-test temp dir (auto-removed on drop).
    ///
    /// Bind the return value to a named local; `let _ = ...` drops (and deletes) it immediately.
    fn make_temp_dir() -> TempDir {
        TempDir::with_prefix("kiki-session-events-test-").unwrap()
    }

    fn write_jsonl(dir: &std::path::Path, filename: &str, lines: &[&str]) {
        use std::io::Write;
        let path = dir.join(filename);
        let mut f = std::fs::File::create(&path).unwrap();
        for line in lines {
            writeln!(f, "{}", line).unwrap();
        }
    }

    fn read_events(
        session_logs_dir: &std::path::Path,
        filter: Option<&str>,
        search: Option<&str>,
        offset: u32,
        limit: u32,
    ) -> Vec<SessionEventDto> {
        read_events_with_session(session_logs_dir, filter, search, offset, limit, None)
    }

    fn read_events_with_session(
        session_logs_dir: &std::path::Path,
        filter: Option<&str>,
        search: Option<&str>,
        offset: u32,
        limit: u32,
        session_id: Option<&str>,
    ) -> Vec<SessionEventDto> {
        read_session_events(
            Some(session_logs_dir),
            filter,
            search,
            offset,
            limit,
            session_id,
        )
        .unwrap()
    }

    #[test]
    fn empty_dir_returns_empty_vec() {
        let dir = make_temp_dir();
        let logs_dir = dir.path().join("session-logs");
        std::fs::create_dir_all(&logs_dir).unwrap();
        let result = read_events(&logs_dir, None, None, 0, 50);
        assert!(result.is_empty());
    }

    #[test]
    fn zero_limit_returns_empty_only_after_reading_accessible_directory() {
        let dir = make_temp_dir();
        let logs_dir = dir.path().join("session-logs");
        std::fs::create_dir_all(&logs_dir).unwrap();
        write_jsonl(
            &logs_dir,
            "1000000-zero.jsonl",
            &[r#"{"timestamp_ms":1,"kind":"Error","message":"ignored by zero limit"}"#],
        );

        let result = read_events(&logs_dir, None, None, 0, 0);
        assert!(result.is_empty());
    }

    #[test]
    fn limit_is_capped_at_five_hundred() {
        let dir = make_temp_dir();
        let logs_dir = dir.path().join("session-logs");
        std::fs::create_dir_all(&logs_dir).unwrap();
        let lines: Vec<String> = (0..501)
            .map(|i| format!(r#"{{"timestamp_ms":{i},"kind":"Error","message":"{i}"}}"#))
            .collect();
        let line_refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        write_jsonl(&logs_dir, "1000000-cap.jsonl", &line_refs);

        let result = read_events(&logs_dir, None, None, 0, 700);
        assert_eq!(result.len(), 500);
    }

    #[test]
    fn parses_tool_executed_event() {
        let dir = make_temp_dir();
        let logs_dir = dir.path().join("session-logs");
        std::fs::create_dir_all(&logs_dir).unwrap();
        write_jsonl(
            &logs_dir,
            "1000000-aa.jsonl",
            &[
                r#"{"timestamp_ms":1000,"kind":"ToolExecuted","intent":"COMMS.FOO","executed":true,"trace_id":"abc"}"#,
            ],
        );
        let result = read_events(&logs_dir, None, None, 0, 50);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].kind, "ToolExecuted");
        assert_eq!(result[0].intent.as_deref(), Some("COMMS.FOO"));
        assert_eq!(result[0].executed, Some(true));
        assert_eq!(result[0].trace_id.as_deref(), Some("abc"));
        assert_eq!(result[0].timestamp_ms, 1000);
    }

    #[test]
    fn parses_error_event() {
        let dir = make_temp_dir();
        let logs_dir = dir.path().join("session-logs");
        std::fs::create_dir_all(&logs_dir).unwrap();
        write_jsonl(
            &logs_dir,
            "1000000-bb.jsonl",
            &[r#"{"timestamp_ms":2000,"kind":"Error","message":"something went wrong"}"#],
        );
        let result = read_events(&logs_dir, None, None, 0, 50);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].kind, "Error");
        assert_eq!(result[0].message.as_deref(), Some("something went wrong"));
    }

    #[test]
    fn filter_by_kind_tool_executed() {
        let dir = make_temp_dir();
        let logs_dir = dir.path().join("session-logs");
        std::fs::create_dir_all(&logs_dir).unwrap();
        write_jsonl(
            &logs_dir,
            "1000000-cc.jsonl",
            &[
                r#"{"timestamp_ms":1,"kind":"ToolExecuted","intent":"COMMS.FOO","executed":true,"trace_id":null}"#,
                r#"{"timestamp_ms":2,"kind":"Error","message":"oops"}"#,
            ],
        );
        let result = read_events(&logs_dir, Some("ToolExecuted"), None, 0, 50);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].kind, "ToolExecuted");
    }

    #[test]
    fn filter_by_kind_error() {
        let dir = make_temp_dir();
        let logs_dir = dir.path().join("session-logs");
        std::fs::create_dir_all(&logs_dir).unwrap();
        write_jsonl(
            &logs_dir,
            "1000000-dd.jsonl",
            &[
                r#"{"timestamp_ms":1,"kind":"ToolExecuted","intent":"COMMS.FOO","executed":true,"trace_id":null}"#,
                r#"{"timestamp_ms":2,"kind":"Error","message":"oops"}"#,
            ],
        );
        let result = read_events(&logs_dir, Some("Error"), None, 0, 50);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].kind, "Error");
    }

    #[test]
    fn search_filters_by_intent() {
        let dir = make_temp_dir();
        let logs_dir = dir.path().join("session-logs");
        std::fs::create_dir_all(&logs_dir).unwrap();
        write_jsonl(
            &logs_dir,
            "1000000-ee.jsonl",
            &[
                r#"{"timestamp_ms":1,"kind":"ToolExecuted","intent":"COMMS.FOO","executed":true,"trace_id":null}"#,
                r#"{"timestamp_ms":2,"kind":"ToolExecuted","intent":"ATC.BAR","executed":true,"trace_id":null}"#,
            ],
        );
        let result = read_events(&logs_dir, None, Some("comms"), 0, 50);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].intent.as_deref(), Some("COMMS.FOO"));
    }

    #[test]
    fn pagination_offset_and_limit() {
        let dir = make_temp_dir();
        let logs_dir = dir.path().join("session-logs");
        std::fs::create_dir_all(&logs_dir).unwrap();
        let lines: Vec<String> = (0..10)
            .map(|i| {
                format!(
                    r#"{{"timestamp_ms":{i},"kind":"ToolExecuted","intent":"INTENT.{i}","executed":true,"trace_id":null}}"#
                )
            })
            .collect();
        let line_refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        write_jsonl(&logs_dir, "1000000-ff.jsonl", &line_refs);

        let page1 = read_events(&logs_dir, None, None, 0, 3);
        assert_eq!(page1.len(), 3);

        let page2 = read_events(&logs_dir, None, None, 3, 3);
        assert_eq!(page2.len(), 3);
        assert_ne!(page1[0].intent, page2[0].intent);
    }

    #[test]
    fn skips_malformed_lines() {
        let dir = make_temp_dir();
        let logs_dir = dir.path().join("session-logs");
        std::fs::create_dir_all(&logs_dir).unwrap();
        write_jsonl(
            &logs_dir,
            "1000000-gg.jsonl",
            &[
                "not-json-at-all",
                r#"{"timestamp_ms":1,"kind":"ToolExecuted","intent":"COMMS.FOO","executed":true,"trace_id":null}"#,
                "",
            ],
        );
        let result = read_events(&logs_dir, None, None, 0, 50);
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn newest_page_then_older_tail_in_one_session() {
        let dir = make_temp_dir();
        let lines: Vec<_> = (1..=60)
            .map(|i| format!(r#"{{"timestamp_ms":{i},"kind":"Error"}}"#))
            .collect();
        let refs: Vec<_> = lines.iter().map(String::as_str).collect();
        write_jsonl(dir.path(), "2000-a.jsonl", &refs);

        let page = |offset| {
            read_events_with_session(dir.path(), None, None, offset, 50, Some("2000-a"))
                .into_iter()
                .map(|event| event.timestamp_ms)
                .collect::<Vec<_>>()
        };
        assert_eq!(page(0), (11..=60).rev().collect::<Vec<_>>());
        assert_eq!(page(50), (1..=10).rev().collect::<Vec<_>>());
        assert!(page(60).is_empty());
    }

    #[test]
    fn filtered_pages_cross_files_in_reverse_append_order() {
        let dir = make_temp_dir();
        write_jsonl(
            dir.path(),
            "2000-b.jsonl",
            &[
                r#"{"timestamp_ms":1,"kind":"Error","message":"match A"}"#,
                r#"{"timestamp_ms":1,"kind":"Error","message":"MATCH B"}"#,
                r#"{"timestamp_ms":2,"kind":"ToolExecuted","intent":"match"}"#,
                r#"{"timestamp_ms":3,"kind":"Error","message":"other"}"#,
            ],
        );
        write_jsonl(
            dir.path(),
            "1000-a.jsonl",
            &[
                r#"{"timestamp_ms":4,"kind":"Error","message":"match C"}"#,
                r#"{"timestamp_ms":5,"kind":"Error","message":"match D"}"#,
            ],
        );

        let page = |offset, session| {
            read_events_with_session(dir.path(), Some("error"), Some("Match"), offset, 3, session)
                .into_iter()
                .map(|event| event.message.unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(page(0, None), ["MATCH B", "match A", "match D"]);
        assert_eq!(page(3, None), ["match C"]);
        assert_eq!(page(1, Some("1000-a")), ["match C"]);
        assert!(page(u32::MAX, None).is_empty());
    }

    #[test]
    fn test_session_id_filter() {
        // Verifies that session_id restricts results to the matching JSONL file only.
        let dir = make_temp_dir();
        let logs_dir = dir.path().join("session-logs");
        std::fs::create_dir_all(&logs_dir).unwrap();

        write_jsonl(
            &logs_dir,
            "1709654321000-a1b2.jsonl",
            &[
                r#"{"timestamp_ms":100,"kind":"ToolExecuted","intent":"COMMS.SESSION_A","executed":true,"trace_id":null}"#,
            ],
        );
        write_jsonl(
            &logs_dir,
            "1709654322000-c3d4.jsonl",
            &[
                r#"{"timestamp_ms":200,"kind":"ToolExecuted","intent":"COMMS.SESSION_B","executed":true,"trace_id":null}"#,
            ],
        );

        // Without session_id: both events returned (sorted newest-first)
        let all = read_events(&logs_dir, None, None, 0, 50);
        assert_eq!(all.len(), 2);

        // With session_id matching first file: only that session's event
        let scoped =
            read_events_with_session(&logs_dir, None, None, 0, 50, Some("1709654321000-a1b2"));
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped[0].intent.as_deref(), Some("COMMS.SESSION_A"));

        // With session_id matching second file
        let scoped2 =
            read_events_with_session(&logs_dir, None, None, 0, 50, Some("1709654322000-c3d4"));
        assert_eq!(scoped2.len(), 1);
        assert_eq!(scoped2[0].intent.as_deref(), Some("COMMS.SESSION_B"));

        // Non-existent session_id returns empty
        let none = read_events_with_session(&logs_dir, None, None, 0, 50, Some("nonexistent"));
        assert!(none.is_empty());
    }

    #[test]
    fn production_reader_retrieves_event_logger_records_after_drop() {
        use kiki_core::logging::{EventLogger, ToolLog};

        let root = make_temp_dir();
        let session_dir = root.path().join("data").join("sessions");
        assert!(
            !session_dir.exists(),
            "the logger must prepare an initially absent nested session directory"
        );
        {
            let logger = EventLogger::new(Some(session_dir.clone()));
            logger.record_tool(ToolLog {
                intent: "COMMS.REQUEST_TAKEOFF",
                executed: true,
                outcome: Some(kiki_core::contracts::ToolOutcome::Queued),
                blocked_reason: None,
                trace_id: Some("trace-alpha"),
            });
            logger.record_error("radio unavailable");
        }

        let events = read_session_events(Some(&session_dir), None, None, 0, 50, None).unwrap();

        assert_eq!(events.len(), 2);
        assert_eq!(events[1].intent.as_deref(), Some("COMMS.REQUEST_TAKEOFF"));
        assert_eq!(events[1].trace_id.as_deref(), Some("trace-alpha"));
        assert_eq!(events[1].outcome.as_deref(), Some("queued"));
        assert_eq!(events[0].message.as_deref(), Some("radio unavailable"));
    }

    #[test]
    fn production_reader_reports_unavailable_and_non_directory_paths() {
        use kiki_core::logging::EventLogger;

        let dir = make_temp_dir();
        let missing = dir.path().join("missing");
        let unavailable = read_session_events(None, None, None, 0, 50, None).unwrap_err();
        let missing_error =
            read_session_events(Some(&missing), None, None, 0, 50, None).unwrap_err();
        assert!(
            !missing.exists(),
            "query must not create the missing directory"
        );
        let file = dir.path().join("not-a-directory");
        std::fs::write(&file, "not a directory").unwrap();
        let file_error = read_session_events(Some(&file), None, None, 0, 50, None).unwrap_err();

        let obstacle = dir.path().join("data");
        std::fs::write(&obstacle, "preserve this obstacle").unwrap();
        let blocked_session_dir = obstacle.join("sessions");
        let logger = EventLogger::new(Some(blocked_session_dir.clone()));
        logger.record_error("logging remains nonfatal when storage is blocked");
        let blocked_error =
            read_session_events(Some(&blocked_session_dir), None, None, 0, 50, None).unwrap_err();
        assert!(obstacle.is_file());
        assert_eq!(
            std::fs::read_to_string(&obstacle).unwrap(),
            "preserve this obstacle"
        );
        assert!(!blocked_session_dir.exists());

        for error in [unavailable, missing_error, file_error, blocked_error] {
            assert_eq!(error.code, DesktopErrorCode::ReadSessionLogsDir);
        }
    }

    #[test]
    fn production_reader_reports_line_io_errors_without_partial_success() {
        let dir = make_temp_dir();
        let logs_dir = dir.path().join("session-logs");
        std::fs::create_dir_all(&logs_dir).unwrap();
        write_jsonl(
            &logs_dir,
            "2000000-readable.jsonl",
            &[r#"{"timestamp_ms":1,"kind":"Error","message":"read first"}"#],
        );
        std::fs::write(logs_dir.join("1000000-invalid.jsonl"), [0xff, b'\n']).unwrap();

        let error = read_session_events(Some(&logs_dir), None, None, 0, 50, None).unwrap_err();
        assert_eq!(error.code, DesktopErrorCode::ReadSessionLogsDir);
    }

    #[test]
    fn production_reader_ignores_jsonl_directories_but_keeps_regular_entries() {
        let dir = make_temp_dir();
        std::fs::create_dir(dir.path().join("9000000-directory.jsonl")).unwrap();
        write_jsonl(
            dir.path(),
            "1000000-readable.jsonl",
            &[r#"{"kind":"Error","message":"regular"}"#],
        );
        let events = read_session_events(Some(dir.path()), None, None, 0, 50, None).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].message.as_deref(), Some("regular"));
    }

    #[cfg(unix)]
    #[test]
    fn production_reader_ignores_links_to_records_outside_the_selected_directory() {
        let dir = make_temp_dir();
        let history = dir.path().join("history");
        std::fs::create_dir(&history).unwrap();
        write_jsonl(
            dir.path(),
            "outside.jsonl",
            &[r#"{"kind":"Error","message":"outside"}"#],
        );
        write_jsonl(
            &history,
            "inside.jsonl",
            &[r#"{"kind":"Error","message":"inside"}"#],
        );
        std::os::unix::fs::symlink(dir.path().join("outside.jsonl"), history.join("link.jsonl"))
            .unwrap();
        let events = read_session_events(Some(&history), None, None, 0, 50, None).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].message.as_deref(), Some("inside"));
    }

    #[test]
    fn production_reader_never_queries_legacy_session_logs() {
        let root = make_temp_dir();
        let captured_dir = root.path().join("captured-sessions");
        let legacy_dir = root.path().join("session-logs");
        std::fs::create_dir_all(&captured_dir).unwrap();
        std::fs::create_dir_all(&legacy_dir).unwrap();
        write_jsonl(
            &legacy_dir,
            "1000000-legacy.jsonl",
            &[r#"{"timestamp_ms":1,"kind":"Error","message":"legacy"}"#],
        );

        let events = read_session_events(Some(&captured_dir), None, None, 0, 50, None).unwrap();
        assert!(events.is_empty());
    }
}
