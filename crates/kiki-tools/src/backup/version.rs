use serde::Deserialize;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct DcsVersionInfo {
    pub version: String,
    pub branch: String,
    #[serde(skip)]
    pub full_version: String,
}

#[derive(Deserialize)]
struct AutoUpdateCfg {
    version: String,
    branch: String,
}

/// Parses the DCS autoupdate.cfg file to extract version and branch information.
pub fn parse_autoupdate_cfg(path: &Path) -> Result<DcsVersionInfo, String> {
    let content = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read autoupdate.cfg at {:?}: {}", path, e))?;

    let cfg: AutoUpdateCfg = serde_json::from_str(&content)
        .map_err(|e| format!("Failed to parse autoupdate.cfg: {}", e))?;

    let full_version = format!("{}_{}", cfg.version, cfg.branch);

    Ok(DcsVersionInfo {
        version: cfg.version,
        branch: cfg.branch,
        full_version,
    })
}

/// Helper to find and parse autoupdate.cfg starting from the DCS root directory.
pub fn get_dcs_version(dcs_root: &Path) -> Result<DcsVersionInfo, String> {
    let cfg_path = dcs_root.join("autoupdate.cfg");
    parse_autoupdate_cfg(&cfg_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn test_parse_autoupdate_valid() {
        let path = Path::new("test_autoupdate_valid.cfg");
        fs::write(path, r#"{"version": "2.9.10.63439", "branch": "openbeta"}"#).unwrap();

        let result = parse_autoupdate_cfg(path);
        let _ = fs::remove_file(path);

        let info = result.expect("Should parse successfully");
        assert_eq!(info.version, "2.9.10.63439");
        assert_eq!(info.branch, "openbeta");
        assert_eq!(info.full_version, "2.9.10.63439_openbeta");
    }

    #[test]
    fn test_missing_file() {
        let path = Path::new("non_existent_file.cfg");
        let result = parse_autoupdate_cfg(path);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("Failed to read"));
    }

    #[test]
    fn test_malformed_json() {
        let path = Path::new("test_autoupdate_malformed.cfg");
        fs::write(path, r#"{"version": "2.9.10.63439", "branch": "openbeta"#).unwrap();

        let result = parse_autoupdate_cfg(path);
        let _ = fs::remove_file(path);

        assert!(result.is_err());
        assert!(result.unwrap_err().contains("Failed to parse"));
    }

    #[test]
    fn test_missing_fields() {
        let path = Path::new("test_autoupdate_missing.cfg");
        fs::write(path, r#"{"version": "2.9.10.63439"}"#).unwrap();

        let result = parse_autoupdate_cfg(path);
        let _ = fs::remove_file(path);

        assert!(result.is_err());
        assert!(result.unwrap_err().contains("missing field `branch`"));
    }
}
