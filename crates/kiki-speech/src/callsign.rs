use std::collections::HashMap;

use kiki_core::world_model_types::RadioContext;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallsignParts {
    pub base_token: String,
    pub suffix: Option<String>,
}

/// Normalize a suffix string into digits-only form for comparison.
///
/// Examples:
/// - "2-1" -> "21"
/// - " 2 1 " -> "21"
/// - "21" -> "21"
pub fn normalize_suffix_digits(suffix: &str) -> String {
    suffix.chars().filter(|ch| ch.is_ascii_digit()).collect()
}

/// Returns true if two callsign strings refer to the same logical callsign.
///
/// This treats common DCS variants as equivalent, e.g.:
/// - "uzi21" == "uzi 21" == "uzi 2-1"
pub fn callsigns_equivalent(a: &str, b: &str) -> bool {
    let na = normalize_callsign(a);
    let nb = normalize_callsign(b);
    na.base_token == nb.base_token
        && na
            .suffix
            .as_deref()
            .map(normalize_suffix_digits)
            .unwrap_or_default()
            == nb
                .suffix
                .as_deref()
                .map(normalize_suffix_digits)
                .unwrap_or_default()
}

pub fn normalize_callsign(callsign: &str) -> CallsignParts {
    let mut base_tokens: Vec<String> = Vec::new();
    let mut suffix_segments: Vec<String> = Vec::new();

    for raw_token in sanitize_callsign_text(callsign).split_whitespace() {
        if let Some((prefix, digits)) = split_alpha_prefix_and_digits(raw_token) {
            if !prefix.is_empty() {
                base_tokens.push(prefix);
            }
            if !digits.is_empty() {
                suffix_segments.push(digits);
            }
            continue;
        }

        if raw_token.chars().all(|ch| ch.is_ascii_digit()) {
            suffix_segments.push(raw_token.to_string());
            continue;
        }

        if suffix_segments.is_empty() {
            base_tokens.push(raw_token.to_string());
        }
    }

    let suffix = canonicalize_suffix_digits(&suffix_segments);
    CallsignParts {
        base_token: base_tokens.join(" "),
        suffix,
    }
}

pub fn suffix_to_spoken_tokens(suffix: &str) -> Vec<String> {
    let mut spoken = Vec::new();
    for digit in suffix.chars().filter(|ch| ch.is_ascii_digit()) {
        if let Some(word) = digit_to_word(digit) {
            spoken.push(word.to_string());
        }
    }
    spoken
}

pub fn consume_spoken_suffix<'a>(
    text: &'a str,
    number_words: &[String],
) -> (Option<String>, &'a str) {
    let mut consumed_segments: Vec<String> = Vec::new();
    let mut remaining = text;
    let lexicon = build_number_lexicon(number_words);

    loop {
        let candidate = remaining.trim_start();
        let (next_word, rest) = candidate
            .split_once(char::is_whitespace)
            .unwrap_or((candidate, ""));
        if next_word.is_empty() {
            break;
        }

        if next_word.chars().all(|ch| ch.is_ascii_digit()) {
            consumed_segments.push(next_word.to_string());
        } else if let Some(digit) = lexicon.get(next_word) {
            consumed_segments.push(digit.to_string());
        } else {
            break;
        }

        remaining = rest.trim_start();
    }

    (canonicalize_suffix_digits(&consumed_segments), remaining)
}

fn sanitize_callsign_text(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch.is_whitespace() {
                ch
            } else {
                ' '
            }
        })
        .collect::<String>()
        .replace('-', " ")
}

fn split_alpha_prefix_and_digits(token: &str) -> Option<(String, String)> {
    let alpha_prefix: String = token
        .chars()
        .take_while(|ch| ch.is_ascii_alphabetic())
        .collect();
    if alpha_prefix.is_empty() {
        return None;
    }

    let digit_suffix: String = token
        .chars()
        .skip_while(|ch| ch.is_ascii_alphabetic())
        .filter(|ch| ch.is_ascii_digit())
        .collect();

    Some((alpha_prefix, digit_suffix))
}

fn canonicalize_suffix_digits(segments: &[String]) -> Option<String> {
    let concatenated: String = segments
        .iter()
        .flat_map(|segment| segment.chars().filter(|ch| ch.is_ascii_digit()))
        .collect();

    if concatenated.is_empty() {
        None
    } else {
        Some(concatenated)
    }
}

