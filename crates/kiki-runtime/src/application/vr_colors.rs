use super::settings_session::SettingsSessionCode;
use crate::settings::StyleOverridesCompat;

pub(super) fn validate(style: &StyleOverridesCompat) -> Result<(), SettingsSessionCode> {
    for color in [&style.bg_color, &style.text_color, &style.border_color]
        .into_iter()
        .flatten()
    {
        if kiki_vr::vr_settings::hex_to_rgba(color).is_none() {
            return Err(SettingsSessionCode::InvalidRequest);
        }
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn check_draft_colors(
    draft_style: impl Fn(serde_json::Value) -> Result<serde_json::Value, SettingsSessionCode>,
) {
    let mut settings = serde_json::to_value(crate::settings::VrSettingsCompat::default()).unwrap();
    assert_eq!(
        draft_style(settings.clone()).unwrap(),
        settings["style_overrides"]
    );

    let style = &mut settings["style_overrides"];
    style["bg_color"] = "#12345678".into();
    style["text_color"] = "#abc".into();
    style["border_color"] = "#abcdef".into();
    assert_eq!(
        draft_style(settings.clone()).unwrap(),
        settings["style_overrides"]
    );

    for field in ["bg_color", "text_color", "border_color"] {
        let mut invalid = settings.clone();
        invalid["style_overrides"][field] = "#zzzzzz".into();
        assert_eq!(
            draft_style(invalid),
            Err(SettingsSessionCode::InvalidRequest),
            "{field}"
        );
    }
}
