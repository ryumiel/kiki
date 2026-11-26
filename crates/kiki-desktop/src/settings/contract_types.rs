//! Settings presentation contract.

#[derive(Clone, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SettingsPresentationVisibility {
    pub visible: bool,
    pub revision: u32,
}
