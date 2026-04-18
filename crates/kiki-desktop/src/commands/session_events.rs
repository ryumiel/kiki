use crate::error::{DesktopCommandError, DesktopErrorCode};
use crate::AppState;
use std::io::{BufRead, BufReader};
use tauri::State;

use log::warn;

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
    /// For ToolExecuted: whether the intent was actually executed.
    pub executed: Option<bool>,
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
/// Parameters:
/// - `filter`: optional kind filter: `"ToolExecuted"` or `"Error"`. `None` returns both.
/// - `search`: optional case-insensitive text search applied to intent, message, trace_id.
/// - `offset`: skip the first N matching events (0-based).
/// - `limit`: max events to return (capped at 500).
/// - `session_id`: optional JSONL filename stem (e.g. "1709654321000-a1b2") to restrict
///   results to a single session file. `None` queries all sessions.
#[tauri::command]
pub fn get_session_events(
    state: State<AppState>,
    filter: Option<String>,
    search: Option<String>,
    offset: u32,
    limit: u32,
    session_id: Option<String>,
) -> Result<Vec<SessionEventDto>, DesktopCommandError> {
    let limit = limit.min(500) as usize;
    let offset = offset as usize;
    let search_lower = search.as_deref().map(|s| s.to_lowercase());

    // Find the session log directory: workspace_path / "session-logs"
    // The EventLogger writes to a session_dir passed at startup; we scan all
    // JSONL files under workspace_path/session-logs for historical queries.
    let session_logs_dir = state.workspace_path.join("session-logs");

    if !session_logs_dir.is_dir() {
        // No session logs yet — return empty list (not an error)
        return Ok(vec![]);
    }

    // Collect all .jsonl files, sorted newest-first by filename (timestamp prefix)
    let mut jsonl_files: Vec<std::path::PathBuf> = std::fs::read_dir(&session_logs_dir)
        .map_err(|e| {
            DesktopCommandError::io(
                DesktopErrorCode::ReadSessionLogsDir,
                format!("Failed to read session-logs dir: {e}"),
            )
        })?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                Some(path)
            } else {
                None
            }
        })
        .collect();

    // Sort by filename descending (newest session first)
    jsonl_files.sort_by(|a, b| b.file_name().cmp(&a.file_name()));

    // When session_id is provided, restrict to the matching file only
    if let Some(ref sid) = session_id {
        jsonl_files.retain(|p| p.file_stem().and_then(|s| s.to_str()) == Some(sid.as_str()));
    }

    let filter_kind = filter.as_deref();
    let mut result: Vec<SessionEventDto> = Vec::new();
    let mut skipped: usize = 0;

    'outer: for path in &jsonl_files {
        let file = match std::fs::File::open(path) {
            Ok(f) => f,
            Err(e) => {
                warn!("Failed to open session log {path:?}: {e}");
                continue;
            }
        };

        let reader = BufReader::new(file);
        for line in reader.lines() {
            let line = match line {
                Ok(l) if !l.trim().is_empty() => l,
                _ => continue,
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

            // Skip-then-collect: increment skipped until offset reached
            if skipped < offset {
                skipped += 1;
                continue;
            }

            result.push(SessionEventDto {
                timestamp_ms,
                kind,
                intent,
                executed,
                trace_id,
                message,
            });

            if result.len() >= limit {
                break 'outer;
            }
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

    fn parse_events(
        session_logs_dir: &std::path::Path,
        filter: Option<&str>,
        search: Option<&str>,
        offset: u32,
        limit: u32,
    ) -> Vec<SessionEventDto> {
        parse_events_with_session(session_logs_dir, filter, search, offset, limit, None)
    }

    fn parse_events_with_session(
        session_logs_dir: &std::path::Path,
        filter: Option<&str>,
        search: Option<&str>,
        offset: u32,
        limit: u32,
        session_id: Option<&str>,
    ) -> Vec<SessionEventDto> {
        // Replicate the core logic without AppState for unit testing
        let filter_kind = filter;
        let search_lower = search.map(|s| s.to_lowercase());
        let limit_usize = limit.min(500) as usize;
        let offset_usize = offset as usize;

        if !session_logs_dir.is_dir() {
            return vec![];
        }

        let mut jsonl_files: Vec<std::path::PathBuf> = std::fs::read_dir(session_logs_dir)
            .unwrap()
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                    Some(path)
                } else {
                    None
                }
            })
            .collect();
        jsonl_files.sort_by(|a, b| b.file_name().cmp(&a.file_name()));

        if let Some(sid) = session_id {
            jsonl_files.retain(|p| p.file_stem().and_then(|s| s.to_str()) == Some(sid));
        }

        let mut result: Vec<SessionEventDto> = Vec::new();
        let mut skipped: usize = 0;

        'outer: for path in &jsonl_files {
            let file = std::fs::File::open(path).unwrap();
            let reader = std::io::BufReader::new(file);
            for line in reader.lines() {
                let line = match line {
                    Ok(l) if !l.trim().is_empty() => l,
                    _ => continue,
                };
                let val: serde_json::Value = match serde_json::from_str(&line) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                let kind = match val.get("kind").and_then(|k| k.as_str()) {
                    Some(k) => k.to_string(),
                    None => continue,
                };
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
                // Skip-then-collect: increment skipped until offset reached
                if skipped < offset_usize {
                    skipped += 1;
                    continue;
                }
                result.push(SessionEventDto {
                    timestamp_ms,
                    kind,
                    intent,
                    executed,
                    trace_id,
                    message,
                });
                if result.len() >= limit_usize {
                    break 'outer;
                }
            }
        }

        result
    }

    #[test]
    fn empty_dir_returns_empty_vec() {
        let dir = make_temp_dir();
        let logs_dir = dir.path().join("session-logs");
        // Don't create session-logs dir
        let result = parse_events(&logs_dir, None, None, 0, 50);
        assert!(result.is_empty());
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
        let result = parse_events(&logs_dir, None, None, 0, 50);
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
        let result = parse_events(&logs_dir, None, None, 0, 50);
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
        let result = parse_events(&logs_dir, Some("ToolExecuted"), None, 0, 50);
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
        let result = parse_events(&logs_dir, Some("Error"), None, 0, 50);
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
        let result = parse_events(&logs_dir, None, Some("comms"), 0, 50);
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

        let page1 = parse_events(&logs_dir, None, None, 0, 3);
        assert_eq!(page1.len(), 3);

        let page2 = parse_events(&logs_dir, None, None, 3, 3);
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
        let result = parse_events(&logs_dir, None, None, 0, 50);
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn test_skip_then_collect_pagination() {
        // Verifies skip-then-collect: offset skips exactly N matched events,
        // then collects up to limit without over-reading.
        let dir = make_temp_dir();
        let logs_dir = dir.path().join("session-logs");
        std::fs::create_dir_all(&logs_dir).unwrap();
        // 20 events in a single file
        let lines: Vec<String> = (0..20_u64)
            .map(|i| {
                format!(
                    r#"{{"timestamp_ms":{i},"kind":"ToolExecuted","intent":"INTENT.{i}","executed":true,"trace_id":null}}"#
                )
            })
            .collect();
        let line_refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        write_jsonl(&logs_dir, "2000000-hh.jsonl", &line_refs);

        // offset=5, limit=5 should return events at positions 5..9
        let page = parse_events(&logs_dir, None, None, 5, 5);
        assert_eq!(page.len(), 5);
        assert_eq!(page[0].timestamp_ms, 5);
        assert_eq!(page[4].timestamp_ms, 9);

        // offset=18, limit=5 — only 2 events remain
        let tail = parse_events(&logs_dir, None, None, 18, 5);
        assert_eq!(tail.len(), 2);
        assert_eq!(tail[0].timestamp_ms, 18);
        assert_eq!(tail[1].timestamp_ms, 19);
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
        let all = parse_events(&logs_dir, None, None, 0, 50);
        assert_eq!(all.len(), 2);

        // With session_id matching first file: only that session's event
        let scoped =
            parse_events_with_session(&logs_dir, None, None, 0, 50, Some("1709654321000-a1b2"));
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped[0].intent.as_deref(), Some("COMMS.SESSION_A"));

        // With session_id matching second file
        let scoped2 =
            parse_events_with_session(&logs_dir, None, None, 0, 50, Some("1709654322000-c3d4"));
        assert_eq!(scoped2.len(), 1);
        assert_eq!(scoped2[0].intent.as_deref(), Some("COMMS.SESSION_B"));

        // Non-existent session_id returns empty
        let none = parse_events_with_session(&logs_dir, None, None, 0, 50, Some("nonexistent"));
        assert!(none.is_empty());
    }
}
