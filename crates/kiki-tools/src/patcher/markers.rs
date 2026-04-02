use super::backup::BackupStoreError;
use super::lua_files::{render_append_managed_blocks, strip_utf8_bom, LuaContentSpec};
use super::plan::PlannedPatchFile;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io;
use std::path::Path;

// ========================
// Marker Format Types
// ========================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerFormat {
    KikiV1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedMarkerBlock {
    pub block_id: String,
    pub format_version: u32,
    pub declared_hash: String,
    /// Byte range of the payload content (between marker lines, exclusive of
    /// the newlines that separate the payload from the marker lines).
    pub payload_span: std::ops::Range<usize>,
    /// Byte range of the entire marker block including BEGIN and END lines
    /// (exclusive of any trailing newline after the END line).
    pub full_span: std::ops::Range<usize>,
}

const MARKER_BEGIN_PREFIX: &str = "-- KIKI:PATCH:BEGIN ";
const MARKER_END_PREFIX: &str = "-- KIKI:PATCH:END ";
const MARKER_VERSION: u32 = 1;

// ========================
// Marker Parser
// ========================

/// Scan content for Kiki structured marker blocks. Returns all matched
/// BEGIN/END pairs. Unmatched markers are silently ignored.
pub(crate) fn parse_marker_blocks(content: &[u8]) -> Vec<ParsedMarkerBlock> {
    let mut blocks = Vec::new();
    // pending: (block_id, version, hash, full_start_byte, payload_start_byte)
    let mut pending: Vec<(String, u32, String, usize, usize)> = Vec::new();

    let mut pos = 0;
    loop {
        if pos >= content.len() {
            break;
        }
        let line_start = pos;

        // Find end of line (\n or EOF)
        let newline_pos = content[pos..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|i| pos + i);
        let next_line_start = match newline_pos {
            Some(nl) => nl + 1,
            None => content.len(),
        };
        // Line content end (strip trailing \r for CRLF)
        let content_end = match newline_pos {
            Some(nl) if nl > pos && content[nl - 1] == b'\r' => nl - 1,
            Some(nl) => nl,
            None => content.len(),
        };

        if let Ok(line_str) = std::str::from_utf8(&content[line_start..content_end]) {
            let trimmed = line_str.trim();

            if let Some(rest) = trimmed.strip_prefix(MARKER_BEGIN_PREFIX) {
                if let Some((block_id, version, hash)) = parse_begin_attributes(rest) {
                    let payload_start = next_line_start.min(content.len());
                    pending.push((block_id, version, hash, line_start, payload_start));
                }
            } else if let Some(rest) = trimmed.strip_prefix(MARKER_END_PREFIX) {
                let end_block_id = parse_end_block_id(rest);
                if let Some(idx) = pending
                    .iter()
                    .rposition(|(id, _, _, _, _)| id == &end_block_id)
                {
                    let (block_id, format_version, declared_hash, full_start, payload_start) =
                        pending.remove(idx);

                    // Payload ends just before the line separator preceding the END line.
                    let payload_end = skip_back_line_separator(content, line_start);

                    blocks.push(ParsedMarkerBlock {
                        block_id,
                        format_version,
                        declared_hash,
                        payload_span: payload_start..payload_end.max(payload_start),
                        full_span: full_start..content_end,
                    });
                }
            }
        }

        pos = next_line_start;
        if newline_pos.is_none() {
            break;
        }
    }

    blocks
}

/// Given the byte offset where a line starts, return the end-of-content
/// offset for the previous line (excluding its line terminator).
fn skip_back_line_separator(content: &[u8], line_start: usize) -> usize {
    if line_start == 0 {
        return 0;
    }
    let mut end = line_start;
    if end > 0 && content[end - 1] == b'\n' {
        end -= 1;
        if end > 0 && content[end - 1] == b'\r' {
            end -= 1;
        }
    }
    end
}

fn parse_begin_attributes(rest: &str) -> Option<(String, u32, String)> {
    let mut block_id = None;
    let mut version = None;
    let mut hash = None;

    for part in rest.split_whitespace() {
        if let Some(val) = part.strip_prefix("block=") {
            block_id = Some(val.to_string());
        } else if let Some(val) = part.strip_prefix("v=") {
            version = val.parse::<u32>().ok();
        } else if let Some(val) = part.strip_prefix("sha256=") {
            hash = Some(val.to_string());
        }
    }

    Some((block_id?, version?, hash?))
}

fn parse_end_block_id(rest: &str) -> String {
    rest.trim()
        .strip_prefix("block=")
        .unwrap_or(rest.trim())
        .to_string()
}

// ========================
// Marker Hash Verification
// ========================

