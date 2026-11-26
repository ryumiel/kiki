//! Settings presentation contract.

#[derive(Clone, serde::Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct SettingsPresentationVisibility {
    pub visible: bool,
    pub revision: u32,
}

impl SettingsPresentationVisibility {
    pub fn admit(&self, expected: Option<u32>) -> Result<u32, &'static str> {
        if self.visible && expected.is_none_or(|expected| expected == self.revision) {
            Ok(self.revision)
        } else {
            Err("Settings presentation is unavailable")
        }
    }
}