fn build_number_lexicon(number_words: &[String]) -> HashMap<&str, char> {
    let mut lexicon = HashMap::new();

    for word in number_words {
        if let Some(digit) = number_word_to_digit(word) {
            lexicon.insert(word.as_str(), digit);
        }
    }

    lexicon.insert("zero", '0');
    lexicon.insert("one", '1');
    lexicon.insert("two", '2');
    lexicon.insert("three", '3');
    lexicon.insert("tree", '3');
    lexicon.insert("four", '4');
    lexicon.insert("fore", '4');
    lexicon.insert("five", '5');
    lexicon.insert("fife", '5');
    lexicon.insert("six", '6');
    lexicon.insert("seven", '7');
    lexicon.insert("eight", '8');
    lexicon.insert("nine", '9');
    lexicon.insert("niner", '9');

    lexicon
}

fn number_word_to_digit(word: &str) -> Option<char> {
    match word {
        "zero" => Some('0'),
        "one" => Some('1'),
        "two" => Some('2'),
        "three" | "tree" => Some('3'),
        "four" | "fore" => Some('4'),
        "five" | "fife" => Some('5'),
        "six" => Some('6'),
        "seven" => Some('7'),
        "eight" => Some('8'),
        "nine" | "niner" => Some('9'),
        _ => None,
    }
}

fn digit_to_word(digit: char) -> Option<&'static str> {
    match digit {
        '0' => Some("zero"),
        '1' => Some("one"),
        '2' => Some("two"),
        '3' => Some("three"),
        '4' => Some("four"),
        '5' => Some("five"),
        '6' => Some("six"),
        '7' => Some("seven"),
        '8' => Some("eight"),
        '9' => Some("nine"),
        _ => None,
    }
}

pub struct RecipientResolution {
    pub callsign: Option<String>,
    pub is_ambiguous: bool,
}