/// Verify that the payload content between markers matches the declared hash.
pub(crate) fn verify_marker_hash(content: &[u8], block: &ParsedMarkerBlock) -> bool {
    let payload = &content[block.payload_span.clone()];
    let normalized = normalize_crlf_to_lf(payload);
    sha256_hex(&normalized) == block.declared_hash
}

// ========================
// Marker Writer
// ========================

/// Wrap a payload with Kiki structured marker lines. The payload is
/// CRLF-normalized to LF before hashing and writing.
pub(crate) fn wrap_block_with_markers(block_id: &str, payload: &[u8]) -> Vec<u8> {
    let normalized = normalize_crlf_to_lf(payload);
    let hash = sha256_hex(&normalized);
    let begin_line =
        format!("-- KIKI:PATCH:BEGIN block={block_id} v={MARKER_VERSION} sha256={hash}");
    let end_line = format!("-- KIKI:PATCH:END block={block_id}");

    let mut out = Vec::new();
    out.extend_from_slice(begin_line.as_bytes());
    out.push(b'\n');
    out.extend_from_slice(&normalized);
    // Always add a separator newline before END, even if payload already
    // ends with \n. This keeps the hash domain unambiguous: payload_span
    // captures exactly the normalized payload bytes.
    out.push(b'\n');
    out.extend_from_slice(end_line.as_bytes());
    out
}

fn normalize_crlf_to_lf(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
            out.push(b'\n');
            i += 2;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

// ========================
// Marker-aware Strip
// ========================

/// Remove marker-wrapped blocks by their IDs from the content. Returns `None`
/// if none of the requested block IDs were found.
pub(crate) fn strip_marker_blocks(content: &[u8], block_ids: &[&str]) -> Option<Vec<u8>> {
    let parsed = parse_marker_blocks(content);
    let mut spans_to_remove: Vec<std::ops::Range<usize>> = Vec::new();

    for block in parsed
        .iter()
        .filter(|b| block_ids.contains(&b.block_id.as_str()))
    {
        let mut remove_start = block.full_span.start;
        let mut remove_end = block.full_span.end;

        // Remove exactly one surrounding line separator to avoid leaving
        // a blank line. Prefer consuming the preceding newline; fall back
        // to the trailing newline when the block starts at byte 0.
        if remove_start > 0 && content[remove_start - 1] == b'\n' {
            remove_start -= 1;
            if remove_start > 0 && content[remove_start - 1] == b'\r' {
                remove_start -= 1;
            }
        } else {
            if remove_end < content.len() && content[remove_end] == b'\r' {
                remove_end += 1;
            }
            if remove_end < content.len() && content[remove_end] == b'\n' {
                remove_end += 1;
            }
        }

        spans_to_remove.push(remove_start..remove_end);
    }

    if spans_to_remove.is_empty() {
        return None;
    }

    spans_to_remove.sort_by_key(|s| s.start);

    let mut out = Vec::with_capacity(content.len());
    let mut cursor = 0;
    for span in &spans_to_remove {
        let start = span.start.max(cursor);
        if start > cursor {
            out.extend_from_slice(&content[cursor..start]);
        }
        cursor = span.end.max(cursor);
    }
    if cursor < content.len() {
        out.extend_from_slice(&content[cursor..]);
    }

    // Trim trailing newlines
    while out.last() == Some(&b'\n') {
        out.pop();
    }
    while out.last() == Some(&b'\r') {
        out.pop();
    }

    Some(out)
}

// ========================
// Hash utility (moved from backup.rs)
// ========================

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

// ========================
// Text normalization (moved from backup.rs)
// ========================

pub(crate) fn normalize_lua_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}

// ========================
// Byte search utilities (moved from backup.rs)
// ========================

pub(crate) fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

pub(crate) fn count_bytes(haystack: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() || haystack.len() < needle.len() {
        return 0;
    }
    haystack
        .windows(needle.len())
        .filter(|window| *window == needle)
        .count()
}

// ========================
// Legacy marker heuristics (moved from backup.rs)
// ========================

pub(crate) fn append_explicit_marker_lines(block_text: &str) -> Vec<String> {
    block_text
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.starts_with("--")
                && (trimmed.contains(" BEGIN ") || trimmed.contains(" END "))
            {
                Some(trimmed.to_string())
            } else {
                None
            }
        })
        .collect()
}

pub(crate) fn append_partial_edge_snippets(block_text: &str) -> Vec<String> {
    const EDGE_LINE_COUNT: usize = 3;

    let non_empty_lines: Vec<&str> = block_text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if non_empty_lines.len() < EDGE_LINE_COUNT {
        return Vec::new();
    }

    vec![non_empty_lines[..EDGE_LINE_COUNT].join("\n")]
}

// ========================
// Block byte operations (moved from backup.rs)
// ========================

