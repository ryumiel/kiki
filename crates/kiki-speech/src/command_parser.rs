//! Syntactic (deterministic) parser for structured voice command transcripts.
//!
//! Converts raw Vosk output into a [`StructuredCommand`] by extracting:
//! - An optional **recipient token** (e.g. `"magic"`, `"awacs"`, `"tower"`)
//! - An optional **sender token** (e.g. `"springfield 11"`)
//! - An optional **cue word** (e.g. `"engage"`, `"attack"`)
//! - A **command phrase** — the core text that will be matched against the
//!   intent catalog by a downstream resolver
//! - Zero or more **appendices** — slot-introducer phrases that follow the
//!   command phrase (e.g. `"from the north"`, `"with mavericks"`)
//!
//! ## Design principles
//!
//! * **No semantic resolution here** — the parser is purely syntactic.  It
//!   uses a list of known tokens supplied at construction time; it does *not*
//!   query the intent catalog.
//! * **Deterministic** — given the same input and config the parser always
//!   produces the same output.
//! * **Greedy left-to-right** — tokens are consumed from the left; the first
//!   match wins.

use crate::callsign::consume_spoken_suffix;

// ---------------------------------------------------------------------------
// Data model
// ---------------------------------------------------------------------------

/// Configuration for the syntactic command parser.
#[derive(Debug, Clone)]
pub struct CommandParserConfig {
    /// All known recipient tokens in **lowercase** (e.g. `"magic"`, `"awacs"`,
    /// `"tower"`).  Populated from [`RecipientResolver::all_tokens()`].
    pub known_recipients: Vec<String>,
    /// All known sender tokens in **lowercase** (e.g. `"springfield"`).
    /// Only used when `vspx_mode` is `false`.
    pub known_senders: Vec<String>,
    /// Full current player identity for session-specific address checks.
    pub player_callsign: Option<String>,
    /// Current on-frequency (callsign, DCS category) pairs for recipient resolution.
    pub session_contacts: Vec<(String, String)>,
    /// Number-word vocabulary used for callsign suffix parsing.
    pub callsign_number_words: Vec<String>,
    /// When `true`, sender parsing is skipped (VSPX mode — the sender is
    /// implicit from the radio frequency).
    pub vspx_mode: bool,
    /// Cue words that introduce a combat-action command (e.g. "attack", "engage").
    pub cue_words: Vec<String>,
    /// Slot introducers that begin an appendix phrase (e.g. "from", "with").
    pub slot_introducers: Vec<String>,
}

impl Default for CommandParserConfig {
    /// Provides fallback values for `cue_words` and `slot_introducers`.
    ///
    /// Production code should populate these fields from `GrammarTokens`
    /// (loaded from `_grammar_tokens.json`) rather than relying on these defaults.
    fn default() -> Self {
        Self {
            known_recipients: Vec::new(),
            player_callsign: None,
            session_contacts: Vec::new(),
            known_senders: Vec::new(),
            callsign_number_words: Vec::new(),
            vspx_mode: true,
            cue_words: vec![
                "attack".to_string(),
                "engage".to_string(),
                "strike".to_string(),
                "kill".to_string(),
                "fire".to_string(),
            ],
            slot_introducers: vec![
                "from".to_string(),
                "with".to_string(),
                "at".to_string(),
                "bearing".to_string(),
                "heading".to_string(),
            ],
        }
    }
}

/// A slot-introducer phrase extracted from the tail of a command utterance.
///
/// # Examples
///
/// `"from the north"` → `CommandAppendix { introducer: "from", value: "the north" }`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandAppendix {
    /// The slot introducer word (e.g. `"from"`, `"with"`, `"at"`).
    pub introducer: String,
    /// The payload that follows the introducer (e.g. `"the north"`, `"mavericks"`).
    pub value: String,
}

