use serde::Serialize;
use std::fmt;

#[derive(Debug, Serialize, Clone)]
pub struct CheckResult {
    pub name: String,
    pub success: bool,
    pub message: Option<String>,
}

#[derive(Debug, Serialize, Clone)]
pub struct LiveTestResult {
    pub timestamp: String,
    pub checks: Vec<CheckResult>,
    pub overall_success: bool,
}

impl fmt::Display for LiveTestResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let status = if self.overall_success {
            "PASSED"
        } else {
            "FAILED"
        };
        writeln!(f, "Live Test Summary: {}", status)?;
        writeln!(f, "Timestamp: {}", self.timestamp)?;
        writeln!(f, "Checks:")?;
        for check in &self.checks {
            let check_status = if check.success { "✓" } else { "✗" };
            let msg = check
                .message
                .as_ref()
                .map(|m| format!(": {}", m))
                .unwrap_or_default();
            writeln!(f, "  {} {}{}", check_status, check.name, msg)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_serialization() {
        let result = LiveTestResult {
            timestamp: "2026-01-29T10:00:00Z".to_string(),
            checks: vec![
                CheckResult {
                    name: "DCS-BIOS Connection".to_string(),
                    success: true,
                    message: None,
                },
                CheckResult {
                    name: "VAICOM IPC".to_string(),
                    success: false,
                    message: Some("Connection refused".to_string()),
                },
            ],
            overall_success: false,
        };

        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains("\"overall_success\":false"));
        assert!(json.contains("DCS-BIOS Connection"));
        assert!(json.contains("Connection refused"));
    }

    #[test]
    fn test_display() {
        let result = LiveTestResult {
            timestamp: "2026-01-29T10:00:00Z".to_string(),
            checks: vec![CheckResult {
                name: "DCS-BIOS Connection".to_string(),
                success: true,
                message: None,
            }],
            overall_success: true,
        };

        let output = format!("{}", result);
        assert!(output.contains("Live Test Summary: PASSED"));
        assert!(output.contains("✓"));
        assert!(output.contains("DCS-BIOS Connection"));
    }
}
