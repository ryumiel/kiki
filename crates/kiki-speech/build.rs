mod build_support;

use anyhow::{bail, Context};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

const VOSK_ASSETS: [VoskAsset; 5] = [
    VoskAsset::runtime_dll("libvosk.dll"),
    VoskAsset::runtime_dll("libgcc_s_seh-1.dll"),
    VoskAsset::runtime_dll("libstdc++-6.dll"),
    VoskAsset::runtime_dll("libwinpthread-1.dll"),
    VoskAsset::linker_only("libvosk.lib"),
];

const VOSK_RECOVERY: &str =
    "for the default checkout, run `git lfs pull` or `scripts/download-vosk.ps1 -Force`; \
     if VOSK_LIB_DIR is set, materialize all five required files there or unset it";

struct VoskAsset {
    name: &'static str,
    copy_to_target: bool,
}

impl VoskAsset {
    const fn runtime_dll(name: &'static str) -> Self {
        Self {
            name,
            copy_to_target: true,
        }
    }

    const fn linker_only(name: &'static str) -> Self {
        Self {
            name,
            copy_to_target: false,
        }
    }
}

fn main() -> anyhow::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build_support.rs");
    println!("cargo:rerun-if-env-changed=VOSK_LIB_DIR");

    if std::env::var_os("CARGO_FEATURE_VOSK_RECOGNITION").is_some() {
        let target_os = std::env::var("CARGO_CFG_TARGET_OS")
            .context("CARGO_CFG_TARGET_OS is not set for kiki-speech build script")?;

        match build_support::classify_vosk_target(&target_os) {
            build_support::VoskTarget::Windows => {
                let vosk_dir = resolve_vosk_dir_windows()?;
                let source_paths = vosk_source_paths(&vosk_dir);

                watch_vosk_inputs(&source_paths);
                validate_vosk_inputs(&source_paths, VOSK_RECOVERY)?;

                println!("cargo:rustc-link-search=native={}", vosk_dir.display());
                let target_dir = find_target_profile_dir()?;
                copy_vosk_dlls_to_target(&vosk_dir, &target_dir)?;
            }
            build_support::VoskTarget::Linux => {
                let vosk_dir =
                    std::env::var("VOSK_LIB_DIR").unwrap_or_else(|_| "/usr/local/lib".to_string());

                println!("cargo:rustc-link-search=native={}", vosk_dir);
                println!("cargo:rustc-link-lib=dylib=vosk");
            }
            build_support::VoskTarget::Macos => prepare_vosk_macos()?,
            build_support::VoskTarget::Unsupported => {}
        }
    }

    Ok(())
}

/// Resolve workspace root from CARGO_MANIFEST_DIR (crates/kiki-speech → workspace root).
fn workspace_root() -> anyhow::Result<PathBuf> {
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")
        .context("CARGO_MANIFEST_DIR is not set for kiki-speech build script")?;
    PathBuf::from(manifest_dir)
        .join("../..")
        .canonicalize()
        .context("failed to resolve workspace root from CARGO_MANIFEST_DIR")
}

fn resolve_vosk_dir_windows() -> anyhow::Result<PathBuf> {
    match std::env::var_os("VOSK_LIB_DIR") {
        Some(path) => Ok(PathBuf::from(path)),
        None => Ok(workspace_root()?
            .join("third_party")
            .join("vosk-win64-0.3.45")),
    }
}

fn vosk_source_paths(vosk_dir: &Path) -> Vec<PathBuf> {
    VOSK_ASSETS
        .iter()
        .map(|asset| vosk_dir.join(asset.name))
        .collect()
}

