#[path = "../build_support.rs"]
mod build_support;

use build_support::is_git_lfs_pointer_prefix;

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
