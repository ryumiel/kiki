use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LuaFileType {
    Append,
    Replace,
}

#[derive(Debug, Clone)]
pub struct LuaFile {
    pub name: &'static str,
    pub filename: &'static str,
    pub install_folder: &'static str,
    pub is_root: bool,
    pub file_type: LuaFileType,
    pub orig_resource: &'static str,
    pub append_resource: &'static str,
}

impl LuaFile {
    pub fn target_path(&self, dcs_root: &PathBuf, saved_games: &PathBuf) -> PathBuf {
        let base = if self.is_root { dcs_root } else { saved_games };
        base.join(self.install_folder).join(self.filename)
    }

    pub fn orig_source_path(&self, vaicom_files: &Path) -> PathBuf {
        vaicom_files.join(self.orig_resource)
    }

    pub fn append_source_path(&self, vaicom_files: &Path) -> PathBuf {
        vaicom_files.join(self.append_resource)
    }
}

pub static CORE_LUA_FILES: &[LuaFile] = &[
    LuaFile {
        name: "RadioCommandDialogsPanel",
        filename: "RadioCommandDialogsPanel.lua",
        install_folder: r"Scripts\UI\RadioCommandDialogPanel",
        is_root: true,
        file_type: LuaFileType::Append,
        orig_resource: "Orig.Core.RadioCommandDialogsPanel.lua",
        append_resource: "Append.Core.RadioCommandDialogsPanel.lua",
    },
    LuaFile {
        name: "TabSheetBar",
        filename: "TabSheetBar.lua",
        install_folder: r"Scripts\UI\RadioCommandDialogPanel",
        is_root: true,
        file_type: LuaFileType::Append,
        orig_resource: "Orig.Core.TabSheetBar.lua",
        append_resource: "Append.Core.TabSheetBar.lua",
    },
    LuaFile {
        name: "speech",
        filename: "speech.lua",
        install_folder: r"Scripts\Speech",
        is_root: true,
        file_type: LuaFileType::Append,
        orig_resource: "Orig.Core.speech.lua",
        append_resource: "Append.Core.speech.lua",
    },
    LuaFile {
        name: "common",
        filename: "common.lua",
        install_folder: r"Scripts\Speech",
        is_root: true,
        file_type: LuaFileType::Append,
        orig_resource: "Orig.Core.common.lua",
        append_resource: "Append.Core.common.lua",
    },
    LuaFile {
        name: "gameMessages",
        filename: "gameMessages.lua",
        install_folder: r"Scripts\UI",
        is_root: true,
        file_type: LuaFileType::Replace,
        orig_resource: "Orig.Core.gameMessages.lua",
        append_resource: "Append.Core.gameMessages.lua",
    },
    LuaFile {
        name: "Export",
        filename: "Export.lua",
        install_folder: "Scripts",
        is_root: false,
        file_type: LuaFileType::Append,
        orig_resource: "Orig.Core.Export.lua",
        append_resource: "Append.Core.Export.lua",
    },
    LuaFile {
        name: "VAICOMPRO.export",
        filename: "VAICOMPRO.export.lua",
        install_folder: r"Scripts\VAICOMPRO",
        is_root: false,
        file_type: LuaFileType::Replace,
        orig_resource: "Orig.Core.VAICOMPRO.export.lua",
        append_resource: "Append.Core.VAICOMPRO.export.lua",
    },
];
