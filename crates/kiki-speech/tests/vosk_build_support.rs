#[path = "../build_support.rs"]
mod build_support;

use build_support::{
    classify_vosk_target, is_git_lfs_pointer_prefix, paths_refer_to_same_file, VoskTarget,
};

#[test]
fn classifies_cargo_target_os_for_vosk_handling() {
    assert_eq!(classify_vosk_target("windows"), VoskTarget::Windows);
    assert_eq!(classify_vosk_target("linux"), VoskTarget::Linux);
    assert_eq!(classify_vosk_target("macos"), VoskTarget::Macos);
    assert_eq!(classify_vosk_target("ios"), VoskTarget::Unsupported);
}

#[test]
fn detects_canonical_git_lfs_v1_pointer_prefix() {
    let lf_pointer = b"version https://git-lfs.github.com/spec/v1\noid sha256:abc\nsize 123\n";
    let crlf_pointer =
        b"version https://git-lfs.github.com/spec/v1\r\noid sha256:abc\r\nsize 123\r\n";

    assert!(is_git_lfs_pointer_prefix(lf_pointer));
    assert!(is_git_lfs_pointer_prefix(crlf_pointer));
}

#[test]
fn accepts_non_pointer_prefixes() {
    assert!(!is_git_lfs_pointer_prefix(b"MZ\x90\0binary"));
    assert!(!is_git_lfs_pointer_prefix(b""));
    assert!(!is_git_lfs_pointer_prefix(
        b"version https://git-lfs.github.com/spec/v10\n"
    ));
    assert!(!is_git_lfs_pointer_prefix(
        b"version https://git-lfs.github.com/spec/v1-extra\n"
    ));
}

#[test]
fn detects_equivalent_existing_paths() {
    let manifest_dir = std::env::current_dir().expect("test package directory");
    let source = manifest_dir.join("Cargo.toml");
    let equivalent = manifest_dir.join("tests").join("..").join("Cargo.toml");

    assert!(paths_refer_to_same_file(&source, &equivalent).unwrap());
}

#[test]
fn missing_target_is_not_the_same_file() {
    let manifest_dir = std::env::current_dir().expect("test package directory");
    let source = manifest_dir.join("Cargo.toml");
    let missing = manifest_dir.join("target-that-does-not-exist.dll");

    assert!(!paths_refer_to_same_file(&source, &missing).unwrap());
}
