use crate::error::{DesktopCommandError, DesktopErrorCode};
use kiki_runtime::config_registry::{
    all_keys, dot_key_to_env_var, find_key, mask_secret, validate_value, ConfigFile,
};
use kiki_runtime::dotenv;
use kiki_runtime::AppPaths;
use serde::Serialize;
use tauri::{AppHandle, Emitter};

/// Information about a configuration key for UI rendering.
#[derive(Debug, Clone, Serialize)]
pub struct ConfigKeyInfo {
    pub key: String,
    pub value_type: String,
    pub file: String,
    pub secret: bool,
    pub description: String,
    pub current_value: Option<String>,
    pub default_value: Option<String>,
}

fn config_file_label(cf: ConfigFile) -> &'static str {
    match cf {
        ConfigFile::Env => "env",
        ConfigFile::Settings => "settings",
    }
}

/// Get a single env value by dot-notation key.
///
/// Looks up the env var name via config_registry, reads from .env file.
/// Secret values are returned masked.
#[tauri::command]
pub fn get_env_value(key: String) -> Result<Option<String>, DesktopCommandError> {
    let config_key = find_key(&key).ok_or_else(|| {
        DesktopCommandError::validation(
            DesktopErrorCode::UnknownConfigurationKey,
            format!("Unknown configuration key: {}", key),
        )
    })?;

    if config_key.file != ConfigFile::Env {
        return Err(DesktopCommandError::validation(
            DesktopErrorCode::NotEnvironmentKey,
            format!("Key '{}' is not an environment variable", key),
        ));
    }

    let env_var = dot_key_to_env_var(&key).ok_or_else(|| {
        DesktopCommandError::validation(
            DesktopErrorCode::MissingEnvMapping,
            format!("No env var mapping for key: {}", key),
        )
    })?;

    let paths = AppPaths::resolve().map_err(|e| {
        DesktopCommandError::io(
            DesktopErrorCode::ResolveAppPaths,
            format!("Failed to resolve app paths: {}", e),
        )
    })?;
    let env_path = paths.env_file();

    let value = dotenv::get_env_value(&env_path, env_var).map_err(|e| {
        DesktopCommandError::io(
            DesktopErrorCode::ReadEnvFile,
            format!("Failed to read .env file: {}", e),
        )
    })?;

    match value {
        Some(v) if config_key.secret => {
            let masked = mask_secret(&key, &v).map_err(|e| {
                DesktopCommandError::io(
                    DesktopErrorCode::MaskSecret,
                    format!("Failed to mask secret: {}", e),
                )
            })?;
            Ok(Some(masked))
        }
        other => Ok(other),
    }
}

/// Set an env value by dot-notation key.
///
/// Validates the value type, looks up the env var name, writes to .env file,
/// and emits an `env-changed` Tauri event.
#[tauri::command]
pub fn set_env_value(
    app: AppHandle,
    key: String,
    value: String,
) -> Result<(), DesktopCommandError> {
    let config_key = find_key(&key).ok_or_else(|| {
        DesktopCommandError::validation(
            DesktopErrorCode::UnknownConfigurationKey,
            format!("Unknown configuration key: {}", key),
        )
    })?;

    if config_key.file != ConfigFile::Env {
        return Err(DesktopCommandError::validation(
            DesktopErrorCode::NotEnvironmentKey,
            format!("Key '{}' is not an environment variable", key),
        ));
    }

    validate_value(&key, &value).map_err(|e| {
        DesktopCommandError::validation(DesktopErrorCode::InvalidEnvValue, e.to_string())
    })?;

    let env_var = dot_key_to_env_var(&key).ok_or_else(|| {
        DesktopCommandError::validation(
            DesktopErrorCode::MissingEnvMapping,
            format!("No env var mapping for key: {}", key),
        )
    })?;

    let paths = AppPaths::resolve().map_err(|e| {
        DesktopCommandError::io(
            DesktopErrorCode::ResolveAppPaths,
            format!("Failed to resolve app paths: {}", e),
        )
    })?;
    paths.ensure_dirs().map_err(|e| {
        DesktopCommandError::io(
            DesktopErrorCode::CreateAppDirectories,
            format!("Failed to create app directories: {}", e),
        )
    })?;
    let env_path = paths.env_file();

    dotenv::set_env_value(&env_path, env_var, &value).map_err(|e| {
        DesktopCommandError::io(
            DesktopErrorCode::WriteEnvFile,
            format!("Failed to write .env file: {}", e),
        )
    })?;

    let _ = app.emit("env-changed", serde_json::json!({ "key": key }));

    Ok(())
}