pub fn resolve_exact_recipient_callsign(
    context: &RadioContext,
    recipient_token: Option<&str>,
    recipient_suffix: Option<&str>,
) -> RecipientResolution {
    let Some(token) = recipient_token else {
        return RecipientResolution {
            callsign: None,
            is_ambiguous: false,
        };
    };

    let token = token.trim().to_lowercase();
    if token.is_empty() {
        return RecipientResolution {
            callsign: None,
            is_ambiguous: false,
        };
    }

    let mut base_matches = Vec::new();
    let mut exact_suffix_matches = Vec::new();

    let requested_suffix_digits = recipient_suffix
        .map(normalize_suffix_digits)
        .filter(|digits| !digits.is_empty());

    for (callsign, _) in &context.recipients_on_frequency {
        let normalized = normalize_callsign(callsign);
        if normalized.base_token != token {
            continue;
        }

        base_matches.push(callsign.clone());

        if let Some(requested_digits) = requested_suffix_digits.as_deref() {
            let candidate_digits = normalized
                .suffix
                .as_deref()
                .map(normalize_suffix_digits)
                .unwrap_or_default();
            if candidate_digits == requested_digits {
                exact_suffix_matches.push(callsign.clone());
            }
        }
    }

    if recipient_suffix.is_some() {
        if exact_suffix_matches.len() == 1 {
            return RecipientResolution {
                callsign: exact_suffix_matches.into_iter().next(),
                is_ambiguous: false,
            };
        }
        return RecipientResolution {
            callsign: None,
            is_ambiguous: false,
        };
    }

    if base_matches.len() == 1 {
        RecipientResolution {
            callsign: base_matches.into_iter().next(),
            is_ambiguous: false,
        }
    } else {
        RecipientResolution {
            callsign: None,
            is_ambiguous: base_matches.len() > 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number_words() -> Vec<String> {
        [
            "zero", "one", "two", "tree", "fore", "fife", "six", "seven", "eight", "niner",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    #[test]
    fn normalize_arco_one_one() {
        let callsign = normalize_callsign("Arco 1-1");
        assert_eq!(callsign.base_token, "arco");
        assert_eq!(callsign.suffix.as_deref(), Some("11"));
    }

    #[test]
    fn normalize_colt_one() {
        let callsign = normalize_callsign("Colt 1");
        assert_eq!(callsign.base_token, "colt");
        assert_eq!(callsign.suffix.as_deref(), Some("1"));
    }

    #[test]
    fn normalize_combined_token() {
        let callsign = normalize_callsign("Uzi21");
        assert_eq!(callsign.base_token, "uzi");
        assert_eq!(callsign.suffix.as_deref(), Some("21"));
    }

    #[test]
    fn consume_spoken_suffix_accepts_icao_and_plain_words() {
        let (suffix, remaining) =
            consume_spoken_suffix("tree niner request refuel", &number_words());
        assert_eq!(suffix.as_deref(), Some("39"));
        assert_eq!(remaining, "request refuel");

        let (suffix_plain, remaining_plain) =
            consume_spoken_suffix("three nine request refuel", &number_words());
        assert_eq!(suffix_plain.as_deref(), Some("39"));
        assert_eq!(remaining_plain, "request refuel");
    }

    #[test]
    fn consume_spoken_suffix_skips_leading_whitespace_on_match() {
        let words = number_words();
        for (text, expected, tail) in [
            ("\u{a0}0", "0", ""),
            ("\u{a0}one", "1", ""),
            ("\u{a0}2 one  request refuel", "21", "request refuel"),
            ("\u{a0}one 2\u{a0}request refuel", "12", "request refuel"),
            ("  12 request  refuel", "12", "request  refuel"),
            ("  one request refuel", "1", "request refuel"),
        ] {
            let (suffix, remaining) = consume_spoken_suffix(text, &words);
            assert_eq!(suffix.as_deref(), Some(expected), "{text:?}");
            assert_eq!(remaining, tail, "{text:?}");
        }
    }

    #[test]
    fn consume_spoken_suffix_preserves_unmatched_input() {
        for text in ["\u{a0} request one", "  1a", " \u{a0}", ""] {
            assert_eq!(consume_spoken_suffix(text, &[]), (None, text));
        }
    }

    #[test]
    fn suffix_spoken_tokens_are_digit_by_digit() {
        assert_eq!(suffix_to_spoken_tokens("11"), vec!["one", "one"]);
        assert_eq!(suffix_to_spoken_tokens("1-1"), vec!["one", "one"]);
        assert_eq!(suffix_to_spoken_tokens("21"), vec!["two", "one"]);
    }

    #[test]
    fn callsign_variants_are_equivalent() {
        assert!(callsigns_equivalent("uzi21", "uzi 21"));
        assert!(callsigns_equivalent("uzi21", "uzi 2-1"));
        assert!(callsigns_equivalent("uzi 2-1", "uzi 21"));
    }

    mod proptest_cases {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #[test]
            fn proptest_normalize_callsign_never_panics(s in "\\PC{0,200}") {
                // normalize_callsign must never panic for any input.
                let parts = normalize_callsign(&s);
                // base_token must be a valid (possibly empty) string.
                let _ = parts.base_token.len();
            }

            #[test]
            fn proptest_consume_spoken_suffix_never_panics(text in "\\PC{0,200}") {
                let words = number_words();
                // Must never panic; result must be (Option<String>, &str).
                let (suffix, remaining) = consume_spoken_suffix(&text, &words);
                // remaining must be a suffix of text (or equal to it).
                assert!(
                    text.ends_with(remaining),
                    "remaining '{remaining}' is not a suffix of '{text}'"
                );
                let _ = suffix;
            }

            #[test]
            fn proptest_normalize_callsign_idempotent_base_token(s in "\\PC{0,200}") {
                // Normalizing the base_token of a normalized callsign should yield
                // the same base_token (idempotency of the base).
                let first = normalize_callsign(&s);
                let second = normalize_callsign(&first.base_token);
                assert_eq!(
                    first.base_token, second.base_token,
                    "base_token normalization must be idempotent"
                );
            }

            #[test]
            fn proptest_callsigns_equivalent_reflexive(s in "\\PC{0,200}") {
                // Any callsign must be equivalent to itself.
                assert!(
                    callsigns_equivalent(&s, &s),
                    "callsigns_equivalent must be reflexive for '{s}'"
                );
            }
        }
    }
}
