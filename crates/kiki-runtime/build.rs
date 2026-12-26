use std::path::{Path, PathBuf};

fn main() {
    println!("cargo::rustc-check-cfg=cfg(kiki_cli_readiness)");
    println!("cargo::rerun-if-env-changed=KIKI_BUILD_CLI_READINESS");
    if std::env::var("KIKI_BUILD_CLI_READINESS").as_deref() == Ok("1") {
        // Cargo can place intermediate and final artifacts in separate directories.
        println!("cargo::rerun-if-env-changed=CARGO_TARGET_DIR");
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap();
        let target = root.join("target/cli-readiness");
        let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        assert!(
            std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from).as_ref() == Some(&target)
                && out.starts_with(&target),
            "KIKI_BUILD_CLI_READINESS=1 requires the dedicated target and build directory {} (OUT_DIR: {})",
            target.display(),
            out.display()
        );
        println!("cargo::rustc-cfg=kiki_cli_readiness");
    }
}
