const GIT_LFS_V1_HEADER: &[u8] = b"version https://git-lfs.github.com/spec/v1";

pub(crate) fn is_git_lfs_pointer_prefix(bytes: &[u8]) -> bool {
    let Some(remainder) = bytes.strip_prefix(GIT_LFS_V1_HEADER) else {
        return false;
    };

    remainder.starts_with(b"\n") || remainder.starts_with(b"\r\n")
}