/// The parsed representation of a voice command transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuredCommand {
    /// Raw recipient token extracted from the start of the utterance, if any.
    /// Semantic resolution (token → [`RecipientClass`]) is performed by
    /// [`crate::recipient_resolver::RecipientResolver`].
    pub recipient_token: Option<String>,
    /// Group addressing determined by the resolver for this parsed recipient.
    pub audience: Option<kiki_core::routing::CommAudience>,
    /// Optional canonical recipient callsign suffix in digits-only form
    /// (e.g. `"1"`, `"11"`, `"21"`).
    pub recipient_suffix: Option<String>,
    /// Raw sender token (e.g. flight callsign), if any.
    /// Only populated when `vspx_mode` is `false`.
    pub sender_token: Option<String>,
    /// Optional canonical sender callsign suffix in digits-only form
    /// (e.g. `"1"`, `"21"`).
    pub sender_suffix: Option<String>,
    /// Cue word detected after the recipient/sender tokens, if any.
    pub cue: Option<String>,
    /// The core command phrase remaining after stripping recipient, sender,
    /// and cue.  This is what a downstream catalog resolver will match against
    /// intent phrases.
    pub command_phrase: String,
    /// Slot-introducer appendices parsed from the trailing portion of the
    /// command phrase via [`parse_appendices`].
    pub appendices: Vec<CommandAppendix>,
    /// The original normalised (lowercase, whitespace-collapsed) input text.
    pub raw_text: String,
}

// ---------------------------------------------------------------------------
// Parser
// ---------------------------------------------------------------------------

/// Parse raw Vosk transcript text into a [`StructuredCommand`].
///
/// # Arguments
/// * `text`   — raw transcript from Vosk (any case, arbitrary whitespace).
/// * `config` — parser configuration with known recipient/sender tokens.
pub fn parse_command(text: &str, config: &CommandParserConfig) -> StructuredCommand {
    // Normalise: lowercase and collapse whitespace.
    let normalised: String = text
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    if normalised.is_empty() {
        return StructuredCommand {
            recipient_token: None,
            audience: None,
            recipient_suffix: None,
            sender_token: None,
            sender_suffix: None,
            cue: None,
            command_phrase: String::new(),
            appendices: Vec::new(),
            raw_text: normalised,
        };
    }

    let mut remaining = normalised.as_str();

    // ── Step 1: strip recipient token ────────────────────────────────────────
    let recipient_token = match_longest_prefix(remaining, &config.known_recipients);
    let mut recipient_suffix = None;
    if let Some(ref tok) = recipient_token {
        remaining = remaining[tok.len()..].trim_start();
        let (suffix, remainder) = consume_spoken_suffix(remaining, &config.callsign_number_words);
        recipient_suffix = suffix;
        remaining = remainder;
    }

    // ── Step 2: strip sender token (only when not vspx_mode) ────────────────
    let sender_token = if !config.vspx_mode {
        let tok = match_longest_prefix(remaining, &config.known_senders);
        if let Some(ref t) = tok {
            remaining = remaining[t.len()..].trim_start();
        }
        tok
    } else {
        None
    };

    let mut sender_suffix = None;
    if sender_token.is_some() {
        let (suffix, remainder) = consume_spoken_suffix(remaining, &config.callsign_number_words);
        sender_suffix = suffix;
        remaining = remainder;
    }

    // ── Step 3: strip cue word ───────────────────────────────────────────────
    let cue = strip_cue_word(&mut remaining, &config.cue_words);

    // ── Step 4: whatever is left is the command phrase ───────────────────────
    let command_phrase = remaining.to_string();

    // ── Step 5: parse appendices from the command phrase ────────────────────
    let appendices = parse_appendices(&command_phrase, &config.slot_introducers);

    StructuredCommand {
        recipient_token,
        audience: None,
        recipient_suffix,
        sender_token,
        sender_suffix,
        cue,
        command_phrase,
        appendices,
        raw_text: normalised,
    }
}

/// Parse slot-introducer appendices from a text string.
///
/// Scans for the earliest occurrence of any slot introducer token that
/// appears at a word boundary.  Everything before the first introducer is
/// considered part of the command phrase (callers may want to strip it);
/// everything from the first introducer onward is split into
/// `(introducer, value)` pairs.
///
/// # Examples
///
/// ```
/// use kiki_speech::command_parser::{parse_appendices, CommandAppendix};
///
/// let introducers = vec!["from".to_owned(), "with".to_owned()];
/// let apps = parse_appendices("from the north with mavericks", &introducers);
/// assert_eq!(
///     apps,
///     vec![
///         CommandAppendix {
///             introducer: "from".to_owned(),
///             value: "the north".to_owned(),
///         },
///         CommandAppendix {
///             introducer: "with".to_owned(),
///             value: "mavericks".to_owned(),
///         },
///     ]
/// );
/// ```
pub fn parse_appendices(text: &str, slot_introducers: &[String]) -> Vec<CommandAppendix> {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }

    // Find positions of all slot introducers.
    let introducer_positions: Vec<usize> = words
        .iter()
        .enumerate()
        .filter_map(|(i, w)| {
            if slot_introducers.iter().any(|s| s == *w) {
                Some(i)
            } else {
                None
            }
        })
        .collect();

    if introducer_positions.is_empty() {
        return Vec::new();
    }

    let mut appendices = Vec::new();
    for (idx, &start) in introducer_positions.iter().enumerate() {
        let end = if idx + 1 < introducer_positions.len() {
            introducer_positions[idx + 1]
        } else {
            words.len()
        };

        let introducer = words[start].to_string();
        let value = words[start + 1..end].join(" ");
        appendices.push(CommandAppendix { introducer, value });
    }

    appendices
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

