//! Pre-flight filesystem validation for the Vosk model directory.
//!
//! Provides fast, actionable diagnostics *before* the FFI health check.
//! Directory existence is the hard gate; individual sentinel file checks
//! are advisory (model format variants may differ in internal structure).

use std::path::Path;

use crate::SpeechError;

/// Sentinel files whose presence signals a usable Vosk model directory.
/// Used for advisory diagnostics only — directory existence is the hard gate.
const EXPECTED_MODEL_FILES: &[&str] = &["am/final.mdl", "conf/mfcc.conf"];

/// Validate that the Vosk model directory exists and contains expected files.
///
/// * **Hard gate:** model directory must exist — returns `Err` immediately if not.
/// * **Advisory:** missing sentinel files append warnings to the error but do not
///   fail the check (model format variants may omit some files).
///
/// Returns `Ok(())` if the hard gate passes, or `Err(SpeechError::ModelLoadFailed)`
/// with an actionable message on the first failure detected.
pub fn validate_vosk_prerequisites(model_path: &str) -> Result<(), SpeechError> {
    let dir = Path::new(model_path);

    if !dir.exists() {
        return Err(SpeechError::ModelLoadFailed(format!(
            "Vosk model directory not found: {model_path}. \
             Download the model and set VOSK_MODEL_PATH or place it at the expected path."
        )));
    }

    if !dir.is_dir() {
        return Err(SpeechError::ModelLoadFailed(format!(
            "Vosk model path exists but is not a directory: {model_path}"
        )));
    }

    // Advisory checks — collect missing sentinels but don't fail.
    let missing: Vec<&str> = EXPECTED_MODEL_FILES
        .iter()
        .filter(|f| !dir.join(f).exists())
        .copied()
        .collect();

    if !missing.is_empty() {
        log::warn!(
            "[vosk-preflight] Model directory exists but missing expected files: {:?} \
             (this may be normal for alternative model variants)",
            missing
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn missing_directory_returns_err() {
        let result = validate_vosk_prerequisites("/nonexistent/path/to/vosk-model");
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("not found"),
            "error should mention 'not found', got: {err}"
        );
        assert!(
            err.contains("/nonexistent/path/to/vosk-model"),
            "error should contain the path"
        );
    }

    #[test]
    fn existing_directory_returns_ok() {
        let dir = std::env::temp_dir().join("kiki-preflight-test-exists");
        let _ = fs::create_dir_all(&dir);
        let result = validate_vosk_prerequisites(dir.to_str().unwrap());
        assert!(result.is_ok(), "existing directory should pass: {result:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_instead_of_directory_returns_err() {
        let file_path = std::env::temp_dir().join("kiki-preflight-test-file");
        let _ = fs::write(&file_path, "not a directory");
        let result = validate_vosk_prerequisites(file_path.to_str().unwrap());
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("not a directory"));
        let _ = fs::remove_file(&file_path);
    }
}
