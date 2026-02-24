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
        assert_eq!(p.allowed_templates, vec![UtteranceTemplate::RecipientMessage]);
        assert_eq!(p.recipient_prefix, PrefixRequirement::Required);
        assert_eq!(p.sender_prefix, SenderPrefixRule::Forbidden);
        assert!(p.allowed_recipient_roles.is_none());
    }

    #[test]
    fn jester_optional_recipient_no_sender() {
        let p = AddressingPolicy::default_for(RecipientClass::Jester);
        assert_eq!(
            p.allowed_templates,
            vec![UtteranceTemplate::RecipientMessage, UtteranceTemplate::Message]
        );
        assert_eq!(p.recipient_prefix, PrefixRequirement::OptionalWhenUnambiguous);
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
        assert!(p.allowed_templates.contains(&UtteranceTemplate::RecipientMessage));
        assert!(p.allowed_templates.contains(&UtteranceTemplate::RecipientSenderMessage));
        assert_eq!(p.recipient_prefix, PrefixRequirement::OptionalWhenUnambiguous);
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
        assert_eq!(p.recipient_prefix, PrefixRequirement::OptionalWhenUnambiguous);
    }

    #[test]
    fn jtac_stub_permissive() {
        let p = AddressingPolicy::default_for(RecipientClass::JTAC);
        assert_eq!(p.allowed_templates.len(), 3);
        assert_eq!(p.recipient_prefix, PrefixRequirement::OptionalWhenUnambiguous);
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
}
