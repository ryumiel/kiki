//! Frontend preference record shared by its writer and Integration admission.
use crate::conversation_prompts::ConversationPrompts;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum View {
    #[default]
    Native,
    Observation,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Presentation {
    pub last_view: View,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Preferences {
    format_version: u8,
    #[serde(
        serialize_with = "serialize_target",
        deserialize_with = "deserialize_target"
    )]
    pub selected_target_id: Option<Uuid>,
    #[serde(deserialize_with = "nullable")]
    pub input_device: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub output_device: Option<String>,
    pub presentation: Presentation,
    #[serde(default, skip_serializing_if = "ConversationPrompts::is_empty")]
    pub conversation_prompts: ConversationPrompts,
}

fn serialize_target<S: serde::Serializer>(
    target: &Option<Uuid>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    target.map(|id| id.to_string()).serialize(serializer)
}

fn deserialize_target<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Uuid>, D::Error> {
    Option::<String>::deserialize(deserializer)?
        .map(|id| Uuid::parse_str(&id).map_err(serde::de::Error::custom))
        .transpose()
}

fn nullable<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(deserializer)
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            format_version: 1,
            selected_target_id: None,
            input_device: None,
            output_device: None,
            presentation: Presentation::default(),
            conversation_prompts: ConversationPrompts::default(),
        }
    }
}

pub fn decode(bytes: Option<&[u8]>) -> Result<Preferences, &'static str> {
    let Some(bytes) = bytes else {
        return Ok(Preferences::default());
    };
    let preferences = serde_json::from_slice::<Preferences>(bytes)
        .map_err(|_| "Frontend preferences are invalid")?;
    if preferences.format_version != 1 {
        return Err("Frontend preferences have an unsupported format");
    }
    Ok(preferences)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversation_prompts_default_for_existing_frontend_preferences() {
        let original = br#"{
            "format_version": 1,
            "selected_target_id": null,
            "input_device": "Headset",
            "output_device": null,
            "presentation": {"last_view": "native"}
        }"#;
        let mut preferences = decode(Some(original)).unwrap();
        assert!(preferences.conversation_prompts.is_empty());
        preferences.conversation_prompts.dcs.user_profile = "Synthetic preference".into();
        let bytes = serde_json::to_vec(&preferences).unwrap();
        let saved = decode(Some(&bytes)).unwrap();
        assert_eq!(saved.input_device.as_deref(), Some("Headset"));
        assert_eq!(
            saved.conversation_prompts.dcs.user_profile,
            "Synthetic preference"
        );
    }
}
