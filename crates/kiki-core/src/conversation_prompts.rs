use serde::{Deserialize, Serialize};

pub const INTEGRATION_PATH: &str = "config/conversation-prompts.json";
const FIELD_BYTE_LIMIT: usize = 2048;

#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConversationPrompts {
    pub general: PromptPair,
    pub dcs: PromptPair,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct PromptPair {
    pub user_profile: String,
    pub ai_persona: String,
}

impl ConversationPrompts {
    pub(crate) fn is_empty(&self) -> bool {
        self.fields().into_iter().all(str::is_empty)
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self
            .fields()
            .into_iter()
            .any(|text| text.len() > FIELD_BYTE_LIMIT)
        {
            return Err("Each prompt must be 2048 UTF-8 bytes or fewer");
        }
        Ok(())
    }

    pub fn snapshot(&self, mode: &str) -> Option<serde_json::Value> {
        let pair = match mode {
            "general" => &self.general,
            "dcs" => &self.dcs,
            _ => return None,
        };
        (!pair.user_profile.is_empty() || !pair.ai_persona.is_empty())
            .then(|| serde_json::json!(pair))
    }

    fn fields(&self) -> [&str; 4] {
        [
            &self.general.user_profile,
            &self.general.ai_persona,
            &self.dcs.user_profile,
            &self.dcs.ai_persona,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversation_prompts_snapshot_uses_only_the_bound_mode() {
        let mut prompts = ConversationPrompts::default();
        assert!(prompts.snapshot("general").is_none());
        prompts.general.user_profile = "General profile".into();
        prompts.dcs.ai_persona = "Cockpit persona".into();
        assert_eq!(
            prompts.snapshot("general").unwrap(),
            serde_json::json!({"user_profile":"General profile","ai_persona":""})
        );
        assert_eq!(
            prompts.snapshot("dcs").unwrap(),
            serde_json::json!({"user_profile":"","ai_persona":"Cockpit persona"})
        );
        assert!(prompts.snapshot("training").is_none());
    }

    #[test]
    fn conversation_prompts_measure_each_field_in_utf8_bytes() {
        let mut prompts = ConversationPrompts::default();
        assert!(prompts.is_empty());
        prompts.general.user_profile = "🛫".repeat(512);
        prompts.dcs.ai_persona = "한".repeat(682) + "ab";
        assert!(prompts.validate().is_ok());
        assert!(!prompts.is_empty());

        prompts.dcs.ai_persona.push('c');
        assert!(prompts.validate().is_err());
    }
}
