use std::{env, path::PathBuf, process::Command};

fn xcrun(args: &[&str]) -> String {
    let output = Command::new("xcrun")
        .args(args)
        .output()
        .expect("iOS build requires Xcode xcrun");
    assert!(
        output.status.success(),
        "Xcode tool/SDK unavailable: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("Xcode path must be UTF-8")
        .trim()
        .into()
}
fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("ios") {
        println!("cargo:rerun-if-changed=ios/DeviceMedia.swift");
        println!("cargo:rerun-if-changed=ios/ProtectedRio.swift");
        println!("cargo:rerun-if-changed=ios/RioPairingInput.swift");
        println!("cargo:rerun-if-changed=Info.ios.plist");
        println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
        let target = env::var("TARGET").unwrap();
        let simulator = target.ends_with("-sim") || target.starts_with("x86_64");
        let sdk_name = if simulator {
            "iphonesimulator"
        } else {
            "iphoneos"
        };
        let sdk = xcrun(&["--sdk", sdk_name, "--show-sdk-path"]);
        let swift = xcrun(&["--find", "swiftc"]);
        let arch = if target.starts_with("x86_64") {
            "x86_64"
        } else {
            "arm64"
        };
        let swift_target = format!(
            "{arch}-apple-ios26.0{}",
            if simulator { "-simulator" } else { "" }
        );
        let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
        let library = out.join("libkiki_ios_media.a");
        let status = Command::new(&swift)
            .args([
                "-swift-version",
                "5",
                "-O",
                "-emit-library",
                "-static",
                "-module-name",
                "KikiMedia",
                "-target",
                &swift_target,
                "-sdk",
                &sdk,
                "ios/DeviceMedia.swift",
                "ios/ProtectedRio.swift",
                "ios/RioPairingInput.swift",
                "-o",
            ])
            .arg(&library)
            .status()
            .expect("cannot launch selected Swift compiler");
        assert!(status.success(), "iOS native media compilation failed");
        println!("cargo:rustc-link-search=native={}", out.display());
        println!("cargo:rustc-link-lib=static=kiki_ios_media");
        let toolchain = PathBuf::from(swift)
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        println!(
            "cargo:rustc-link-search=native={}/lib/swift/{sdk_name}",
            toolchain.display()
        );
        println!("cargo:rustc-link-search=native={sdk}/usr/lib/swift");
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
        // Mach-O Swift objects carry LC_LINKER_OPTION entries for their
        // runtime libraries/frameworks; Apple's linker consumes these directly.
    }
    // Generate shared assets once before the role binaries compile. Expanding
    // generate_context! in each binary can read another compiler's partial output.
    let attributes = tauri_build::Attributes::new().codegen(tauri_build::CodegenContext::new());
    tauri_build::try_build(attributes).expect("failed to generate Tauri build context");
}