pub(crate) fn strip_single_block_bytes(target: &[u8], block: &[u8]) -> Option<Vec<u8>> {
    let index = find_bytes(target, block)?;
    let mut stripped = Vec::with_capacity(target.len().saturating_sub(block.len() + 1));
    let remove_start = if index > 0 && target[index - 1] == b'\n' {
        if index > 1 && target[index - 2] == b'\r' {
            index - 2
        } else {
            index - 1
        }
    } else {
        index
    };
    stripped.extend_from_slice(&target[..remove_start]);
    stripped.extend_from_slice(&target[index + block.len()..]);
    Some(stripped)
}

pub(crate) fn validate_append_block_definitions(
    file: &PlannedPatchFile,
    blocks: &[Vec<u8>],
) -> Result<(), BackupStoreError> {
    for (index, block) in blocks.iter().enumerate() {
        if block.is_empty() {
            return Err(saved_games_append_error(
                file,
                "managed Saved Games append block was empty",
            ));
        }
        for other in blocks.iter().skip(index + 1) {
            if find_bytes(block, other).is_some() || find_bytes(other, block).is_some() {
                return Err(saved_games_append_error(
                    file,
                    "managed Saved Games append blocks overlap and cannot be inspected safely",
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn read_append_managed_block_bytes(
    file: &PlannedPatchFile,
    override_dir: Option<&Path>,
) -> Result<Vec<Vec<u8>>, BackupStoreError> {
    let blocks = render_append_managed_blocks(file.definition, override_dir).map_err(|source| {
        BackupStoreError::io(
            "failed to render managed append blocks",
            &file.target_path,
            source,
        )
    })?;
    validate_append_block_definitions(file, &blocks)?;
    Ok(blocks)
}

// ========================
// Block occurrence analysis (moved from backup.rs)
// ========================

pub(crate) fn append_block_occurrences(
    file: &PlannedPatchFile,
    target: &[u8],
    override_dir: Option<&Path>,
) -> Result<Vec<usize>, BackupStoreError> {
    read_append_managed_block_bytes(file, override_dir).map(|blocks| {
        blocks
            .iter()
            .map(|block| {
                if block.is_empty() {
                    0
                } else {
                    count_bytes(target, block)
                }
            })
            .collect()
    })
}

pub(crate) fn append_blocks_present_once(
    file: &PlannedPatchFile,
    target: &[u8],
    override_dir: Option<&Path>,
) -> Result<bool, BackupStoreError> {
    let occurrences = append_block_occurrences(file, target, override_dir)?;
    Ok(!occurrences.is_empty() && occurrences.iter().all(|count| *count == 1))
}

pub(crate) fn has_any_append_blocks(
    file: &PlannedPatchFile,
    target: &[u8],
    override_dir: Option<&Path>,
) -> Result<bool, BackupStoreError> {
    Ok(append_block_occurrences(file, target, override_dir)?
        .into_iter()
        .any(|count| count > 0))
}

pub(crate) fn has_append_duplicate_blocks(
    file: &PlannedPatchFile,
    target: &[u8],
    override_dir: Option<&Path>,
) -> Result<bool, BackupStoreError> {
    Ok(append_block_occurrences(file, target, override_dir)?
        .into_iter()
        .any(|count| count > 1))
}

pub(crate) fn has_append_partial_markers(
    file: &PlannedPatchFile,
    target: &[u8],
    override_dir: Option<&Path>,
) -> Result<bool, BackupStoreError> {
    let target_text = normalize_lua_text(target);
    for block in read_append_managed_block_bytes(file, override_dir)? {
        let block_text = normalize_lua_text(&block);
        if target_text.contains(&block_text) {
            continue;
        }

        for marker in append_explicit_marker_lines(&block_text) {
            if target_text.contains(&marker) {
                return Ok(true);
            }
        }

        for snippet in append_partial_edge_snippets(&block_text) {
            if target_text.contains(&snippet) {
                return Ok(true);
            }
        }
    }

    Ok(false)
}

// ========================
// Strip operations (moved from backup.rs)
// ========================

pub(crate) fn strip_append_signature_bytes(
    file: &PlannedPatchFile,
    target: &[u8],
    override_dir: Option<&Path>,
) -> Result<Option<Vec<u8>>, BackupStoreError> {
    // Marker-first: if Kiki structured markers are present, use span-based
    // removal and do NOT fall through to legacy strip.
    let expected_ids = managed_block_ids(file);
    if !expected_ids.is_empty() {
        let parsed = parse_marker_blocks(target);
        let has_kiki_markers = parsed
            .iter()
            .any(|b| expected_ids.contains(&b.block_id.as_str()));
        if has_kiki_markers {
            let id_refs: Vec<&str> = expected_ids.to_vec();
            return Ok(strip_marker_blocks(target, &id_refs));
        }
        // Detect unmatched BEGIN markers (BEGIN without END) — these indicate
        // malformed marker content that should not fall through to legacy.
        if has_unmatched_begin_markers(target, &expected_ids, &parsed) {
            return Err(saved_games_append_error(
                file,
                "malformed managed marker content: BEGIN without matching END marker",
            ));
        }
    }

    // Legacy fallback: byte-matching strip
    if has_append_duplicate_blocks(file, target, override_dir)? {
        return Err(saved_games_append_error(
            file,
            "managed Saved Games append block appeared multiple times in the current file",
        ));
    }

    let mut stripped = strip_utf8_bom(target).to_vec();
    let mut removed_any = false;
    for block in read_append_managed_block_bytes(file, override_dir)? {
        if block.is_empty() {
            continue;
        }
        if let Some(next) = strip_single_block_bytes(&stripped, &block) {
            stripped = next;
            removed_any = true;
        }
    }

    if removed_any {
        while stripped.last() == Some(&b'\n') {
            stripped.pop();
        }
        while stripped.last() == Some(&b'\r') {
            stripped.pop();
        }
        return Ok(Some(stripped));
    }

    Ok(None)
}

// ========================
// Helpers
// ========================

/// Check if there are BEGIN markers for any expected block IDs that were not
/// matched by the parser (i.e., BEGIN without a corresponding END).
fn has_unmatched_begin_markers(
    content: &[u8],
    expected_ids: &[&str],
    parsed: &[ParsedMarkerBlock],
) -> bool {
    let text = String::from_utf8_lossy(content);
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix(MARKER_BEGIN_PREFIX) {
            if let Some((block_id, _, _)) = parse_begin_attributes(rest) {
                if expected_ids.contains(&block_id.as_str())
                    && !parsed.iter().any(|b| b.block_id == block_id)
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Extract managed block IDs from a planned append-mode file.
pub(crate) fn managed_block_ids(file: &PlannedPatchFile) -> Vec<&'static str> {
    match file.definition.content {
        LuaContentSpec::Append(spec) => spec.managed_blocks.iter().map(|b| b.id).collect(),
        _ => Vec::new(),
    }
}

pub(crate) fn saved_games_append_error(
    file: &PlannedPatchFile,
    message: &'static str,
) -> BackupStoreError {
    BackupStoreError::io(
        message,
        &file.target_path,
        io::Error::new(io::ErrorKind::InvalidData, message),
    )
}

// ========================
// Dual-read dispatch (marker-first, legacy-fallback)
// ========================

/// Result of classifying a target file's append content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AppendBlockStatus {
    /// Kiki structured markers were found for this file's managed blocks.
    MarkerDetected {
        blocks: Vec<ParsedMarkerBlock>,
        all_valid: bool,
        has_duplicates: bool,
        missing_ids: Vec<String>,
        present_ids: Vec<String>,
    },
    /// No Kiki markers found, but legacy byte-matching detected content.
    LegacyDetected {
        present_once: bool,
        has_any: bool,
        has_duplicates: bool,
        has_partial: bool,
    },
    /// Neither marker-based nor legacy detection found any managed content.
    Absent,
}

/// Classify a target file's append content using marker-first dispatch.
/// If any Kiki markers match the file's managed block IDs, returns
/// `MarkerDetected` and does NOT fall through to legacy detection.
pub(crate) fn classify_append_content(
    file: &PlannedPatchFile,
    target: &[u8],
    override_dir: Option<&Path>,
) -> Result<AppendBlockStatus, BackupStoreError> {
    let expected_ids = managed_block_ids(file);
    if expected_ids.is_empty() {
        return Ok(AppendBlockStatus::Absent);
    }

    // Marker-first: parse for Kiki structured markers
    let parsed = parse_marker_blocks(target);
    let matched: Vec<&ParsedMarkerBlock> = parsed
        .iter()
        .filter(|b| expected_ids.contains(&b.block_id.as_str()))
        .collect();

    if !matched.is_empty() {
        let present_ids: Vec<String> = matched.iter().map(|b| b.block_id.clone()).collect();
        let missing_ids: Vec<String> = expected_ids
            .iter()
            .filter(|id| !present_ids.iter().any(|p| p == *id))
            .map(|id| id.to_string())
            .collect();
        let all_valid = matched.iter().all(|b| verify_marker_hash(target, b));
        // Detect duplicate block IDs (same ID appearing more than once)
        let has_duplicates = {
            let mut seen = std::collections::HashSet::new();
            matched.iter().any(|b| !seen.insert(&b.block_id))
        };
        let blocks = matched.into_iter().cloned().collect();
        return Ok(AppendBlockStatus::MarkerDetected {
            blocks,
            all_valid,
            has_duplicates,
            missing_ids,
            present_ids,
        });
    }

    // Check for unmatched BEGIN markers (BEGIN without matching END) for
    // expected block IDs. These indicate partial/corrupt marker content
    // and should not fall through to legacy detection.
    if has_unmatched_begin_markers(target, &expected_ids, &parsed) {
        return Ok(AppendBlockStatus::MarkerDetected {
            blocks: vec![],
            all_valid: false,
            has_duplicates: false,
            missing_ids: expected_ids.iter().map(|s| s.to_string()).collect(),
            present_ids: vec![],
        });
    }

    // Legacy fallback: byte-matching detection
    let has_dup = has_append_duplicate_blocks(file, target, override_dir)?;
    if has_dup {
        return Ok(AppendBlockStatus::LegacyDetected {
            present_once: false,
            has_any: true,
            has_duplicates: true,
            has_partial: false,
        });
    }

    let present_once = append_blocks_present_once(file, target, override_dir)?;
    if present_once {
        return Ok(AppendBlockStatus::LegacyDetected {
            present_once: true,
            has_any: true,
            has_duplicates: false,
            has_partial: false,
        });
    }

    let has_any = has_any_append_blocks(file, target, override_dir)?;
    if has_any {
        return Ok(AppendBlockStatus::LegacyDetected {
            present_once: false,
            has_any: true,
            has_duplicates: false,
            has_partial: false,
        });
    }

    let has_partial = has_append_partial_markers(file, target, override_dir)?;
    if has_partial {
        return Ok(AppendBlockStatus::LegacyDetected {
            present_once: false,
            has_any: false,
            has_duplicates: false,
            has_partial: true,
        });
    }

    Ok(AppendBlockStatus::Absent)
}

// ========================
// Tests
// ========================

#[cfg(test)]
mod tests {
    use super::*;

    // --- Marker parser tests ---

    #[test]
    fn parse_valid_single_block() {
        let content =
            b"-- KIKI:PATCH:BEGIN block=test-block v=1 sha256=abc123\npayload here\n-- KIKI:PATCH:END block=test-block";
        let blocks = parse_marker_blocks(content);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].block_id, "test-block");
        assert_eq!(blocks[0].format_version, 1);
        assert_eq!(blocks[0].declared_hash, "abc123");
        let payload = &content[blocks[0].payload_span.clone()];
        assert_eq!(payload, b"payload here");
    }

    #[test]
    fn parse_valid_multi_block() {
        let content = b"before\n\
            -- KIKI:PATCH:BEGIN block=a v=1 sha256=h1\n\
            block a\n\
            -- KIKI:PATCH:END block=a\n\
            middle\n\
            -- KIKI:PATCH:BEGIN block=b v=1 sha256=h2\n\
            block b\n\
            -- KIKI:PATCH:END block=b\n\
            after";
        let blocks = parse_marker_blocks(content);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].block_id, "a");
        assert_eq!(blocks[1].block_id, "b");
        let payload_a = &content[blocks[0].payload_span.clone()];
        let payload_b = &content[blocks[1].payload_span.clone()];
        assert_eq!(payload_a, b"block a");
        assert_eq!(payload_b, b"block b");
    }

    #[test]
    fn parse_unmatched_begin_ignored() {
        let content = b"-- KIKI:PATCH:BEGIN block=orphan v=1 sha256=h\npayload\n";
        let blocks = parse_marker_blocks(content);
        assert!(blocks.is_empty());
    }

    #[test]
    fn parse_unmatched_end_ignored() {
        let content = b"-- KIKI:PATCH:END block=orphan\n";
        let blocks = parse_marker_blocks(content);
        assert!(blocks.is_empty());
    }

    #[test]
    fn parse_empty_payload() {
        let hash = sha256_hex(b"");
        let input = format!(
            "-- KIKI:PATCH:BEGIN block=empty v=1 sha256={hash}\n-- KIKI:PATCH:END block=empty"
        );
        let blocks = parse_marker_blocks(input.as_bytes());
        assert_eq!(blocks.len(), 1);
        let payload = &input.as_bytes()[blocks[0].payload_span.clone()];
        assert!(payload.is_empty());
        assert!(verify_marker_hash(input.as_bytes(), &blocks[0]));
    }

    #[test]
    fn parse_crlf_content() {
        let content =
            b"-- KIKI:PATCH:BEGIN block=crlf v=1 sha256=h\r\npayload line\r\n-- KIKI:PATCH:END block=crlf\r\n";
        let blocks = parse_marker_blocks(content);
        assert_eq!(blocks.len(), 1);
        let payload = &content[blocks[0].payload_span.clone()];
        assert_eq!(payload, b"payload line");
    }

    // --- Marker writer + round-trip tests ---

    #[test]
    fn wrap_and_parse_roundtrip() {
        let payload = b"line 1\nline 2\nline 3";
        let wrapped = wrap_block_with_markers("test", payload);
        let blocks = parse_marker_blocks(&wrapped);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].block_id, "test");
        assert!(verify_marker_hash(&wrapped, &blocks[0]));
    }

    #[test]
    fn wrap_and_parse_roundtrip_crlf_input() {
        let payload = b"line 1\r\nline 2\r\nline 3";
        let wrapped = wrap_block_with_markers("test", payload);
        let blocks = parse_marker_blocks(&wrapped);
        assert_eq!(blocks.len(), 1);
        assert!(verify_marker_hash(&wrapped, &blocks[0]));
    }

    #[test]
    fn hash_stability_across_line_endings() {
        let lf_payload = b"line 1\nline 2";
        let crlf_payload = b"line 1\r\nline 2";
        let wrapped_lf = wrap_block_with_markers("test", lf_payload);
        let wrapped_crlf = wrap_block_with_markers("test", crlf_payload);
        let blocks_lf = parse_marker_blocks(&wrapped_lf);
        let blocks_crlf = parse_marker_blocks(&wrapped_crlf);
        assert_eq!(blocks_lf[0].declared_hash, blocks_crlf[0].declared_hash);
    }

    #[test]
    fn wrap_payload_with_trailing_newline() {
        let payload = b"content\n";
        let wrapped = wrap_block_with_markers("test", payload);
        let blocks = parse_marker_blocks(&wrapped);
        assert_eq!(blocks.len(), 1);
        assert!(verify_marker_hash(&wrapped, &blocks[0]));
    }

    // --- strip_marker_blocks tests ---

    #[test]
    fn strip_single_marker_block() {
        let payload = b"payload data";
        let wrapped = wrap_block_with_markers("x", payload);
        let content = [b"before\n" as &[u8], &wrapped, b"\nafter"].concat();
        let stripped = strip_marker_blocks(&content, &["x"]);
        assert!(stripped.is_some());
        assert_eq!(stripped.unwrap(), b"before\nafter");
    }

    #[test]
    fn strip_nonexistent_block_returns_none() {
        let content = b"just some content";
        let stripped = strip_marker_blocks(content, &["nonexistent"]);
        assert!(stripped.is_none());
    }

    // --- Edge case tests ---

    #[test]
    fn crlf_target_file_roundtrip() {
        let payload = b"line 1\r\nline 2\r\nline 3";
        let wrapped = wrap_block_with_markers("crlf-test", payload);
        // Simulate a file with CRLF that was re-saved
        let crlf_wrapped = String::from_utf8_lossy(&wrapped).replace('\n', "\r\n");
        let blocks = parse_marker_blocks(crlf_wrapped.as_bytes());
        assert_eq!(blocks.len(), 1);
        assert!(verify_marker_hash(crlf_wrapped.as_bytes(), &blocks[0]));
    }

    #[test]
    fn bom_prefixed_target_with_marker_on_later_line() {
        let payload = b"content";
        let wrapped = wrap_block_with_markers("bom-test", payload);
        let mut content = vec![0xEF, 0xBB, 0xBF]; // UTF-8 BOM
        content.extend_from_slice(b"header\n");
        content.extend_from_slice(&wrapped);
        let blocks = parse_marker_blocks(&content);
        assert_eq!(blocks.len(), 1);
        assert!(verify_marker_hash(&content, &blocks[0]));
    }

    #[test]
    fn corrupted_hash_detected() {
        let payload = b"original content";
        let wrapped = wrap_block_with_markers("corrupt", payload);
        // Tamper with the hash in the BEGIN line
        let wrapped_str = String::from_utf8_lossy(&wrapped).to_string();
        let tampered = wrapped_str.replacen("sha256=", "sha256=0000", 1);
        let blocks = parse_marker_blocks(tampered.as_bytes());
        assert_eq!(blocks.len(), 1);
        assert!(!verify_marker_hash(tampered.as_bytes(), &blocks[0]));
    }

    #[test]
    fn tampered_payload_detected() {
        let payload = b"original content";
        let wrapped = wrap_block_with_markers("tamper", payload);
        let wrapped_str = String::from_utf8(wrapped).unwrap();
        let tampered = wrapped_str.replace("original content", "MODIFIED content");
        let blocks = parse_marker_blocks(tampered.as_bytes());
        assert_eq!(blocks.len(), 1);
        assert!(!verify_marker_hash(tampered.as_bytes(), &blocks[0]));
    }

    #[test]
    fn duplicate_marker_blocks_parsed_separately() {
        let block = wrap_block_with_markers("dup", b"payload");
        let content = [&block[..], b"\n", &block[..]].concat();
        let blocks = parse_marker_blocks(&content);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].block_id, "dup");
        assert_eq!(blocks[1].block_id, "dup");
    }

    #[test]
    fn vaicom_markers_not_matched_by_kiki_parser() {
        // VAICOM uses --[[ VAICOM BEGIN ... ]] style, which should NOT match
        let content = b"--[[ VAICOM BEGIN EXPORT BLOCK ]]\nsome vaicom content\n--[[ VAICOM END EXPORT BLOCK ]]";
        let blocks = parse_marker_blocks(content);
        assert!(blocks.is_empty());
    }

    #[test]
    fn strip_marker_blocks_preserves_surrounding_content() {
        let block = wrap_block_with_markers("mid", b"payload");
        let content = [
            b"-- header\nlocal x = 1\n" as &[u8],
            &block,
            b"\nlocal y = 2\n-- footer",
        ]
        .concat();
        let stripped = strip_marker_blocks(&content, &["mid"]).unwrap();
        assert_eq!(stripped, b"-- header\nlocal x = 1\nlocal y = 2\n-- footer");
    }

    #[test]
    fn strip_multiple_blocks() {
        let block_a = wrap_block_with_markers("a", b"payload a");
        let block_b = wrap_block_with_markers("b", b"payload b");
        let content = [
            b"before\n" as &[u8],
            &block_a,
            b"\nmiddle\n",
            &block_b,
            b"\nafter",
        ]
        .concat();
        let stripped = strip_marker_blocks(&content, &["a", "b"]);
        assert!(stripped.is_some());
        assert_eq!(stripped.unwrap(), b"before\nmiddle\nafter");
    }

    // =========================================================
    // Integration tests: classify_append_content, strip, and
    // expected_patched_bytes with in-memory Embedded fixtures
    // =========================================================

    use super::super::backup::expected_patched_bytes;
    use super::super::lua_files::{
        LuaAppendSpec, LuaContentSpec, LuaFile, LuaFileType, LuaSource, LuaSourceSet, ManagedBlock,
    };
    use super::super::plan::{PatchScope, PlannedPatchFile};
    use std::path::PathBuf;

    static TEST_BLOCK_A_BYTES: &[u8] = b"-- test block A content\nlocal a = 1";
    static TEST_BLOCK_B_BYTES: &[u8] = b"-- test block B content\nlocal b = 2";
    static TEST_BLOCK_A_SOURCE: [LuaSource; 1] = [LuaSource {
        bytes: TEST_BLOCK_A_BYTES,
        resource_name: None,
    }];
    static TEST_BLOCK_B_SOURCE: [LuaSource; 1] = [LuaSource {
        bytes: TEST_BLOCK_B_BYTES,
        resource_name: None,
    }];
    static TEST_MANAGED_BLOCKS: [ManagedBlock; 2] = [
        ManagedBlock {
            id: "test-a",
            content: LuaSourceSet::new(&TEST_BLOCK_A_SOURCE),
        },
        ManagedBlock {
            id: "test-b",
            content: LuaSourceSet::new(&TEST_BLOCK_B_SOURCE),
        },
    ];
    static TEST_BASE_SOURCE: [LuaSource; 1] = [LuaSource {
        bytes: b"-- base file",
        resource_name: None,
    }];
    static TEST_APPEND_FILE: LuaFile = LuaFile {
        name: "test-append",
        filename: "test.lua",
        install_folder: "Scripts",
        is_root: false,
        file_type: LuaFileType::Append,
        content: LuaContentSpec::Append(LuaAppendSpec {
            base_when_missing: LuaSourceSet::new(&TEST_BASE_SOURCE),
            managed_blocks: &TEST_MANAGED_BLOCKS,
        }),
    };

    fn test_planned_file() -> PlannedPatchFile {
        PlannedPatchFile {
            definition: &TEST_APPEND_FILE,
            file_id: "test-append",
            scope: PatchScope::SavedGames,
            target_path: PathBuf::from("dummy/test.lua"),
            operation: LuaFileType::Append,
            writes_protected_path: false,
        }
    }

    // --- classify_append_content tests ---

    #[test]
    fn classify_absent_when_no_managed_content() {
        let file = test_planned_file();
        let target = b"-- some unrelated lua content\nlocal x = 1";
        let result = classify_append_content(&file, target, None).unwrap();
        assert_eq!(result, AppendBlockStatus::Absent);
    }

    #[test]
    fn classify_marker_detected_when_all_blocks_valid() {
        let file = test_planned_file();
        let block_a = wrap_block_with_markers("test-a", TEST_BLOCK_A_BYTES);
        let block_b = wrap_block_with_markers("test-b", TEST_BLOCK_B_BYTES);
        let target = [b"-- header\n" as &[u8], &block_a, b"\n", &block_b].concat();
        match classify_append_content(&file, &target, None).unwrap() {
            AppendBlockStatus::MarkerDetected {
                all_valid,
                has_duplicates,
                missing_ids,
                ..
            } => {
                assert!(all_valid);
                assert!(!has_duplicates);
                assert!(missing_ids.is_empty());
            }
            other => panic!("expected MarkerDetected, got {other:?}"),
        }
    }

    #[test]
    fn classify_marker_detected_invalid_hash() {
        let file = test_planned_file();
        let block_a = wrap_block_with_markers("test-a", TEST_BLOCK_A_BYTES);
        let block_b = wrap_block_with_markers("test-b", TEST_BLOCK_B_BYTES);
        let tampered = String::from_utf8(block_a)
            .unwrap()
            .replace("local a = 1", "local a = 999");
        let target = [tampered.as_bytes(), b"\n", &block_b[..]].concat();
        match classify_append_content(&file, &target, None).unwrap() {
            AppendBlockStatus::MarkerDetected {
                blocks, all_valid, ..
            } => {
                assert!(!blocks.is_empty());
                assert!(!all_valid);
            }
            other => panic!("expected MarkerDetected, got {other:?}"),
        }
    }

    #[test]
    fn classify_marker_detected_unmatched_begin() {
        let file = test_planned_file();
        let target = b"-- KIKI:PATCH:BEGIN block=test-a v=1 sha256=abc\npayload\n";
        match classify_append_content(&file, target, None).unwrap() {
            AppendBlockStatus::MarkerDetected {
                blocks, all_valid, ..
            } => {
                assert!(blocks.is_empty());
                assert!(!all_valid);
            }
            other => panic!("expected MarkerDetected, got {other:?}"),
        }
    }

    #[test]
    fn classify_marker_detected_duplicates() {
        let file = test_planned_file();
        let block_a = wrap_block_with_markers("test-a", TEST_BLOCK_A_BYTES);
        let block_b = wrap_block_with_markers("test-b", TEST_BLOCK_B_BYTES);
        let target = [&block_a[..], b"\n", &block_a[..], b"\n", &block_b[..]].concat();
        match classify_append_content(&file, &target, None).unwrap() {
            AppendBlockStatus::MarkerDetected { has_duplicates, .. } => {
                assert!(has_duplicates);
            }
            other => panic!("expected MarkerDetected, got {other:?}"),
        }
    }

    #[test]
    fn classify_legacy_detected_when_raw_blocks_present() {
        let file = test_planned_file();
        let target = [
            b"-- header\n" as &[u8],
            TEST_BLOCK_A_BYTES,
            b"\n",
            TEST_BLOCK_B_BYTES,
        ]
        .concat();
        match classify_append_content(&file, &target, None).unwrap() {
            AppendBlockStatus::LegacyDetected { present_once, .. } => {
                assert!(present_once);
            }
            other => panic!("expected LegacyDetected, got {other:?}"),
        }
    }

    // --- strip_append_signature_bytes tests ---

    #[test]
    fn strip_marker_content_via_signature_bytes() {
        let file = test_planned_file();
        let block_a = wrap_block_with_markers("test-a", TEST_BLOCK_A_BYTES);
        let block_b = wrap_block_with_markers("test-b", TEST_BLOCK_B_BYTES);
        let target = [b"-- header\n" as &[u8], &block_a, b"\n", &block_b].concat();
        let stripped = strip_append_signature_bytes(&file, &target, None).unwrap();
        assert!(stripped.is_some());
        assert_eq!(stripped.unwrap(), b"-- header");
    }

    #[test]
    fn strip_unmatched_begin_returns_error() {
        let file = test_planned_file();
        let target = b"-- KIKI:PATCH:BEGIN block=test-a v=1 sha256=abc\npayload\n";
        let result = strip_append_signature_bytes(&file, target, None);
        assert!(result.is_err());
    }

    // --- expected_patched_bytes regression test (P0 fix) ---

    #[test]
    fn expected_patched_bytes_preserves_existing_marker_blocks() {
        let file = test_planned_file();
        let block_a = wrap_block_with_markers("test-a", TEST_BLOCK_A_BYTES);
        let block_b = wrap_block_with_markers("test-b", TEST_BLOCK_B_BYTES);
        let target = [b"-- header\n" as &[u8], &block_a, b"\n", &block_b].concat();
        let result = expected_patched_bytes(&file, Some(&target), None).unwrap();
        let parsed = parse_marker_blocks(&result);
        let ids: Vec<&str> = parsed.iter().map(|b| b.block_id.as_str()).collect();
        assert!(ids.contains(&"test-a"), "test-a marker block missing");
        assert!(ids.contains(&"test-b"), "test-b marker block missing");
        assert_eq!(parsed.len(), 2, "expected exactly 2 marker blocks");
        assert!(
            parsed.iter().all(|b| verify_marker_hash(&result, b)),
            "marker block hash verification failed"
        );
    }
}
