use serde::{Deserialize, Serialize};

pub const INTEGRATION_PATH: &str = "config/conversation-prompts.json";
const FIELD_BYTE_LIMIT: usize = 2048;

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ConversationPrompts {
    pub general: PromptPair,
    pub dcs: PromptPair,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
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
