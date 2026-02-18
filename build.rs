use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    if std::env::var_os("CARGO_FEATURE_VOSK_RECOGNITION").is_none() {
        return;
    }

    #[cfg(target_os = "windows")]
    {
        let vosk_dir = std::env::var("VOSK_LIB_DIR").unwrap_or_else(|_| {
            PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap())
                .join("third_party")
                .join("vosk-win64-0.3.45")
                .to_string_lossy()
                .to_string()
        });

        println!("cargo:rustc-link-search=native={}", vosk_dir);
    }

    #[cfg(target_os = "linux")]
    {
        let vosk_dir =
            std::env::var("VOSK_LIB_DIR").unwrap_or_else(|_| "/usr/local/lib".to_string());

        println!("cargo:rustc-link-search=native={}", vosk_dir);
        println!("cargo:rustc-link-lib=dylib=vosk");
    }
}
