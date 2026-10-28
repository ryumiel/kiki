//! Exact external VAICOM installation fingerprints. No fuzzy/version matching.
use super::backup::sha256_hex;
use super::plan::PlannedPatchFile;

/// Captured DCS 2.9.30.28738 / VAICOM 3.0.9.2 installation. Full-file hashes
/// deliberately bind the DCS prefix too; another DCS revision must be inspected
/// before adding support. No proprietary DCS source is embedded here.
pub(crate) fn recognized(file: &PlannedPatchFile, bytes: &[u8]) -> bool {
    let expected = match file.file_id {
        "RadioCommandDialogsPanel" => {
            "918cbb4a0f5ddaa05510f91554822ab6e2c8a54a85792f213e43fe827d24beb3"
        }
        "TabSheetBar" => "0a4d3c7eea3987febd20349b6d8fb495aa0bd92fb29581639b369c841419877f",
        "speech" => "87a2a1e571950360b8058fca7051ed5cb3a999003e91891a252fe7c1cfdb59d1",
        "common" => "6518b98e49e3135c4abdd3ef85692171d5dae5bc008707618bb48c59b91f3370",
        "VAICOMPRO.export" => "a552c3738c73c4cb7fe34e66f92736dc32d0d7bea64b8847000e23a3dcf78224",
        // Exact KikiExport from the same captured installation, before lifecycle repair.
        "KikiExport" => "ff19b94b1aa90cd5f330387c6b7c2bdc481d0cc7fc466e03cab42a82f6da900a",
        _ => return false,
    };
    sha256_hex(bytes) == expected
}

pub(crate) fn append_baseline<'a>(file: &PlannedPatchFile, bytes: &'a [u8]) -> &'a [u8] {
    if recognized(file, bytes) && file.definition.is_root {
        let marker = b"-- VAICOM PRO server-side script";
        if let Some(offset) = bytes
            .windows(marker.len())
            .position(|window| window == marker)
        {
            return &bytes[..offset];
        }
    }
    bytes
}
