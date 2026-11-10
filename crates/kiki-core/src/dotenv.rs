use std::fs;
use std::io;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnvEntry {
    KeyValue { key: String, value: String },
    Comment(String),
    Blank,
}

pub fn parse_env_entries(content: &str) -> Vec<EnvEntry> {
    let mut entries = Vec::new();

    for line in content.lines() {
        let trimmed = line.trim();

        if trimmed.is_empty() {
            entries.push(EnvEntry::Blank);
            continue;
        }

        if line.trim_start().starts_with('#') {
            entries.push(EnvEntry::Comment(line.to_string()));
            continue;
        }

        if let Some((raw_key, raw_value)) = line.split_once('=') {
            let key = raw_key.trim().to_string();
            let mut value = raw_value.trim().to_string();

            if value.len() >= 2 {
                let bytes = value.as_bytes();
                let first = bytes[0];
                let last = bytes[bytes.len() - 1];
                if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
                    value = value[1..value.len() - 1].to_string();
                }
            }

            entries.push(EnvEntry::KeyValue { key, value });
        } else {
            entries.push(EnvEntry::Comment(line.to_string()));
        }
    }

    entries
}

pub fn read_env_entries(path: &Path) -> io::Result<Vec<EnvEntry>> {
    if !path.exists() {
        return Ok(Vec::new());
    }

    let content = fs::read_to_string(path)?;
    Ok(parse_env_entries(&content))
}

#[cfg(test)]
fn write_env_entries(path: &Path, entries: &[EnvEntry]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut content = String::new();
    for entry in entries {
        match entry {
            EnvEntry::KeyValue { key, value } => {
                content.push_str(key);
                content.push('=');
                content.push_str(value);
            }
            EnvEntry::Comment(comment) => content.push_str(comment),
            EnvEntry::Blank => {}
        }
        content.push('\n');
    }

    fs::write(path, content)
}

