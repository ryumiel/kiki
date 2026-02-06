use std::fs;
use std::path::{Path, PathBuf};

pub fn is_wsl() -> bool {
    #[cfg(target_os = "linux")]
    {
        if let Ok(content) = fs::read_to_string("/proc/version") {
            let content = content.to_lowercase();
            return content.contains("microsoft") || content.contains("wsl");
        }
    }
    false
}

fn get_wsl_mount_root() -> String {
    #[cfg(target_os = "linux")]
    {
        let wsl_conf = Path::new("/etc/wsl.conf");
        if wsl_conf.exists() {
            if let Ok(content) = fs::read_to_string(wsl_conf) {
                let mut root = String::from("/mnt/");
                let mut in_automount = false;
                for line in content.lines() {
                    let line = line.trim();
                    if line.is_empty() || line.starts_with('#') {
                        continue;
                    }
                    if line == "[automount]" {
                        in_automount = true;
                    } else if line.starts_with('[') {
                        in_automount = false;
                    } else if in_automount && line.starts_with("root") {
                        if let Some(pos) = line.find('=') {
                            let val = line[pos + 1..].trim();
                            root = val.to_string();
                            if !root.ends_with('/') {
                                root.push('/');
                            }
                        }
                    }
                }
                return root;
            }
        }
    }
    "/mnt/".to_string()
}

pub fn windows_to_wsl_path(path: &str) -> PathBuf {
    if path.starts_with(r"\\") {
        let mount_root = get_wsl_mount_root();
        let mut wsl_path = PathBuf::from(mount_root);
        let unc_part = &path[2..];
        for component in unc_part.split('\\') {
            if !component.is_empty() {
                wsl_path.push(component);
            }
        }
        return wsl_path;
    }

    if path.len() >= 2 && path.chars().nth(1) == Some(':') {
        let drive = path.chars().next().unwrap().to_lowercase();
        let mount_root = get_wsl_mount_root();
        let mut wsl_path = PathBuf::from(mount_root);
        wsl_path.push(drive.to_string());

        let relative = if path.len() >= 3
            && (path.chars().nth(2) == Some('\\') || path.chars().nth(2) == Some('/'))
        {
            &path[3..]
        } else {
            &path[2..]
        };

        if !relative.is_empty() {
            for component in relative.split(|c| c == '\\' || c == '/') {
                if !component.is_empty() {
                    wsl_path.push(component);
                }
            }
        }
        return wsl_path;
    }

    PathBuf::from(path.replace('\\', "/"))
}

pub fn wsl_to_windows_path(path: &Path) -> String {
    let mount_root = get_wsl_mount_root();
    let path_str = path.to_string_lossy().to_string();

    if path_str.starts_with(&mount_root) {
        let after_root = &path_str[mount_root.len()..];
        if after_root.is_empty() {
            return path_str.replace('/', "\\");
        }

        let mut components = after_root.split('/');
        if let Some(drive) = components.next() {
            if drive.len() == 1 {
                let drive_upper = drive.to_uppercase();
                let remaining: Vec<&str> = components.collect();
                if remaining.is_empty() {
                    return format!("{}:\\", drive_upper);
                } else {
                    return format!("{}:\\{}", drive_upper, remaining.join("\\"));
                }
            }
        }
    }

    path_str.replace('/', "\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_wsl() {
        let _ = is_wsl();
    }

    #[test]
    fn test_windows_to_wsl() {
        assert_eq!(
            windows_to_wsl_path(r"C:\Program Files\Eagle Dynamics"),
            PathBuf::from("/mnt/c/Program Files/Eagle Dynamics")
        );
        assert_eq!(
            windows_to_wsl_path(r"d:\Games"),
            PathBuf::from("/mnt/d/Games")
        );
        assert_eq!(windows_to_wsl_path(r"C:"), PathBuf::from("/mnt/c"));
    }

    #[test]
    fn test_wsl_to_windows() {
        assert_eq!(
            wsl_to_windows_path(Path::new("/mnt/c/Program Files/Eagle Dynamics")),
            r"C:\Program Files\Eagle Dynamics"
        );
        assert_eq!(wsl_to_windows_path(Path::new("/mnt/d/Games")), r"D:\Games");
        assert_eq!(wsl_to_windows_path(Path::new("/mnt/c")), r"C:\");
    }

    #[test]
    fn test_unc_paths() {
        assert_eq!(
            windows_to_wsl_path(r"\\server\share\file.txt"),
            PathBuf::from("/mnt/server/share/file.txt")
        );
    }
}
