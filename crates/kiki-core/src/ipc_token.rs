//! IPC auth token generation, distribution, and verification.
//!
//! The Core process generates or resolves a single token at startup. When
//! `KIKI_IPC_TOKEN` is set, that value is used directly; otherwise a random
//! token is generated. When a writable `data_dir` is configured, the token
//! is written to `<data_dir>/ipc-token` so file-based consumers can read it.
//! IPC consumers (rio, desktop, CLI tools) resolve the token from
//! `KIKI_IPC_TOKEN` when set, or from the well-known file when available.
//!
//! Token verification uses constant-time comparison (`subtle::ConstantTimeEq`)
//! to prevent timing side-channels. Do not replace with `==`.

use std::io;
use std::path::{Path, PathBuf};

use log::{info, warn};
use rand::Rng;
use subtle::ConstantTimeEq;

const TOKEN_BYTES: usize = 32;
const TOKEN_FILE_NAME: &str = "ipc-token";

/// Environment variable that overrides the generated token.
pub const ENV_VAR_NAME: &str = "KIKI_IPC_TOKEN";

/// Generate a 64-character hex-encoded token from 32 cryptographically random bytes.
///
/// Uses `rand::thread_rng()` which is backed by `OsRng` and is cryptographically
/// secure. There is no non-cryptographic fallback.
pub fn generate_token() -> String {
    let mut bytes = [0u8; TOKEN_BYTES];
    rand::thread_rng().fill(&mut bytes);
    hex::encode(bytes)
}

/// Resolve the IPC token: prefer `KIKI_IPC_TOKEN` env var, otherwise generate.
pub fn resolve_token() -> String {
    if let Ok(token) = std::env::var(ENV_VAR_NAME) {
        let trimmed = token.trim().to_string();
        if !trimmed.is_empty() {
            info!("IPC token loaded from {} env", ENV_VAR_NAME);
            return trimmed;
        }
    }
    let token = generate_token();
    info!("IPC token generated");
    token
}

/// Write the token to `<data_dir>/ipc-token`.
///
/// Creates the parent directory if it does not exist. Overwrites any existing
/// file (handles crash-left-behind scenario). On Unix, sets file permissions
/// to 0o600 (owner read/write only). On Windows, relies on NTFS user isolation.
pub fn write_token_file(token: &str, data_dir: &Path) -> io::Result<PathBuf> {
    std::fs::create_dir_all(data_dir)?;
    let path = data_dir.join(TOKEN_FILE_NAME);

    if path.exists() {
        warn!("Overwriting existing IPC token file");
    }

    std::fs::write(&path, token)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }

    info!("IPC token file written to {}", path.display());
    Ok(path)
}

/// Read the token from `<data_dir>/ipc-token`.
pub fn read_token_file(data_dir: &Path) -> io::Result<String> {
    let path = data_dir.join(TOKEN_FILE_NAME);
    let contents = std::fs::read_to_string(&path)?;
    Ok(contents.trim().to_string())
}