pub fn get_env_value(path: &Path, key: &str) -> io::Result<Option<String>> {
    let entries = read_env_entries(path)?;
    for entry in entries {
        if let EnvEntry::KeyValue {
            key: entry_key,
            value,
        } = entry
        {
            if entry_key == key {
                return Ok(Some(value));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
fn set_env_value(path: &Path, key: &str, value: &str) -> io::Result<()> {
    let mut entries = read_env_entries(path)?;
    let mut found = false;

    for entry in &mut entries {
        if let EnvEntry::KeyValue {
            key: entry_key,
            value: entry_value,
        } = entry
        {
            if entry_key == key {
                *entry_value = value.to_string();
                found = true;
                break;
            }
        }
    }

    if !found {
        entries.push(EnvEntry::KeyValue {
            key: key.to_string(),
            value: value.to_string(),
        });
    }

    write_env_entries(path, &entries)
}

#[cfg(test)]
mod tests {
    use super::{
        get_env_value, parse_env_entries, read_env_entries, set_env_value, write_env_entries,
        EnvEntry,
    };
    use crate::paths::AppPaths;
    use serial_test::serial;
    use std::env;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct EnvGuard {
        key: &'static str,
        old: Option<String>,
    }

    impl EnvGuard {
        fn set(key: &'static str, value: &str) -> Self {
            let old = env::var(key).ok();
            env::set_var(key, value);
            Self { key, old }
        }

        fn remove(key: &'static str) -> Self {
            let old = env::var(key).ok();
            env::remove_var(key);
            Self { key, old }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            if let Some(value) = &self.old {
                env::set_var(self.key, value);
            } else {
                env::remove_var(self.key);
            }
        }
    }

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let mut path = env::temp_dir();
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time should move forward")
            .as_nanos();
        path.push(format!("kiki-dotenv-{prefix}-{stamp}"));
        path
    }

    #[test]
    fn parse_preserves_comments_blanks_and_pairs() {
        let parsed = parse_env_entries("# comment\n\nXAI_MODEL=grok\n");
        assert_eq!(
            parsed,
            vec![
                EnvEntry::Comment("# comment".to_string()),
                EnvEntry::Blank,
                EnvEntry::KeyValue {
                    key: "XAI_MODEL".to_string(),
                    value: "grok".to_string()
                }
            ]
        );
    }

    #[test]
    fn parse_strips_double_quotes() {
        let parsed = parse_env_entries("CORE_WS_URL=\"ws://example\"\n");
        assert_eq!(
            parsed,
            vec![EnvEntry::KeyValue {
                key: "CORE_WS_URL".to_string(),
                value: "ws://example".to_string()
            }]
        );
    }

    #[test]
    fn parse_strips_single_quotes() {
        let parsed = parse_env_entries("XAI_VOICE='pilot'\n");
        assert_eq!(
            parsed,
            vec![EnvEntry::KeyValue {
                key: "XAI_VOICE".to_string(),
                value: "pilot".to_string()
            }]
        );
    }

    #[test]
    fn read_write_round_trip_preserves_comment_and_blank_lines() {
        let root = unique_temp_dir("round-trip");
        std::fs::create_dir_all(&root).expect("temp dir should be created");
        let env_path = root.join(".env");

        let entries = vec![
            EnvEntry::Comment("# generated".to_string()),
            EnvEntry::Blank,
            EnvEntry::KeyValue {
                key: "XAI_MODEL".to_string(),
                value: "grok".to_string(),
            },
        ];

        write_env_entries(&env_path, &entries).expect("write should succeed");
        let read_back = read_env_entries(&env_path).expect("read should succeed");

        assert_eq!(read_back, entries);
    }

    #[test]
    fn get_env_value_returns_existing_key() {
        let root = unique_temp_dir("get");
        std::fs::create_dir_all(&root).expect("temp dir should be created");
        let env_path = root.join(".env");
        std::fs::write(&env_path, "XAI_MODEL=grok-3\n").expect("seed file should be written");

        let value = get_env_value(&env_path, "XAI_MODEL").expect("read should succeed");
        assert_eq!(value.as_deref(), Some("grok-3"));
    }

    #[test]
    fn get_env_value_returns_none_for_missing_key() {
        let root = unique_temp_dir("missing-key");
        std::fs::create_dir_all(&root).expect("temp dir should be created");
        let env_path = root.join(".env");
        std::fs::write(&env_path, "XAI_MODEL=grok-3\n").expect("seed file should be written");

        let value = get_env_value(&env_path, "CORE_WS_URL").expect("read should succeed");
        assert!(value.is_none());
    }

    #[test]
    fn set_env_value_updates_existing_in_place() {
        let root = unique_temp_dir("update");
        std::fs::create_dir_all(&root).expect("temp dir should be created");
        let env_path = root.join(".env");
        std::fs::write(
            &env_path,
            "# comment\nXAI_MODEL=grok-2\nCORE_WS_URL=ws://local\n",
        )
        .expect("seed file should be written");

        set_env_value(&env_path, "XAI_MODEL", "grok-3").expect("set should succeed");
        let raw = std::fs::read_to_string(&env_path).expect("env file should be readable");

        assert_eq!(raw, "# comment\nXAI_MODEL=grok-3\nCORE_WS_URL=ws://local\n");
    }

    #[test]
    fn set_env_value_appends_missing_key() {
        let root = unique_temp_dir("append");
        std::fs::create_dir_all(&root).expect("temp dir should be created");
        let env_path = root.join(".env");
        std::fs::write(&env_path, "XAI_MODEL=grok\n").expect("seed file should be written");

        set_env_value(&env_path, "CORE_WS_URL", "ws://example").expect("set should succeed");
        let raw = std::fs::read_to_string(&env_path).expect("env file should be readable");

        assert_eq!(raw, "XAI_MODEL=grok\nCORE_WS_URL=ws://example\n");
    }

    #[test]
    fn set_env_value_creates_file_when_missing() {
        let root = unique_temp_dir("create-file");
        std::fs::create_dir_all(&root).expect("temp dir should be created");
        let env_path = root.join(".env");

        set_env_value(&env_path, "XAI_API_KEY", "secret").expect("set should succeed");
        let raw = std::fs::read_to_string(&env_path).expect("env file should be readable");

        assert_eq!(raw, "XAI_API_KEY=secret\n");
    }

    #[test]
    #[serial]
    fn app_paths_env_file_points_to_config_env() {
        let root = unique_temp_dir("env-file");
        let _custom = EnvGuard::set("KIKI_DATA_DIR", root.to_string_lossy().as_ref());
        let _dev = EnvGuard::remove("KIKI_DEV");

        let paths = AppPaths::resolve().expect("resolve should work");
        assert_eq!(paths.env_file(), paths.config.join(".env"));
    }
}