fn watch_vosk_inputs(source_paths: &[PathBuf]) {
    for path in source_paths {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}

fn validate_vosk_inputs(source_paths: &[PathBuf], recovery: &str) -> anyhow::Result<()> {
    for path in source_paths {
        let metadata = path.symlink_metadata().with_context(|| {
            format!(
                "required Vosk asset is missing or unreadable: {}; {recovery}",
                path.display()
            )
        })?;
        if !metadata.is_file() {
            bail!(
                "required Vosk asset is not a regular file: {}; {recovery}",
                path.display()
            );
        }

        let file = File::open(path).with_context(|| {
            format!(
                "failed to open required Vosk asset: {}; {recovery}",
                path.display()
            )
        })?;
        let mut prefix = Vec::with_capacity(64);
        file.take(64).read_to_end(&mut prefix).with_context(|| {
            format!(
                "failed to read required Vosk asset: {}; {recovery}",
                path.display()
            )
        })?;
        if build_support::is_git_lfs_pointer_prefix(&prefix) {
            bail!(
                "required Vosk asset is an unmaterialized Git LFS pointer: {}; {recovery}",
                path.display()
            );
        }
    }

    Ok(())
}

fn copy_vosk_dlls_to_target(vosk_dir: &Path, target_dir: &Path) -> anyhow::Result<()> {
    copy_runtime_dlls(vosk_dir, target_dir)?;

    let deps_dir = target_dir.join("deps");
    if deps_dir.is_dir() {
        copy_runtime_dlls(vosk_dir, &deps_dir)?;
    }

    Ok(())
}

fn copy_runtime_dlls(vosk_dir: &Path, destination: &Path) -> anyhow::Result<()> {
    for asset in &VOSK_ASSETS {
        if !asset.copy_to_target {
            continue;
        }

        let source = vosk_dir.join(asset.name);
        let target = destination.join(asset.name);
        if build_support::paths_refer_to_same_file(&source, &target).with_context(|| {
            format!(
                "failed to compare Vosk runtime DLL paths {} and {}",
                source.display(),
                target.display()
            )
        })? {
            continue;
        }
        std::fs::copy(&source, &target).with_context(|| {
            format!(
                "failed to copy Vosk runtime DLL from {} to {}",
                source.display(),
                target.display()
            )
        })?;
    }

    Ok(())
}

fn find_target_profile_dir() -> anyhow::Result<PathBuf> {
    let out_dir =
        std::env::var_os("OUT_DIR").context("OUT_DIR is not set for kiki-speech build script")?;
    let mut path = PathBuf::from(&out_dir);
    while path.pop() {
        if path.file_name().and_then(|n| n.to_str()) == Some("build") {
            path.pop();
            return Ok(path);
        }
    }

    bail!(
        "failed to resolve Cargo profile directory from OUT_DIR {}",
        Path::new(&out_dir).display()
    )
}

fn prepare_vosk_macos() -> anyhow::Result<()> {
    println!("cargo:rerun-if-env-changed=KIKI_MACOS_VOSK_STAGE");
    let link_dir = if let Some(stage) = std::env::var_os("KIKI_MACOS_VOSK_STAGE") {
        let stage = PathBuf::from(stage);
        let inputs = [stage.join("libvosk.dylib")];
        watch_vosk_inputs(&inputs);
        validate_vosk_inputs(&inputs, "run the macOS desktop packager to stage Vosk")?;
        stage
    } else {
        stage_macos_development_vosk()?
    };
    println!("cargo:rustc-link-search=native={}", link_dir.display());
    println!("cargo:rustc-link-lib=dylib=vosk");
    Ok(())
}

/// The dylib's absolute install name reaches downstream development binaries,
/// so workspace tests can run without DYLD overrides or consumer linker flags.
fn stage_macos_development_vosk() -> anyhow::Result<PathBuf> {
    let vosk_dir = match std::env::var_os("VOSK_LIB_DIR") {
        Some(path) => PathBuf::from(path),
        None => workspace_root()?.join("third_party/vosk-osx-universal2-0.3.44"),
    };
    let source = vosk_dir.join("libvosk.dylib");
    let sources = [source.clone()];
    watch_vosk_inputs(&sources);
    validate_vosk_inputs(
        &sources,
        "run `git lfs pull` or `bash scripts/download-vosk-macos.sh`; if VOSK_LIB_DIR is set, materialize libvosk.dylib there or unset it",
    )?;
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").context("OUT_DIR is not set")?)
        .canonicalize()
        .context("failed to resolve OUT_DIR")?;
    let staged = out_dir.join("libvosk.dylib");
    // Never patch the vendored input or a caller's custom library.
    if build_support::paths_refer_to_same_file(&source, &staged)? {
        bail!("VOSK_LIB_DIR must not point to the Cargo staging directory");
    }
    std::fs::copy(&source, &staged).context("failed to stage macOS Vosk library")?;
    for (tool, args) in [
        (
            "install_name_tool",
            vec![
                std::ffi::OsStr::new("-id"),
                staged.as_os_str(),
                staged.as_os_str(),
            ],
        ),
        (
            "codesign",
            vec![
                std::ffi::OsStr::new("--force"),
                std::ffi::OsStr::new("--sign"),
                std::ffi::OsStr::new("-"),
                staged.as_os_str(),
            ],
        ),
    ] {
        let output = std::process::Command::new(tool)
            .args(args)
            .output()
            .with_context(|| format!("failed to run {tool}; install Xcode Command Line Tools"))?;
        if !output.status.success() {
            bail!(
                "{tool} failed for {}: {}",
                staged.display(),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
    Ok(out_dir)
}
