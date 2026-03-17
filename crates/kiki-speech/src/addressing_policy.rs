//! Per-recipient-class addressing policy for speech grammar template selection.
//!
//! Controls which utterance shapes are valid for each [`RecipientClass`], whether
//! a recipient prefix is required/forbidden/optional, and whether a sender callsign
//! prefix is allowed.

use super::RecipientClass;

/// Which utterance templates are allowed for a recipient class.
#[derive(Debug, Clone)]
pub struct AddressingPolicy {
    /// Allowed utterance templates (ordered by preference).
    pub allowed_templates: Vec<UtteranceTemplate>,
    /// Recipient prefix requirement.
    pub recipient_prefix: PrefixRequirement,
    /// Sender prefix requirement.
    pub sender_prefix: SenderPrefixRule,
    /// Per-intent allowed recipient roles (ATC only, initially).
    /// When `None`, all role tokens for the class are accepted.
    pub allowed_recipient_roles: Option<Vec<String>>,
}

/// Shape of a recognised utterance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UtteranceTemplate {
    /// `<message>` — bare command with no addressing prefix.
    Message,
    /// `<recipient> <message>` — recipient-prefixed command.
    RecipientMessage,
    /// `<recipient> <sender> <message>` — full radio-style call.
    RecipientSenderMessage,
}

/// Whether a recipient token must appear before the command phrase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrefixRequirement {
    /// A recipient token MUST appear (e.g. "chief request ground power").
    Required,
    /// A recipient token MUST NOT appear (reserved for future use).
    Forbidden,
    /// A recipient token may be omitted when only one recipient is eligible.
    OptionalWhenUnambiguous,
}

/// Whether the sender's callsign may appear in the utterance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SenderPrefixRule {
    /// Sender callsign is allowed (e.g. "tower colt one one request taxi").
    Allowed,
    /// Sender callsign is forbidden (e.g. crew/jester never use sender prefix).
    Forbidden,
}

impl AddressingPolicy {
    /// Resolve which utterance templates are valid for a session given the
    /// number of recipients currently on frequency.
    ///
    /// Applies three contextual rules:
    /// - When `recipient_prefix == OptionalWhenUnambiguous` and multiple
    ///   recipients exist, bare [`UtteranceTemplate::Message`] is removed.
    /// - When `recipient_prefix == Required`, bare `Message` is always removed.
    /// - When `sender_prefix == Forbidden`, [`UtteranceTemplate::RecipientSenderMessage`]
    ///   is removed.
    ///
    /// May return an empty vec if all templates are filtered out.
    pub fn resolve_templates(&self, recipient_count: usize) -> Vec<UtteranceTemplate> {
        let mut templates = self.allowed_templates.clone();

        if self.recipient_prefix == PrefixRequirement::OptionalWhenUnambiguous
            && recipient_count > 1
        {
            templates.retain(|t| *t != UtteranceTemplate::Message);
        }

        if self.recipient_prefix == PrefixRequirement::Required {
            templates.retain(|t| *t != UtteranceTemplate::Message);
        }

        if self.sender_prefix == SenderPrefixRule::Forbidden {
            templates.retain(|t| *t != UtteranceTemplate::RecipientSenderMessage);
        }

        templates
    }

    /// Whether this policy requires an explicit recipient prefix for the
    /// given number of recipients on frequency.
    pub fn requires_explicit_recipient(&self, recipient_count: usize) -> bool {
        match self.recipient_prefix {
            PrefixRequirement::Required => true,
            PrefixRequirement::Forbidden => false,
            PrefixRequirement::OptionalWhenUnambiguous => recipient_count > 1,
        }
    }

