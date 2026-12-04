use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const KIKI_EXPORT_BLOCK: &str = "--[[ KIKI BEGIN EXPORT BLOCK ]]\nlocal lfs_status, lfs = pcall(require, 'lfs')\nif lfs_status and lfs and type(lfs.writedir) == \"function\" then\n    local exportPath = lfs.writedir() .. [[Scripts\\KikiExport.lua]]\n    local export_status, err = pcall(dofile, exportPath)\n    if not export_status then\n        log.write(\"KIKI\", log.ERROR, \"Failed to execute KikiExport.lua: \" .. tostring(err))\n    end\nelse\n    log.write(\"KIKI\", log.ERROR, \"Failed to load LuaFileSystem or invalid lfs.writedir()\")\nend\n--[[ KIKI END EXPORT BLOCK ]]";

const KIKI_EXPORT_FILE_BYTES: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../scripts/dcs/KikiExport.lua"
));

macro_rules! vaicom_lua {
    ($file:literal) => {
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../scripts/vaicom-lua/",
            $file
        ))
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LuaSource {
    pub bytes: &'static [u8],
    /// Filename for dev-override disk lookup. `None` for inline / kiki-owned content.
    pub resource_name: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LuaSourceSet {
    pub parts: &'static [LuaSource],
}

impl LuaSourceSet {
    pub const fn new(parts: &'static [LuaSource]) -> Self {
        Self { parts }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ManagedBlock {
    pub id: &'static str,
    pub content: LuaSourceSet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LuaAppendSpec {
    pub base_when_missing: LuaSourceSet,
    pub managed_blocks: &'static [ManagedBlock],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LuaReplaceSpec {
    pub baseline_resource: Option<&'static str>,
    pub content: LuaSourceSet,
    pub signature: LuaSourceSet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LuaContentSpec {
    Append(LuaAppendSpec),
    Replace(LuaReplaceSpec),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LuaFileType {
    Append,
    Replace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LuaFile {
    pub name: &'static str,
    pub filename: &'static str,
    pub install_folder: &'static str,
    pub is_root: bool,
    pub file_type: LuaFileType,
    pub content: LuaContentSpec,
}

impl LuaFile {
    pub fn target_path(&self, dcs_root: &PathBuf, saved_games: &PathBuf) -> PathBuf {
        let base = if self.is_root { dcs_root } else { saved_games };
        base.join(self.install_folder).join(self.filename)
    }
}

const PANEL_PATCH: [LuaSource; 1] = [LuaSource {
    bytes: vaicom_lua!("Append.Core.RadioCommandDialogsPanel.lua"),
    resource_name: Some("Append.Core.RadioCommandDialogsPanel.lua"),
}];
const TAB_PATCH: [LuaSource; 1] = [LuaSource {
    bytes: vaicom_lua!("Append.Core.TabSheetBar.lua"),
    resource_name: Some("Append.Core.TabSheetBar.lua"),
}];
const SPEECH_PATCH: [LuaSource; 1] = [LuaSource {
    bytes: vaicom_lua!("Append.Core.speech.lua"),
    resource_name: Some("Append.Core.speech.lua"),
}];
const COMMON_PATCH: [LuaSource; 1] = [LuaSource {
    bytes: vaicom_lua!("Append.Core.common.lua"),
    resource_name: Some("Append.Core.common.lua"),
}];
const GAME_MESSAGES_PATCH: [LuaSource; 1] = [LuaSource {
    bytes: vaicom_lua!("Append.Core.gameMessages.lua"),
    resource_name: Some("Append.Core.gameMessages.lua"),
}];
const EXPORT_VAICOM_BLOCK: [LuaSource; 1] = [LuaSource {
    bytes: vaicom_lua!("Append.Core.Export.lua"),
    resource_name: Some("Append.Core.Export.lua"),
}];
const EXPORT_KIKI_BLOCK: [LuaSource; 1] = [LuaSource {
    bytes: KIKI_EXPORT_BLOCK.as_bytes(),
    resource_name: None,
}];
const VAICOM_EXPORT_PATCH: [LuaSource; 1] = [LuaSource {
    bytes: vaicom_lua!("Append.Core.VAICOMPRO.export.lua"),
    resource_name: Some("Append.Core.VAICOMPRO.export.lua"),
}];
const VAICOM_EXPORT_CONTENT: [LuaSource; 2] = [
    LuaSource {
        bytes: b"",
        resource_name: None,
    },
    LuaSource {
        bytes: vaicom_lua!("Append.Core.VAICOMPRO.export.lua"),
        resource_name: Some("Append.Core.VAICOMPRO.export.lua"),
    },
];
const KIKI_EXPORT_FILE: [LuaSource; 1] = [LuaSource {
    bytes: KIKI_EXPORT_FILE_BYTES,
    resource_name: None,
}];
const EMPTY_SOURCES: [LuaSource; 0] = [];

const PANEL_APPEND_BLOCKS: [ManagedBlock; 1] = [ManagedBlock {
    id: "vaicom-rcdp",
    content: LuaSourceSet::new(&PANEL_PATCH),
}];
const TAB_APPEND_BLOCKS: [ManagedBlock; 1] = [ManagedBlock {
    id: "vaicom-tabsheet",
    content: LuaSourceSet::new(&TAB_PATCH),
}];
const SPEECH_APPEND_BLOCKS: [ManagedBlock; 1] = [ManagedBlock {
    id: "vaicom-speech",
    content: LuaSourceSet::new(&SPEECH_PATCH),
}];
const COMMON_APPEND_BLOCKS: [ManagedBlock; 1] = [ManagedBlock {
    id: "vaicom-common",
    content: LuaSourceSet::new(&COMMON_PATCH),
}];
const EXPORT_APPEND_BLOCKS: [ManagedBlock; 2] = [
    ManagedBlock {
        id: "vaicom-export",
        content: LuaSourceSet::new(&EXPORT_VAICOM_BLOCK),
    },
    ManagedBlock {
        id: "kiki-export",
        content: LuaSourceSet::new(&EXPORT_KIKI_BLOCK),
    },
];

pub(crate) fn strip_utf8_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)
}

fn render_source(source: LuaSource, override_dir: Option<&Path>) -> io::Result<Vec<u8>> {
    let bytes = match (override_dir, source.resource_name) {
        (Some(dir), Some(name)) => match fs::read(dir.join(name)) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => source.bytes.to_vec(),
            Err(e) => return Err(e),
        },
        _ => source.bytes.to_vec(),
    };
    Ok(strip_utf8_bom(&bytes).to_vec())
}

fn join_rendered_parts(parts: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in parts.iter().filter(|part| !part.is_empty()) {
        if !out.is_empty() {
            out.push(b'\n');
        }
        out.extend_from_slice(part);
    }
    out
}

pub(crate) fn render_source_set(
    set: LuaSourceSet,
    override_dir: Option<&Path>,
) -> io::Result<Vec<u8>> {
    let mut parts = Vec::with_capacity(set.parts.len());
    for source in set.parts {
        parts.push(render_source(*source, override_dir)?);
    }
    Ok(join_rendered_parts(&parts))
}

pub(crate) fn render_file_base_content(
    file: &LuaFile,
    override_dir: Option<&Path>,
) -> io::Result<Vec<u8>> {
    match file.content {
        LuaContentSpec::Append(spec) => render_source_set(spec.base_when_missing, override_dir),
        LuaContentSpec::Replace(_) => render_file_replace_content(file, override_dir, None),
    }
}

#[cfg(test)]
pub(crate) fn render_file_vanilla_content(
    file: &LuaFile,
    override_dir: Option<&Path>,
) -> io::Result<Vec<u8>> {
    match file.content {
        LuaContentSpec::Append(spec) => render_source_set(spec.base_when_missing, override_dir),
        LuaContentSpec::Replace(spec) => render_baseline(spec, override_dir, None),
    }
}

// An installed file can already contain a patch. Only reuse bytes that match
// the complete pinned vanilla prefix, in either original line-ending form.
fn verified_game_messages(installed: &[u8]) -> Option<&[u8]> {
    let installed = strip_utf8_bom(installed);
    [
        (
            6357,
            "bc78d547b224a5db6f5c9d98c6dede7dd0316cd5fd3a4ee1c387ed9c827bf24e",
        ),
        (
            6102,
            "c5b148ce9465cf6a1c0ddf1cad2644cff1e53ec26bfecbccafa3af85b0a868c5",
        ),
    ]
    .into_iter()
    .find_map(|(len, digest)| {
        let (prefix, suffix) = installed.split_at_checked(len)?;
        let patch = strip_utf8_bom(vaicom_lua!("Append.Core.gameMessages.lua"));
        let recognized = suffix.is_empty() || suffix.strip_prefix(b"\n") == Some(patch);
        (recognized && super::markers::sha256_hex(prefix) == digest).then_some(prefix)
    })
}

fn render_baseline(
    spec: LuaReplaceSpec,
    override_dir: Option<&Path>,
    installed: Option<&[u8]>,
) -> io::Result<Vec<u8>> {
    let Some(resource) = spec.baseline_resource else {
        return Ok(Vec::new());
    };
    // --vaicom-source explicitly selects local developer inputs for every Lua resource.
    if let Some(dir) = override_dir {
        match fs::read(dir.join(resource)) {
            Ok(bytes) if !strip_utf8_bom(&bytes).is_empty() => {
                return Ok(strip_utf8_bom(&bytes).to_vec())
            }
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "empty VAICOM baseline",
                ))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    const REQUIRED: &str =
        "provide a recognized local gameMessages.lua or a trusted --vaicom-source baseline";
    let missing = || io::Error::new(io::ErrorKind::InvalidData, REQUIRED);
    installed
        .and_then(verified_game_messages)
        .map(<[u8]>::to_vec)
        .ok_or_else(missing)
}

pub(crate) fn render_file_replace_content(
    file: &LuaFile,
    override_dir: Option<&Path>,
    installed: Option<&[u8]>,
) -> io::Result<Vec<u8>> {
    match file.content {
        LuaContentSpec::Replace(spec) => {
            let baseline = render_baseline(spec, override_dir, installed)?;
            let content = render_source_set(spec.content, override_dir)?;
            Ok(join_rendered_parts(&[baseline, content]))
        }
        LuaContentSpec::Append(spec) => {
            let mut parts = vec![render_source_set(spec.base_when_missing, override_dir)?];
            for block in spec.managed_blocks {
                parts.push(render_source_set(block.content, override_dir)?);
            }
            Ok(join_rendered_parts(&parts))
        }
    }
}

pub(crate) fn render_file_signature_content(
    file: &LuaFile,
    override_dir: Option<&Path>,
) -> io::Result<Vec<u8>> {
    match file.content {
        LuaContentSpec::Append(spec) => {
            let mut parts = Vec::with_capacity(spec.managed_blocks.len());
            for block in spec.managed_blocks {
                parts.push(render_source_set(block.content, override_dir)?);
            }
            Ok(join_rendered_parts(&parts))
        }
        LuaContentSpec::Replace(spec) => render_source_set(spec.signature, override_dir),
    }
}

pub(crate) fn render_append_managed_blocks(
    file: &LuaFile,
    override_dir: Option<&Path>,
) -> io::Result<Vec<Vec<u8>>> {
    match file.content {
        LuaContentSpec::Append(spec) => spec
            .managed_blocks
            .iter()
            .map(|block| render_source_set(block.content, override_dir))
            .collect(),
        LuaContentSpec::Replace(_) => Ok(Vec::new()),
    }
}

pub static CORE_LUA_FILES: &[LuaFile] = &[
    LuaFile {
        name: "RadioCommandDialogsPanel",
        filename: "RadioCommandDialogsPanel.lua",
        install_folder: r"Scripts\UI\RadioCommandDialogPanel",
        is_root: true,
        file_type: LuaFileType::Append,
        content: LuaContentSpec::Append(LuaAppendSpec {
            base_when_missing: LuaSourceSet::new(&EMPTY_SOURCES),
            managed_blocks: &PANEL_APPEND_BLOCKS,
        }),
    },
    LuaFile {
        name: "TabSheetBar",
        filename: "TabSheetBar.lua",
        install_folder: r"Scripts\UI\RadioCommandDialogPanel",
        is_root: true,
        file_type: LuaFileType::Append,
        content: LuaContentSpec::Append(LuaAppendSpec {
            base_when_missing: LuaSourceSet::new(&EMPTY_SOURCES),
            managed_blocks: &TAB_APPEND_BLOCKS,
        }),
    },
    LuaFile {
        name: "speech",
        filename: "speech.lua",
        install_folder: r"Scripts\Speech",
        is_root: true,
        file_type: LuaFileType::Append,
        content: LuaContentSpec::Append(LuaAppendSpec {
            base_when_missing: LuaSourceSet::new(&EMPTY_SOURCES),
            managed_blocks: &SPEECH_APPEND_BLOCKS,
        }),
    },
    LuaFile {
        name: "common",
        filename: "common.lua",
        install_folder: r"Scripts\Speech",
        is_root: true,
        file_type: LuaFileType::Append,
        content: LuaContentSpec::Append(LuaAppendSpec {
            base_when_missing: LuaSourceSet::new(&EMPTY_SOURCES),
            managed_blocks: &COMMON_APPEND_BLOCKS,
        }),
    },
    LuaFile {
        name: "gameMessages",
        filename: "gameMessages.lua",
        install_folder: r"Scripts\UI",
        is_root: true,
        file_type: LuaFileType::Replace,
        content: LuaContentSpec::Replace(LuaReplaceSpec {
            baseline_resource: Some("Orig.Core.gameMessages.lua"),
            content: LuaSourceSet::new(&GAME_MESSAGES_PATCH),
            signature: LuaSourceSet::new(&GAME_MESSAGES_PATCH),
        }),
    },
    LuaFile {
        name: "Export",
        filename: "Export.lua",
        install_folder: "Scripts",
        is_root: false,
        file_type: LuaFileType::Append,
        content: LuaContentSpec::Append(LuaAppendSpec {
            base_when_missing: LuaSourceSet::new(&EMPTY_SOURCES),
            managed_blocks: &EXPORT_APPEND_BLOCKS,
        }),
    },
    LuaFile {
        name: "VAICOMPRO.export",
        filename: "VAICOMPRO.export.lua",
        install_folder: r"Scripts\VAICOMPRO",
        is_root: false,
        file_type: LuaFileType::Replace,
        content: LuaContentSpec::Replace(LuaReplaceSpec {
            baseline_resource: None,
            content: LuaSourceSet::new(&VAICOM_EXPORT_CONTENT),
            signature: LuaSourceSet::new(&VAICOM_EXPORT_PATCH),
        }),
    },
    LuaFile {
        name: "KikiExport",
        filename: "KikiExport.lua",
        install_folder: "Scripts",
        is_root: false,
        file_type: LuaFileType::Replace,
        content: LuaContentSpec::Replace(LuaReplaceSpec {
            baseline_resource: None,
            content: LuaSourceSet::new(&KIKI_EXPORT_FILE),
            signature: LuaSourceSet::new(&KIKI_EXPORT_FILE),
        }),
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_messages_refuses_unrecognized_installation_without_external_baseline() {
        let game_messages = CORE_LUA_FILES
            .iter()
            .find(|file| file.name == "gameMessages")
            .unwrap();
        for bytes in [None, Some(b"unknown installation".as_slice())] {
            let error = render_file_replace_content(game_messages, None, bytes).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().contains("--vaicom-source"));
        }
    }
}
