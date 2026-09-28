use std::io;
use std::path::Path;

const GIT_LFS_V1_HEADER: &[u8] = b"version https://git-lfs.github.com/spec/v1";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum VoskTarget {
    Windows,
    Linux,
    Macos,
    Unsupported,
}

pub(crate) fn classify_vosk_target(target_os: &str) -> VoskTarget {
    match target_os {
        "windows" => VoskTarget::Windows,
        "linux" => VoskTarget::Linux,
        "macos" => VoskTarget::Macos,
        _ => VoskTarget::Unsupported,
    }
}

pub(crate) fn is_git_lfs_pointer_prefix(bytes: &[u8]) -> bool {
    let Some(remainder) = bytes.strip_prefix(GIT_LFS_V1_HEADER) else {
        return false;
    };

    remainder.starts_with(b"\n") || remainder.starts_with(b"\r\n")
}

pub(crate) fn paths_refer_to_same_file(source: &Path, target: &Path) -> io::Result<bool> {
    let target = match target.canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };

    Ok(source.canonicalize()? == target)
}
