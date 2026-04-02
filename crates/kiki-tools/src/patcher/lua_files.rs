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
    pub vanilla: LuaSourceSet,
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
const GAME_MESSAGES_ORIG: [LuaSource; 1] = [LuaSource {
    bytes: vaicom_lua!("Orig.Core.gameMessages.lua"),
    resource_name: Some("Orig.Core.gameMessages.lua"),
}];
const GAME_MESSAGES_PATCH: [LuaSource; 1] = [LuaSource {
    bytes: vaicom_lua!("Append.Core.gameMessages.lua"),
    resource_name: Some("Append.Core.gameMessages.lua"),
}];
const GAME_MESSAGES_CONTENT: [LuaSource; 2] = [
    LuaSource {
        bytes: vaicom_lua!("Orig.Core.gameMessages.lua"),
        resource_name: Some("Orig.Core.gameMessages.lua"),
    },
    LuaSource {
        bytes: vaicom_lua!("Append.Core.gameMessages.lua"),
        resource_name: Some("Append.Core.gameMessages.lua"),
    },
];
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
        LuaContentSpec::Replace(spec) => render_source_set(spec.content, override_dir),
    }
}

#[cfg(test)]
pub(crate) fn render_file_vanilla_content(
    file: &LuaFile,
    override_dir: Option<&Path>,
) -> io::Result<Vec<u8>> {
    match file.content {
        LuaContentSpec::Append(spec) => render_source_set(spec.base_when_missing, override_dir),
        LuaContentSpec::Replace(spec) => render_source_set(spec.vanilla, override_dir),
    }
}

pub(crate) fn render_file_replace_content(
    file: &LuaFile,
    override_dir: Option<&Path>,
) -> io::Result<Vec<u8>> {
    match file.content {
        LuaContentSpec::Replace(spec) => render_source_set(spec.content, override_dir),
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
            vanilla: LuaSourceSet::new(&GAME_MESSAGES_ORIG),
            content: LuaSourceSet::new(&GAME_MESSAGES_CONTENT),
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
            vanilla: LuaSourceSet::new(&EMPTY_SOURCES),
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
            vanilla: LuaSourceSet::new(&EMPTY_SOURCES),
            content: LuaSourceSet::new(&KIKI_EXPORT_FILE),
            signature: LuaSourceSet::new(&KIKI_EXPORT_FILE),
        }),
    },
];