/// Get all env key-value pairs with secrets masked.
#[tauri::command]
pub fn get_all_env_values() -> Result<Vec<(String, Option<String>)>, DesktopCommandError> {
    let paths = AppPaths::resolve().map_err(|e| {
        DesktopCommandError::io(
            DesktopErrorCode::ResolveAppPaths,
            format!("Failed to resolve app paths: {}", e),
        )
    })?;
    let env_path = paths.env_file();

    let mut results = Vec::new();

    for config_key in all_keys().iter().filter(|k| k.file == ConfigFile::Env) {
        let env_var = match dot_key_to_env_var(config_key.key) {
            Some(v) => v,
            None => continue,
        };

        let raw_value = dotenv::get_env_value(&env_path, env_var).map_err(|e| {
            DesktopCommandError::io(
                DesktopErrorCode::ReadEnv,
                format!("Failed to read .env: {}", e),
            )
        })?;

        let display_value = match raw_value {
            Some(v) if config_key.secret => {
                Some(mask_secret(config_key.key, &v).unwrap_or_else(|_| "***".to_string()))
            }
            other => other,
        };

        results.push((config_key.key.to_string(), display_value));
    }

    Ok(results)
}

/// Get all configuration keys with metadata for UI rendering.
#[tauri::command]
pub fn get_all_config_keys() -> Result<Vec<ConfigKeyInfo>, DesktopCommandError> {
    let paths = AppPaths::resolve().map_err(|e| {
        DesktopCommandError::io(
            DesktopErrorCode::ResolveAppPaths,
            format!("Failed to resolve app paths: {}", e),
        )
    })?;
    let env_path = paths.env_file();

    let mut results = Vec::new();

    for config_key in all_keys() {
        let current_value = if config_key.file == ConfigFile::Env {
            let env_var = dot_key_to_env_var(config_key.key);
            match env_var {
                Some(var) => {
                    let raw = dotenv::get_env_value(&env_path, var).map_err(|e| {
                        DesktopCommandError::io(
                            DesktopErrorCode::ReadEnv,
                            format!("Failed to read .env: {}", e),
                        )
                    })?;
                    match raw {
                        Some(v) if config_key.secret => Some(
                            mask_secret(config_key.key, &v).unwrap_or_else(|_| "***".to_string()),
                        ),
                        other => other,
                    }
                }
                None => None,
            }
        } else {
            // Settings keys are not read here — they come from settings.json
            // via the existing get_settings command
            None
        };

        results.push(ConfigKeyInfo {
            key: config_key.key.to_string(),
            value_type: config_key.spec.type_label().to_string(),
            file: config_file_label(config_key.file).to_string(),
            secret: config_key.secret,
            description: config_key.description.to_string(),
            current_value,
            default_value: config_key.default_value.map(|s| s.to_string()),
        });
    }

    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_key_info_serializes() {
        let info = ConfigKeyInfo {
            key: "xai.api-key".to_string(),
            value_type: "string".to_string(),
            file: "env".to_string(),
            secret: true,
            description: "test".to_string(),
            current_value: None,
            default_value: None,
        };
        let json = serde_json::to_string(&info).unwrap();
        assert!(json.contains("xai.api-key"));
        assert!(json.contains("\"secret\":true"));
    }

    #[test]
    fn field_spec_type_label_mapping() {
        use kiki_runtime::config_registry::FieldSpec;
        assert_eq!(FieldSpec::String.type_label(), "string");
        assert_eq!(
            FieldSpec::Float { min: 0.0, max: 1.0 }.type_label(),
            "float"
        );
        assert_eq!(FieldSpec::Bool.type_label(), "bool");
        assert_eq!(FieldSpec::Int { min: 0, max: 100 }.type_label(), "int");
        assert_eq!(
            FieldSpec::Enum {
                variants: &["a", "b"]
            }
            .type_label(),
            "enum"
        );
        use kiki_runtime::config_registry::StringKind;
        assert_eq!(
            FieldSpec::ValidatedString {
                kind: StringKind::Ipv4Addr
            }
            .type_label(),
            "ipv4"
        );
        assert_eq!(
            FieldSpec::ValidatedString {
                kind: StringKind::WsUrl
            }
            .type_label(),
            "ws-url"
        );
    }

    #[test]
    fn config_file_label_mapping() {
        assert_eq!(config_file_label(ConfigFile::Env), "env");
        assert_eq!(config_file_label(ConfigFile::Settings), "settings");
    }
}
