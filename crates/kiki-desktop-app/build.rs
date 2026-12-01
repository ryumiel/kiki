use std::{env, path::PathBuf, process::Command};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }

    let source = "../kiki-desktop/src/frontend_rio/darwin_peer.c";
    let keychain = "../kiki-desktop/src/desktop_rio_profile_macos.c";
    println!("cargo:rerun-if-changed={keychain}");
    println!("cargo:rerun-if-changed={source}");
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let object = out.join("darwin_peer.o");
    let archive = out.join("libkiki_darwin_peer.a");
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86_64") => "x86_64",
        _ => panic!("unsupported Mac target architecture"),
    };
    let compiler = Command::new("xcrun")
        .args([
            "--sdk", "macosx", "clang", "-arch", arch, "-Wall", "-Wextra", "-Werror", "-c", source,
            "-o",
        ])
        .arg(&object)
        .status()
        .expect("start the Mac SDK C compiler");
    assert!(compiler.success(), "compile the Mac Rio socket verifier");
    let keychain_object = out.join("desktop_rio_profile_macos.o");
    let keychain_compiler = Command::new("xcrun")
        .args([
            "--sdk", "macosx", "clang", "-arch", arch, "-Wall", "-Wextra", "-Werror", "-c",
            keychain, "-o",
        ])
        .arg(&keychain_object)
        .status()
        .expect("start the Mac SDK C compiler");
    assert!(
        keychain_compiler.success(),
        "compile the desktop Rio Keychain adapter"
    );
    let librarian = Command::new("xcrun")
        .args(["--sdk", "macosx", "ar", "rcs"])
        .arg(&archive)
        .arg(&object)
        .arg(&keychain_object)
        .status()
        .expect("start the Mac SDK librarian");
    assert!(librarian.success(), "archive the Mac Rio socket verifier");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=kiki_darwin_peer");
    println!("cargo:rustc-link-lib=framework=Security");
    println!("cargo:rustc-link-lib=framework=CoreFoundation");
}
