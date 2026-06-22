#[cfg(target_os = "windows")]
use std::path::Path;
#[cfg(target_os = "windows")]
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    if std::env::var_os("CARGO_FEATURE_VOSK_RECOGNITION").is_some() {
        #[cfg(target_os = "windows")]
        {
            let vosk_dir = resolve_vosk_dir_windows();
            println!("cargo:rustc-link-search=native={}", vosk_dir);
            copy_vosk_dlls_to_target(&vosk_dir);
        }

        #[cfg(target_os = "linux")]
        {
            let vosk_dir =
                std::env::var("VOSK_LIB_DIR").unwrap_or_else(|_| "/usr/local/lib".to_string());

            println!("cargo:rustc-link-search=native={}", vosk_dir);
            println!("cargo:rustc-link-lib=dylib=vosk");
        }
    }
}

/// Resolve workspace root from CARGO_MANIFEST_DIR (crates/kiki-speech → workspace root).
#[cfg(target_os = "windows")]
fn workspace_root() -> PathBuf {
    PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("../..")
        .canonicalize()
        .expect("failed to resolve workspace root from CARGO_MANIFEST_DIR")
}

#[cfg(target_os = "windows")]
fn resolve_vosk_dir_windows() -> String {
    std::env::var("VOSK_LIB_DIR").unwrap_or_else(|_| {
        workspace_root()
            .join("third_party")
            .join("vosk-win64-0.3.45")
            .to_string_lossy()
            .to_string()
    })
}

#[cfg(target_os = "windows")]
fn copy_vosk_dlls_to_target(vosk_dir: &str) {
    let vosk_path = Path::new(vosk_dir);
    if !vosk_path.exists() {
        return;
    }

    let Some(target_dir) = find_target_profile_dir() else {
        return;
    };

    let dlls = [
        "libvosk.dll",
        "libgcc_s_seh-1.dll",
        "libstdc++-6.dll",
        "libwinpthread-1.dll",
    ];
    for dll in &dlls {
        let src = vosk_path.join(dll);
        if !src.exists() {
            continue;
        }
        let dst = target_dir.join(dll);
        if dst.exists() && file_size_matches(&src, &dst) {
            continue;
        }
        let _ = std::fs::copy(&src, &dst);
    }

    let deps_dir = target_dir.join("deps");
    if deps_dir.is_dir() {
        for dll in &dlls {
            let src = vosk_path.join(dll);
            if !src.exists() {
                continue;
            }
            let dst = deps_dir.join(dll);
            if dst.exists() && file_size_matches(&src, &dst) {
                continue;
            }
            let _ = std::fs::copy(&src, &dst);
        }
    }
}

#[cfg(target_os = "windows")]
fn find_target_profile_dir() -> Option<PathBuf> {
    let out_dir = std::env::var("OUT_DIR").ok()?;
    let mut path = PathBuf::from(&out_dir);
    while path.pop() {
        if path.file_name().and_then(|n| n.to_str()) == Some("build") {
            path.pop();
            return Some(path);
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn file_size_matches(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (a.metadata(), b.metadata()) else {
        return false;
    };
    ma.len() == mb.len()
}