    /// Filter sender tokens according to this policy's sender-prefix rule.
    ///
    /// Returns the full slice when sender prefixes are allowed, or an empty
    /// slice when forbidden.
    pub fn effective_sender_tokens<'a>(&self, sender_tokens: &'a [String]) -> &'a [String] {
        match self.sender_prefix {
            SenderPrefixRule::Allowed => sender_tokens,
            // Empty static slice — &'static [String] satisfies any 'a.
            SenderPrefixRule::Forbidden => &[],
        }
    }

    /// Return the default addressing policy for the given recipient class.
    pub fn default_for(class: RecipientClass) -> Self {
        match class {
            RecipientClass::GroundCrew => Self {
                allowed_templates: vec![UtteranceTemplate::RecipientMessage],
                recipient_prefix: PrefixRequirement::Required,
                sender_prefix: SenderPrefixRule::Forbidden,
                allowed_recipient_roles: None,
            },
            RecipientClass::Jester => Self {
                allowed_templates: vec![
                    UtteranceTemplate::RecipientMessage,
                    UtteranceTemplate::Message,
                ],
                recipient_prefix: PrefixRequirement::OptionalWhenUnambiguous,
                sender_prefix: SenderPrefixRule::Forbidden,
                allowed_recipient_roles: None,
            },
            RecipientClass::ATC => Self {
                allowed_templates: vec![UtteranceTemplate::RecipientSenderMessage],
                recipient_prefix: PrefixRequirement::Required,
                sender_prefix: SenderPrefixRule::Allowed,
                allowed_recipient_roles: None,
            },
            RecipientClass::Flight | RecipientClass::Tanker | RecipientClass::AWACS => Self {
                allowed_templates: vec![
                    UtteranceTemplate::RecipientSenderMessage,
                    UtteranceTemplate::RecipientMessage,
                    UtteranceTemplate::Message,
                ],
                recipient_prefix: PrefixRequirement::OptionalWhenUnambiguous,
                sender_prefix: SenderPrefixRule::Allowed,
                allowed_recipient_roles: None,
            },
            // Carrier and JTAC: stub policies (permissive defaults, refined later).
            RecipientClass::Carrier | RecipientClass::JTAC => Self {
                allowed_templates: vec![
                    UtteranceTemplate::RecipientSenderMessage,
                    UtteranceTemplate::RecipientMessage,
                    UtteranceTemplate::Message,
                ],
                recipient_prefix: PrefixRequirement::OptionalWhenUnambiguous,
                sender_prefix: SenderPrefixRule::Allowed,
                allowed_recipient_roles: None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ground_crew_requires_recipient_no_sender() {
        let p = AddressingPolicy::default_for(RecipientClass::GroundCrew);
        assert_eq!(
            p.allowed_templates,
            vec![UtteranceTemplate::RecipientMessage]
        );
        assert_eq!(p.recipient_prefix, PrefixRequirement::Required);
        assert_eq!(p.sender_prefix, SenderPrefixRule::Forbidden);
        assert!(p.allowed_recipient_roles.is_none());
    }

    #[test]
    fn jester_optional_recipient_no_sender() {
        let p = AddressingPolicy::default_for(RecipientClass::Jester);
        assert_eq!(
            p.allowed_templates,
            vec![
                UtteranceTemplate::RecipientMessage,
                UtteranceTemplate::Message
            ]
        );
        assert_eq!(
            p.recipient_prefix,
            PrefixRequirement::OptionalWhenUnambiguous
        );
        assert_eq!(p.sender_prefix, SenderPrefixRule::Forbidden);
    }

    #[test]
    fn atc_requires_recipient_allows_sender() {
        let p = AddressingPolicy::default_for(RecipientClass::ATC);
        assert_eq!(
            p.allowed_templates,
            vec![UtteranceTemplate::RecipientSenderMessage]
        );
        assert_eq!(p.recipient_prefix, PrefixRequirement::Required);
        assert_eq!(p.sender_prefix, SenderPrefixRule::Allowed);
    }

    #[test]
    fn flight_all_templates_optional_recipient() {
        let p = AddressingPolicy::default_for(RecipientClass::Flight);
        assert_eq!(p.allowed_templates.len(), 3);
        assert!(p.allowed_templates.contains(&UtteranceTemplate::Message));
        assert!(p
            .allowed_templates
            .contains(&UtteranceTemplate::RecipientMessage));
        assert!(p
            .allowed_templates
            .contains(&UtteranceTemplate::RecipientSenderMessage));
        assert_eq!(
            p.recipient_prefix,
            PrefixRequirement::OptionalWhenUnambiguous
        );
        assert_eq!(p.sender_prefix, SenderPrefixRule::Allowed);
    }

    #[test]
    fn tanker_same_as_flight() {
        let p = AddressingPolicy::default_for(RecipientClass::Tanker);
        assert_eq!(p.allowed_templates.len(), 3);
        assert_eq!(p.sender_prefix, SenderPrefixRule::Allowed);
    }

    #[test]
    fn awacs_same_as_flight() {
        let p = AddressingPolicy::default_for(RecipientClass::AWACS);
        assert_eq!(p.allowed_templates.len(), 3);
        assert_eq!(p.sender_prefix, SenderPrefixRule::Allowed);
    }

    #[test]
    fn carrier_stub_permissive() {
        let p = AddressingPolicy::default_for(RecipientClass::Carrier);
        assert_eq!(p.allowed_templates.len(), 3);
        assert_eq!(
            p.recipient_prefix,
            PrefixRequirement::OptionalWhenUnambiguous
        );
    }

    #[test]
    fn jtac_stub_permissive() {
        let p = AddressingPolicy::default_for(RecipientClass::JTAC);
        assert_eq!(p.allowed_templates.len(), 3);
        assert_eq!(
            p.recipient_prefix,
            PrefixRequirement::OptionalWhenUnambiguous
        );
    }

    #[test]
    fn all_classes_have_at_least_one_template() {
        let classes = [
            RecipientClass::ATC,
            RecipientClass::Carrier,
            RecipientClass::AWACS,
            RecipientClass::Tanker,
            RecipientClass::Flight,
            RecipientClass::GroundCrew,
            RecipientClass::Jester,
            RecipientClass::JTAC,
        ];
        for class in classes {
            let p = AddressingPolicy::default_for(class);
            assert!(
                !p.allowed_templates.is_empty(),
                "{:?} should have at least one allowed template",
                class
            );
        }
    }

    // --- resolve_templates tests ---

    #[test]
    fn resolve_templates_optional_single_recipient_keeps_bare_message() {
        let p = AddressingPolicy::default_for(RecipientClass::Flight);
        let templates = p.resolve_templates(1);
        assert!(templates.contains(&UtteranceTemplate::Message));
    }

    #[test]
    fn resolve_templates_optional_multi_recipient_removes_bare_message() {
        let p = AddressingPolicy::default_for(RecipientClass::Flight);
        let templates = p.resolve_templates(2);
        assert!(!templates.contains(&UtteranceTemplate::Message));
    }

    #[test]
    fn resolve_templates_required_always_removes_bare_message() {
        let p = AddressingPolicy::default_for(RecipientClass::GroundCrew);
        let templates = p.resolve_templates(1);
        assert!(!templates.contains(&UtteranceTemplate::Message));
    }

    #[test]
    fn resolve_templates_forbidden_sender_strips_recipient_sender_message() {
        let p = AddressingPolicy::default_for(RecipientClass::Jester);
        let templates = p.resolve_templates(1);
        assert!(!templates.contains(&UtteranceTemplate::RecipientSenderMessage));
    }

    #[test]
    fn resolve_templates_allowed_sender_keeps_recipient_sender_message() {
        // Flight has all 3 templates + Allowed sender — at multi-recipient count,
        // Message is stripped but RecipientSenderMessage is retained.
        let p = AddressingPolicy::default_for(RecipientClass::Flight);
        let templates = p.resolve_templates(2);
        assert!(templates.contains(&UtteranceTemplate::RecipientSenderMessage));
        assert!(!templates.contains(&UtteranceTemplate::Message));
        assert!(templates.contains(&UtteranceTemplate::RecipientMessage));
    }

    #[test]
    fn resolve_templates_forbidden_prefix_keeps_bare_message() {
        // Synthetic policy: Forbidden recipient prefix means no addressing required.
        // Bare Message should be retained; recipient-prefixed templates remain too
        // (Forbidden only means prefix is not required, not that it's stripped).
        let p = AddressingPolicy {
            allowed_templates: vec![
                UtteranceTemplate::Message,
                UtteranceTemplate::RecipientMessage,
            ],
            recipient_prefix: PrefixRequirement::Forbidden,
            sender_prefix: SenderPrefixRule::Forbidden,
            allowed_recipient_roles: None,
        };
        let templates = p.resolve_templates(3);
        assert!(templates.contains(&UtteranceTemplate::Message));
        assert!(templates.contains(&UtteranceTemplate::RecipientMessage));
    }

    #[test]
    fn resolve_templates_zero_recipients_keeps_bare_message() {
        // Edge case: empty frequency (recipient_count == 0). OptionalWhenUnambiguous
        // should keep bare Message since 0 > 1 is false.
        let p = AddressingPolicy::default_for(RecipientClass::Flight);
        let templates = p.resolve_templates(0);
        assert!(templates.contains(&UtteranceTemplate::Message));
    }

    // --- requires_explicit_recipient tests ---

    #[test]
    fn requires_explicit_required_class_always_true() {
        let p = AddressingPolicy::default_for(RecipientClass::GroundCrew);
        assert!(p.requires_explicit_recipient(1));
        assert!(p.requires_explicit_recipient(3));
    }

    #[test]
    fn requires_explicit_optional_single_false() {
        let p = AddressingPolicy::default_for(RecipientClass::Flight);
        assert!(!p.requires_explicit_recipient(1));
    }

    #[test]
    fn requires_explicit_optional_multi_true() {
        let p = AddressingPolicy::default_for(RecipientClass::Flight);
        assert!(p.requires_explicit_recipient(2));
    }

    // --- effective_sender_tokens tests ---

    #[test]
    fn effective_sender_allowed_returns_full_slice() {
        let p = AddressingPolicy::default_for(RecipientClass::Flight);
        let tokens = vec!["colt one one".to_string()];
        assert_eq!(p.effective_sender_tokens(&tokens).len(), 1);
    }

    #[test]
    fn effective_sender_forbidden_returns_empty() {
        let p = AddressingPolicy::default_for(RecipientClass::Jester);
        let tokens = vec!["colt one one".to_string()];
        assert!(p.effective_sender_tokens(&tokens).is_empty());
    }
}