/// Remove the token file on clean shutdown.
pub fn remove_token_file(data_dir: &Path) -> io::Result<()> {
    let path = data_dir.join(TOKEN_FILE_NAME);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Percent-encode a token for use in a URL query parameter (RFC 3986 §2.3).
///
/// Unreserved characters (`A-Z a-z 0-9 - _ . ~`) pass through; all others
/// are encoded as `%XX`. Shared by all IPC clients that authenticate via
/// `?token=` query parameters.
pub fn percent_encode_token(token: &str) -> String {
    let mut encoded = String::new();
    for b in token.bytes() {
        if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.' || b == b'~' {
            encoded.push(b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    encoded
}

/// Build a URL with an appended `token=<percent-encoded>` query parameter.
///
/// Returns the base URL unchanged when `token` is `None`.
/// Uses `&` as the separator when `base_url` already contains a query string.
pub fn append_token_query(base_url: &str, token: Option<&str>) -> String {
    match token {
        Some(tok) => {
            let sep = if base_url.contains('?') { '&' } else { '?' };
            format!("{base_url}{sep}token={}", percent_encode_token(tok))
        }
        None => base_url.to_string(),
    }
}

/// Strip the query string from a URL for safe logging.
///
/// Returns everything before the first `?`, so tokens in `?token=...` are
/// never included in log output.
pub fn redact_url_query(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}

/// Constant-time token comparison.
///
/// Uses `subtle::ConstantTimeEq` to prevent timing side-channels.
/// Do NOT replace this with `==` or any short-circuiting comparison.
pub fn verify_token(expected: &str, provided: &str) -> bool {
    // Reject empty tokens outright — prevents verify_token("", "") returning true.
    if expected.is_empty() || provided.is_empty() {
        return false;
    }

    let expected_bytes = expected.as_bytes();
    let provided_bytes = provided.as_bytes();

    // Length comparison is not constant-time. This may reveal the token
    // length, but we accept this tradeoff to cheaply reject clearly invalid
    // inputs; the actual contents are still compared in constant time when
    // the lengths match.
    if expected_bytes.len() != provided_bytes.len() {
        return false;
    }

    expected_bytes.ct_eq(provided_bytes).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        std::env::temp_dir().join(format!("kiki-ipc-token-{prefix}-{stamp}"))
    }

    #[test]
    fn generate_token_is_64_hex_chars() {
        let token = generate_token();
        assert_eq!(token.len(), 64);
        assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn generate_token_is_random() {
        let a = generate_token();
        let b = generate_token();
        assert_ne!(a, b);
    }

    #[test]
    fn write_read_roundtrip() {
        let dir = unique_temp_dir("roundtrip");
        let token = generate_token();
        write_token_file(&token, &dir).expect("write");
        let read = read_token_file(&dir).expect("read");
        assert_eq!(token, read);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn remove_token_file_cleans_up() {
        let dir = unique_temp_dir("remove");
        let token = generate_token();
        write_token_file(&token, &dir).expect("write");
        assert!(dir.join(TOKEN_FILE_NAME).exists());
        remove_token_file(&dir).expect("remove");
        assert!(!dir.join(TOKEN_FILE_NAME).exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn verify_token_accepts_correct() {
        let token = generate_token();
        assert!(verify_token(&token, &token));
    }

    #[test]
    fn verify_token_rejects_wrong() {
        let a = generate_token();
        let b = generate_token();
        assert!(!verify_token(&a, &b));
    }

    #[test]
    fn verify_token_rejects_different_length() {
        assert!(!verify_token("abc", "abcd"));
        assert!(!verify_token("abcd", "abc"));
    }

    #[test]
    fn verify_token_rejects_empty() {
        assert!(!verify_token("abc", ""));
        assert!(!verify_token("", "abc"));
    }

    #[test]
    fn overwrite_existing_file() {
        let dir = unique_temp_dir("overwrite");
        let token1 = "first_token";
        let token2 = "second_token";
        write_token_file(token1, &dir).expect("write1");
        write_token_file(token2, &dir).expect("write2");
        let read = read_token_file(&dir).expect("read");
        assert_eq!(read, token2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn percent_encode_token_unreserved_passthrough() {
        assert_eq!(percent_encode_token("az-AZ_09.~"), "az-AZ_09.~");
    }

    #[test]
    fn percent_encode_token_special_chars() {
        assert_eq!(percent_encode_token("a b&c=d"), "a%20b%26c%3Dd");
    }

    #[test]
    fn percent_encode_token_empty() {
        assert_eq!(percent_encode_token(""), "");
    }

    #[test]
    fn append_token_query_none() {
        assert_eq!(append_token_query("ws://host/path", None), "ws://host/path");
    }

    #[test]
    fn append_token_query_some() {
        assert_eq!(
            append_token_query("ws://host/path", Some("abc123")),
            "ws://host/path?token=abc123"
        );
    }

    #[test]
    fn append_token_query_encodes() {
        assert_eq!(
            append_token_query("ws://host", Some("a b")),
            "ws://host?token=a%20b"
        );
    }

    #[test]
    fn append_token_query_existing_query_string() {
        assert_eq!(
            append_token_query("ws://host?foo=1", Some("abc")),
            "ws://host?foo=1&token=abc"
        );
    }

    #[test]
    fn redact_url_query_strips_token() {
        assert_eq!(
            redact_url_query("ws://host/path?token=secret"),
            "ws://host/path"
        );
    }

    #[test]
    fn redact_url_query_no_query() {
        assert_eq!(redact_url_query("ws://host/path"), "ws://host/path");
    }
}
