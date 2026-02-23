use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum CommResult {
    Executed,
    Blocked {
        reason: String,
        suggestions: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum CommError {
    RecipientNotFound {
        callsign: String,
        suggestions: Vec<String>,
    },
    FrequencyMismatch {
        required_freq: f64,
        current_freqs: Vec<f64>,
    },
    UnknownIntent {
        intent_id: String,
    },
    VaicomError(String),
}

impl fmt::Display for CommError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommError::RecipientNotFound {
                callsign,
                suggestions,
            } => {
                if suggestions.is_empty() {
                    write!(f, "Recipient '{}' not found", callsign)
                } else {
                    write!(
                        f,
                        "Recipient '{}' not found. Did you mean: {}?",
                        callsign,
                        suggestions.join(", ")
                    )
                }
            }
            CommError::FrequencyMismatch {
                required_freq,
                current_freqs,
            } => {
                write!(
                    f,
                    "Frequency mismatch: required {} MHz, tuned to {:?}",
                    required_freq, current_freqs
                )
            }
            CommError::UnknownIntent { intent_id } => {
                write!(f, "Unknown intent: {}", intent_id)
            }
            CommError::VaicomError(msg) => {
                write!(f, "VAICOM error: {}", msg)
            }
        }
    }
}

impl std::error::Error for CommError {}
