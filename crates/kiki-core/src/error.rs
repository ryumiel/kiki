use std::path::PathBuf;

/// Structured error type for `kiki-core` operations.
///
/// Covers intent catalog loading/parsing and configuration validation.
/// Downstream crates can match on variants to distinguish error categories
/// without parsing strings.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CoreError {
    // ── Catalog errors ───────────────────────────────────────────────

    #[error("failed to read {path}: {source}")]
    CatalogIo {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse {path}: {source}")]
    CatalogParse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    #[error("{0}")]
    CatalogValidation(String),

    #[error("unknown recipient class: {0}")]
    UnknownRecipientClass(String),

    // ── Config registry errors ───────────────────────────────────────

    #[error("unknown configuration key: {0}")]
    ConfigUnknownKey(String),

    #[error("invalid value for {key}: {message}")]
    ConfigInvalidValue { key: String, message: String },
}