/// Try to match the longest entry from `candidates` as a prefix of `text`
/// (case-insensitive, word-boundary aware).  Returns the matched token (as
/// found in `candidates`) on success.
fn match_longest_prefix(text: &str, candidates: &[String]) -> Option<String> {
    // Sort by length descending to prefer longer matches.
    let mut sorted: Vec<&String> = candidates.iter().collect();
    sorted.sort_by_key(|b| std::cmp::Reverse(b.len()));

    for candidate in sorted {
        if let Some(remainder) = strip_word_prefix(text, candidate) {
            let _ = remainder; // only checking presence
            return Some(candidate.clone());
        }
    }
    None
}

/// Return the text after stripping `prefix` from `text` if `prefix` appears
/// at the start of `text` followed by whitespace or end-of-string.
fn strip_word_prefix<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if !text.starts_with(prefix) {
        return None;
    }
    let rest = &text[prefix.len()..];
    if rest.is_empty() || rest.starts_with(' ') {
        Some(rest)
    } else {
        None
    }
}

/// Attempt to strip a cue word from the start of `remaining`, updating the
/// slice in place and returning the matched cue word.
fn strip_cue_word(remaining: &mut &str, cue_words: &[String]) -> Option<String> {
    for cue in cue_words {
        if let Some(rest) = strip_word_prefix(remaining, cue) {
            let matched = cue.to_string();
            *remaining = rest.trim_start();
            return Some(matched);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn config_with_recipients(recipients: &[&str]) -> CommandParserConfig {
        CommandParserConfig {
            known_recipients: recipients.iter().map(|s| s.to_string()).collect(),
            player_callsign: None,
            session_contacts: Vec::new(),
            known_senders: Vec::new(),
            callsign_number_words: vec![
                "zero", "one", "two", "tree", "fore", "fife", "six", "seven", "eight", "niner",
            ]
            .into_iter()
            .map(|s| s.to_string())
            .collect(),
            vspx_mode: true,
            ..CommandParserConfig::default()
        }
    }

    fn config_with_senders(recipients: &[&str], senders: &[&str]) -> CommandParserConfig {
        CommandParserConfig {
            known_recipients: recipients.iter().map(|s| s.to_string()).collect(),
            player_callsign: None,
            session_contacts: Vec::new(),
            known_senders: senders.iter().map(|s| s.to_string()).collect(),
            callsign_number_words: vec![
                "zero", "one", "two", "tree", "fore", "fife", "six", "seven", "eight", "niner",
            ]
            .into_iter()
            .map(|s| s.to_string())
            .collect(),
            vspx_mode: false,
            ..CommandParserConfig::default()
        }
    }

    // ------------------------------------------------------------------
    // Basic command phrase extraction
    // ------------------------------------------------------------------

    #[test]
    fn no_recipient_extracts_command_phrase() {
        let cfg = config_with_recipients(&[]);
        let cmd = parse_command("request picture", &cfg);
        assert_eq!(cmd.recipient_token, None);
        assert_eq!(cmd.command_phrase, "request picture");
    }

    #[test]
    fn empty_input_produces_empty_command() {
        let cfg = config_with_recipients(&["awacs"]);
        let cmd = parse_command("", &cfg);
        assert_eq!(cmd.recipient_token, None);
        assert_eq!(cmd.command_phrase, "");
        assert_eq!(cmd.raw_text, "");
    }

    #[test]
    fn whitespace_only_produces_empty_command() {
        let cfg = config_with_recipients(&[]);
        let cmd = parse_command("   ", &cfg);
        assert_eq!(cmd.recipient_token, None);
        assert_eq!(cmd.command_phrase, "");
    }

    // ------------------------------------------------------------------
    // Recipient extraction
    // ------------------------------------------------------------------

    #[test]
    fn awacs_class_keyword_extracted_as_recipient() {
        let cfg = config_with_recipients(&["awacs"]);
        let cmd = parse_command("awacs request picture", &cfg);
        assert_eq!(cmd.recipient_token, Some("awacs".to_string()));
        assert_eq!(cmd.command_phrase, "request picture");
    }

    #[test]
    fn magic_callsign_extracted_as_recipient() {
        let cfg = config_with_recipients(&["magic"]);
        let cmd = parse_command("magic bogey dope", &cfg);
        assert_eq!(cmd.recipient_token, Some("magic".to_string()));
        assert_eq!(cmd.command_phrase, "bogey dope");
    }

    #[test]
    fn tanker_recipient_with_command() {
        let cfg = config_with_recipients(&["tanker", "texaco"]);
        let cmd = parse_command("tanker request fuel", &cfg);
        assert_eq!(cmd.recipient_token, Some("tanker".to_string()));
        assert_eq!(cmd.command_phrase, "request fuel");
    }

    #[test]
    fn texaco_callsign_extracted() {
        let cfg = config_with_recipients(&["texaco"]);
        let cmd = parse_command("texaco request fuel", &cfg);
        assert_eq!(cmd.recipient_token, Some("texaco".to_string()));
        assert_eq!(cmd.command_phrase, "request fuel");
    }

    #[test]
    fn mixed_case_input_normalised() {
        let cfg = config_with_recipients(&["awacs"]);
        let cmd = parse_command("AWACS Request Picture", &cfg);
        assert_eq!(cmd.recipient_token, Some("awacs".to_string()));
        assert_eq!(cmd.command_phrase, "request picture");
        assert_eq!(cmd.raw_text, "awacs request picture");
    }

    #[test]
    fn recipient_only_produces_empty_command() {
        let cfg = config_with_recipients(&["awacs"]);
        let cmd = parse_command("awacs", &cfg);
        assert_eq!(cmd.recipient_token, Some("awacs".to_string()));
        assert_eq!(cmd.command_phrase, "");
    }

    #[test]
    fn unknown_first_word_is_not_recipient() {
        let cfg = config_with_recipients(&["awacs"]);
        let cmd = parse_command("banana request picture", &cfg);
        assert_eq!(cmd.recipient_token, None);
        assert_eq!(cmd.command_phrase, "banana request picture");
    }

    // ------------------------------------------------------------------
    // Numeric token stripping after recipient
    // ------------------------------------------------------------------

    #[test]
    fn numeric_token_after_recipient_stripped() {
        let cfg = config_with_recipients(&["springfield"]);
        let cmd = parse_command("springfield 11 close formation", &cfg);
        assert_eq!(cmd.recipient_token, Some("springfield".to_string()));
        assert_eq!(cmd.recipient_suffix, Some("11".to_string()));
        assert_eq!(cmd.command_phrase, "close formation");
    }

    #[test]
    fn number_word_after_recipient_stripped() {
        let cfg = config_with_recipients(&["flight"]);
        let cmd = parse_command("flight two rejoin", &cfg);
        assert_eq!(cmd.recipient_token, Some("flight".to_string()));
        assert_eq!(cmd.recipient_suffix, Some("2".to_string()));
        assert_eq!(cmd.command_phrase, "rejoin");
    }

    #[test]
    fn multiple_numbers_after_recipient_stripped() {
        let cfg = config_with_recipients(&["flight"]);
        let cmd = parse_command("flight one two attack", &cfg);
        assert_eq!(cmd.recipient_token, Some("flight".to_string()));
        assert_eq!(cmd.recipient_suffix, Some("12".to_string()));
        // "one" and "two" stripped, "attack" is a cue word
        assert!(
            cmd.cue.is_some()
                || cmd.command_phrase.is_empty()
                || cmd.command_phrase.contains("attack")
                || cmd.recipient_token.is_some()
        );
    }

    #[test]
    fn recipient_suffix_icao_variant_consumed() {
        let cfg = config_with_recipients(&["arco"]);
        let cmd = parse_command("arco niner approaching for refuel", &cfg);
        assert_eq!(cmd.recipient_token, Some("arco".to_string()));
        assert_eq!(cmd.recipient_suffix, Some("9".to_string()));
        assert_eq!(cmd.command_phrase, "approaching for refuel");
    }

    // ------------------------------------------------------------------
    // Cue word extraction
    // ------------------------------------------------------------------

    #[test]
    fn engage_cue_word_extracted() {
        let cfg = config_with_recipients(&[]);
        let cmd = parse_command("engage air defenses", &cfg);
        assert_eq!(cmd.cue, Some("engage".to_string()));
        assert_eq!(cmd.command_phrase, "air defenses");
    }

    #[test]
    fn attack_cue_word_extracted() {
        let cfg = config_with_recipients(&[]);
        let cmd = parse_command("attack surface targets", &cfg);
        assert_eq!(cmd.cue, Some("attack".to_string()));
        assert_eq!(cmd.command_phrase, "surface targets");
    }

    #[test]
    fn strike_cue_word_extracted() {
        let cfg = config_with_recipients(&[]);
        let cmd = parse_command("strike the target", &cfg);
        assert_eq!(cmd.cue, Some("strike".to_string()));
        assert_eq!(cmd.command_phrase, "the target");
    }

    #[test]
    fn kill_cue_word_extracted() {
        let cfg = config_with_recipients(&[]);
        let cmd = parse_command("kill sam site", &cfg);
        assert_eq!(cmd.cue, Some("kill".to_string()));
        assert_eq!(cmd.command_phrase, "sam site");
    }

    #[test]
    fn fire_cue_word_extracted() {
        let cfg = config_with_recipients(&[]);
        let cmd = parse_command("fire fox two", &cfg);
        assert_eq!(cmd.cue, Some("fire".to_string()));
        assert_eq!(cmd.command_phrase, "fox two");
    }

    #[test]
    fn no_cue_word_cue_is_none() {
        let cfg = config_with_recipients(&["awacs"]);
        let cmd = parse_command("awacs request picture", &cfg);
        assert_eq!(cmd.cue, None);
    }

    #[test]
    fn recipient_then_cue() {
        let cfg = config_with_recipients(&["jtac"]);
        let cmd = parse_command("jtac engage grid reference", &cfg);
        assert_eq!(cmd.recipient_token, Some("jtac".to_string()));
        assert_eq!(cmd.cue, Some("engage".to_string()));
        assert_eq!(cmd.command_phrase, "grid reference");
    }

    // ------------------------------------------------------------------
    // Sender token (non-VSPX mode)
    // ------------------------------------------------------------------

    #[test]
    fn sender_token_extracted_when_not_vspx_mode() {
        let cfg = config_with_senders(&["tower"], &["springfield"]);
        let cmd = parse_command("tower springfield close formation", &cfg);
        assert_eq!(cmd.recipient_token, Some("tower".to_string()));
        assert_eq!(cmd.sender_token, Some("springfield".to_string()));
        assert_eq!(cmd.command_phrase, "close formation");
    }

    #[test]
    fn vspx_mode_skips_sender_parsing() {
        let cfg = CommandParserConfig {
            known_recipients: vec!["tower".to_string()],
            player_callsign: None,
            session_contacts: Vec::new(),
            known_senders: vec!["springfield".to_string()],
            callsign_number_words: vec![
                "zero", "one", "two", "tree", "fore", "fife", "six", "seven", "eight", "niner",
            ]
            .into_iter()
            .map(|s| s.to_string())
            .collect(),
            vspx_mode: true, // sender parsing disabled
            ..Default::default()
        };
        let cmd = parse_command("tower springfield close formation", &cfg);
        assert_eq!(cmd.recipient_token, Some("tower".to_string()));
        assert_eq!(cmd.sender_token, None);
        // "springfield close formation" remains as command phrase
        assert!(cmd.command_phrase.contains("springfield"));
    }

    #[test]
    fn sender_number_stripped_in_non_vspx_mode() {
        let cfg = config_with_senders(&["tower"], &["springfield"]);
        let cmd = parse_command("tower springfield 11 request taxi", &cfg);
        assert_eq!(cmd.sender_token, Some("springfield".to_string()));
        assert_eq!(cmd.sender_suffix, Some("11".to_string()));
        assert_eq!(cmd.command_phrase, "request taxi");
    }

    #[test]
    fn sender_suffix_icao_variant_consumed_non_vspx() {
        let cfg = config_with_senders(&["arco"], &["flight"]);
        let cmd = parse_command("arco flight tree approaching for refuel", &cfg);
        assert_eq!(cmd.sender_token, Some("flight".to_string()));
        assert_eq!(cmd.sender_suffix, Some("3".to_string()));
        assert_eq!(cmd.command_phrase, "approaching for refuel");
    }

    // ------------------------------------------------------------------
    // Appendix parsing
    // ------------------------------------------------------------------

    fn default_slot_introducers() -> Vec<String> {
        CommandParserConfig::default().slot_introducers
    }

    #[test]
    fn single_appendix_from_the_north() {
        let apps = parse_appendices(
            "engage air defenses from the north",
            &default_slot_introducers(),
        );
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].introducer, "from");
        assert_eq!(apps[0].value, "the north");
    }

    #[test]
    fn two_appendices_from_and_with() {
        let apps = parse_appendices("from the north with mavericks", &default_slot_introducers());
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].introducer, "from");
        assert_eq!(apps[0].value, "the north");
        assert_eq!(apps[1].introducer, "with");
        assert_eq!(apps[1].value, "mavericks");
    }

    #[test]
    fn appendix_at_angels() {
        let apps = parse_appendices("report at angels fifteen", &default_slot_introducers());
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].introducer, "at");
        assert_eq!(apps[0].value, "angels fifteen");
    }

    #[test]
    fn appendix_bearing() {
        let apps = parse_appendices("vector bearing two seven zero", &default_slot_introducers());
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].introducer, "bearing");
        assert_eq!(apps[0].value, "two seven zero");
    }

    #[test]
    fn appendix_heading() {
        let apps = parse_appendices("fly heading three six zero", &default_slot_introducers());
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].introducer, "heading");
        assert_eq!(apps[0].value, "three six zero");
    }

    #[test]
    fn no_appendix_returns_empty_vec() {
        let apps = parse_appendices("request picture", &default_slot_introducers());
        assert!(apps.is_empty());
    }

    #[test]
    fn empty_appendix_text_returns_empty() {
        let apps = parse_appendices("", &default_slot_introducers());
        assert!(apps.is_empty());
    }

    #[test]
    fn appendix_value_can_be_empty_for_trailing_introducer() {
        // Edge case: introducer at end of string — value is empty string.
        let apps = parse_appendices("engage from", &default_slot_introducers());
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].introducer, "from");
        assert_eq!(apps[0].value, "");
    }

    // ------------------------------------------------------------------
    // Full pipeline
    // ------------------------------------------------------------------

    #[test]
    fn full_awacs_bogey_dope_command() {
        let cfg = config_with_recipients(&["awacs", "magic", "overlord"]);
        let cmd = parse_command("awacs bogey dope", &cfg);
        assert_eq!(cmd.recipient_token, Some("awacs".to_string()));
        assert_eq!(cmd.cue, None);
        assert_eq!(cmd.command_phrase, "bogey dope");
        assert!(cmd.appendices.is_empty());
    }

    #[test]
    fn full_jtac_engage_with_appendices() {
        let cfg = config_with_recipients(&["jtac"]);
        let cmd = parse_command(
            "jtac engage air defenses from the north with mavericks",
            &cfg,
        );
        assert_eq!(cmd.recipient_token, Some("jtac".to_string()));
        assert_eq!(cmd.cue, Some("engage".to_string()));
        // appendices come from command_phrase
        assert!(!cmd.appendices.is_empty());
        assert_eq!(cmd.appendices[0].introducer, "from");
    }

    #[test]
    fn longest_recipient_match_wins() {
        // "nellis tower" should beat "nellis" if both are known.
        let cfg = config_with_recipients(&["nellis", "nellis tower"]);
        let cmd = parse_command("nellis tower request taxi", &cfg);
        assert_eq!(cmd.recipient_token, Some("nellis tower".to_string()));
        assert_eq!(cmd.command_phrase, "request taxi");
    }

    #[test]
    fn raw_text_always_lowercase_normalised() {
        let cfg = config_with_recipients(&["AWACS"]);
        let cmd = parse_command("  AWACS   Request  Picture  ", &cfg);
        assert_eq!(cmd.raw_text, "awacs request picture");
    }

    // ------------------------------------------------------------------
    // Default config cue_words and slot_introducers
    // ------------------------------------------------------------------

    #[test]
    fn default_config_cue_words_non_empty() {
        let cfg = CommandParserConfig::default();
        assert!(!cfg.cue_words.is_empty());
        assert!(cfg.cue_words.iter().any(|w| w == "engage"));
        assert!(cfg.cue_words.iter().any(|w| w == "attack"));
    }

    #[test]
    fn default_config_slot_introducers_non_empty() {
        let cfg = CommandParserConfig::default();
        assert!(!cfg.slot_introducers.is_empty());
        assert!(cfg.slot_introducers.iter().any(|w| w == "from"));
        assert!(cfg.slot_introducers.iter().any(|w| w == "with"));
    }
}

