use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    if std::env::var_os("CARGO_FEATURE_VOSK_RECOGNITION").is_none() {
        return;
    }

    if cfg!(target_os = "windows") {
        let lib_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap())
            .join("third_party")
            .join("vosk-win64-0.3.45");

        println!("cargo:rustc-link-search=native={}", lib_dir.display());
    }
}