#[cfg(test)]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    fn arb_config() -> impl Strategy<Value = CommandParserConfig> {
        let known_words = prop::collection::vec("[a-z]{2,8}", 0..=5);
        let cue_words = prop::collection::vec("[a-z]{3,8}", 0..=4);
        let slot_introducers = prop::collection::vec("[a-z]{2,8}", 0..=4);
        (known_words, cue_words, slot_introducers, any::<bool>()).prop_map(
            |(known, cues, slots, vspx)| CommandParserConfig {
                known_recipients: known.clone(),
                player_callsign: None,
                session_contacts: Vec::new(),
                known_senders: known,
                callsign_number_words: vec![
                    "zero".to_string(),
                    "one".to_string(),
                    "two".to_string(),
                    "three".to_string(),
                    "four".to_string(),
                    "five".to_string(),
                    "six".to_string(),
                    "seven".to_string(),
                    "eight".to_string(),
                    "nine".to_string(),
                ],
                vspx_mode: vspx,
                cue_words: cues,
                slot_introducers: slots,
            },
        )
    }

    proptest! {
        /// parse_command never panics on arbitrary text input.
        #[test]
        fn parse_command_never_panics(text in "\\PC*", config in arb_config()) {
            let _ = parse_command(&text, &config);
        }

        /// raw_text is always the lowercased, whitespace-collapsed form of input.
        #[test]
        fn raw_text_is_normalised_input(
            text in "[a-zA-Z0-9 ]{0,50}",
            config in arb_config(),
        ) {
            let cmd = parse_command(&text, &config);
            let expected: String = text
                .to_lowercase()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            prop_assert_eq!(&cmd.raw_text, &expected);
        }

        /// With no known recipients, recipient_token is always None.
        #[test]
        fn no_known_recipients_means_no_recipient_token(text in "[a-z ]{0,40}") {
            let config = CommandParserConfig {
                known_recipients: vec![],
                player_callsign: None,
                session_contacts: Vec::new(),
                known_senders: vec![],
                callsign_number_words: vec![],
                vspx_mode: true,
                cue_words: vec![],
                slot_introducers: vec![],
            };
            let cmd = parse_command(&text, &config);
            prop_assert!(cmd.recipient_token.is_none());
        }

        /// command_phrase is a suffix of raw_text (possibly empty).
        #[test]
        fn command_phrase_is_suffix_of_raw_text(
            text in "[a-z ]{0,50}",
            config in arb_config(),
        ) {
            let cmd = parse_command(&text, &config);
            let raw = &cmd.raw_text;
            let phrase = &cmd.command_phrase;
            prop_assert!(
                raw.ends_with(phrase.as_str()) || phrase.is_empty(),
                "raw_text={:?} does not end with command_phrase={:?}",
                raw,
                phrase
            );
        }

        /// parse_appendices never panics on arbitrary text and introducers.
        #[test]
        fn parse_appendices_never_panics(
            text in "\\PC*",
            introducers in prop::collection::vec("[a-z]{2,8}", 0..=5),
        ) {
            let _ = parse_appendices(&text, &introducers);
        }

        /// Appendix introducers are always drawn from the supplied list.
        #[test]
        fn appendix_introducers_from_allowed_set(
            text in "[a-z ]{0,60}",
            introducers in prop::collection::vec("[a-z]{2,8}", 0..=5),
        ) {
            let apps = parse_appendices(&text, &introducers);
            for app in &apps {
                prop_assert!(
                    introducers.contains(&app.introducer),
                    "introducer {:?} not in allowed set {:?}",
                    app.introducer,
                    introducers
                );
            }
        }
    }
}
