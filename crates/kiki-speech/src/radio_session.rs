use crate::addressing_policy::AddressingPolicy;
use crate::command_parser::CommandParserConfig;
use crate::grammar::{build_radio_session_grammar_phrases, GrammarManager};
use crate::prefix_resolver::{
    build_prefix_class_map, build_recipient_prefixes, build_sender_prefixes, dedupe_preserve_order,
    resolve_prefix_class, FlightAlias,
};
use crate::recipient_resolver::RecipientResolver;
use crate::RecipientClass;
use kiki_core::world_model_types::RadioContext;

pub struct RadioSessionStartConfig {
    pub fallback_class: RecipientClass,
    pub grammar_json: String,
    pub parser_config: CommandParserConfig,
    pub require_explicit_recipient: bool,
    pub grammar_phrases: Vec<String>,
}

pub fn build_radio_session_start_config(
    context: &RadioContext,
    grammar_manager: &GrammarManager,
    known_recipient_tokens: &[String],
    resolver: &RecipientResolver,
) -> Option<RadioSessionStartConfig> {
    context.frequency_mhz?;

    let candidate_classes = collect_candidate_classes(context);
    let fallback_class = context
        .recipient_class()
        .or_else(|| candidate_classes.first().copied())
        .unwrap_or(RecipientClass::ATC);

    let classes_to_resolve = if candidate_classes.is_empty() {
        vec![fallback_class]
    } else {
        candidate_classes
    };

    let mut prefix_class_map = build_prefix_class_map(&context.recipients_on_frequency);
    // The bare player alias can denote Flight while a numbered contact with
    // the same base belongs to another class.
    for (callsign, category) in &context.recipients_on_frequency {
        let Some(class) = RecipientClass::from_category(category) else {
            continue;
        };
        let parts = crate::callsign::normalize_callsign(callsign);
        if let Some(number) = parts.suffix.filter(|_| class != RecipientClass::GroundCrew) {
            let spoken = crate::callsign::suffix_to_spoken_tokens(&number).join(" ");
            prefix_class_map.insert(format!("{} {spoken}", parts.base_token), class);
        }
    }

    let (mut parser_recipient_tokens, mut grammar_recipient_prefixes) =
        build_recipient_prefixes(context, &classes_to_resolve, &prefix_class_map, resolver);

    let (parser_sender_tokens, grammar_sender_prefixes) = build_sender_prefixes(context);

    if context
        .recipients_on_frequency
        .iter()
        .any(|(_, category)| category.eq_ignore_ascii_case("Flight"))
    {
        prefix_class_map.insert("flight".into(), RecipientClass::Flight);
        parser_recipient_tokens.push("flight".into());
        grammar_recipient_prefixes.push("flight".into());
    }
    let flight_alias = FlightAlias::for_session(
        context.player_callsign.as_deref(),
        &context.recipients_on_frequency,
        resolver,
    );
    if let Some(alias) = &flight_alias {
        parser_recipient_tokens.push(alias.token.clone());
    }

    let mut known_recipients = parser_recipient_tokens;
    known_recipients.extend(known_recipient_tokens.iter().cloned());
    dedupe_preserve_order(&mut known_recipients);

    let parser_config = CommandParserConfig {
        known_recipients,
        player_callsign: context.player_callsign.clone(),
        session_contacts: context.recipients_on_frequency.clone(),
        known_senders: parser_sender_tokens,
        callsign_number_words: grammar_manager.tokens().number_words.clone(),
        vspx_mode: false,
        cue_words: grammar_manager.tokens().cue_words.clone(),
        slot_introducers: grammar_manager.tokens().slot_introducers.clone(),
    };

    let recipient_count = context.recipients_on_frequency.len();

    let all_grammar_phrases = build_class_grammar_phrases(
        &classes_to_resolve,
        &grammar_recipient_prefixes,
        &grammar_sender_prefixes,
        |token, class| resolve_prefix_class(token, &prefix_class_map, resolver) == Some(class),
        flight_alias.as_ref(),
        grammar_manager,
        recipient_count,
    );

    let require_explicit_recipient =
        build_require_explicit_recipient(&classes_to_resolve, recipient_count);

    let grammar_json = serde_json::to_string(&all_grammar_phrases)
        .expect("failed to serialize radio session grammar JSON");

    Some(RadioSessionStartConfig {
        fallback_class,
        grammar_json,
        parser_config,
        require_explicit_recipient,
        grammar_phrases: all_grammar_phrases,
    })
}

/// Build a [`RadioSessionStartConfig`] for the legacy per-class grammar path.
///
/// Used when the dynamic structured radio session cannot be built (e.g. no
/// frequency data from the world model). Falls back to the class-level
/// grammar from the [`GrammarManager`] with default parser config.
pub fn build_legacy_radio_session_start_config(
    class: RecipientClass,
    grammar_manager: &GrammarManager,
) -> RadioSessionStartConfig {
    let grammar_json = grammar_manager.get_grammar_json(class).to_string();
    RadioSessionStartConfig {
        fallback_class: class,
        grammar_json,
        grammar_phrases: vec![],
        parser_config: CommandParserConfig::default(),
        require_explicit_recipient: false,
    }
}

/// Build the combined grammar phrase list across all classes on the frequency.
///
/// Each class gets its own phrases × its own prefixes × its own addressing
/// policy.  This prevents cross-class combinations like "chief track while scan"
/// (GroundCrew prefix + Jester radar phrase).
fn build_class_grammar_phrases(
    classes_to_resolve: &[RecipientClass],
    grammar_recipient_prefixes: &[String],
    grammar_sender_prefixes: &[String],
    accepts_prefix: impl Fn(&str, RecipientClass) -> bool,
    flight_alias: Option<&FlightAlias>,
    grammar_manager: &GrammarManager,
    recipient_count: usize,
) -> Vec<String> {
    let mut all_phrases: Vec<String> = Vec::new();

    for class in classes_to_resolve {
        let class_phrases = parse_message_phrases(grammar_manager.get_grammar_json(*class));

        // Partition prefixes: only those whose base word resolves to this class.
        let mut class_prefixes: Vec<String> = grammar_recipient_prefixes
            .iter()
            .filter(|token| accepts_prefix(token, *class))
            .cloned()
            .collect();

        // Extend only the Flight grammar. Other classes retain the prefixes
        // selected from contacts and injected roles before alias expansion.
        if *class == RecipientClass::Flight {
            if let Some(alias) = flight_alias {
                class_prefixes.push(alias.token.clone());
            }
        }

        let policy = AddressingPolicy::default_for(*class);
        let templates = policy.resolve_templates(recipient_count);
        // One player's prefix list ends with the full spoken callsign.
        let sender_prefixes = if *class == RecipientClass::ATC {
            grammar_sender_prefixes
                .last()
                .map_or(&[][..], std::slice::from_ref)
        } else {
            grammar_sender_prefixes
        };
        let effective_sender = policy.effective_sender_tokens(sender_prefixes);

        all_phrases.extend(build_radio_session_grammar_phrases(
            &class_phrases,
            &class_prefixes,
            effective_sender,
            &templates,
        ));
    }
    dedupe_preserve_order(&mut all_phrases);

    // Ensure [unk] sentinel is always present.
    if !all_phrases.iter().any(|p| p == "[unk]") {
        all_phrases.push("[unk]".to_string());
    }

    all_phrases
}

/// Determine whether an explicit recipient prefix is required for this session.
///
/// Returns `true` if ANY class on the frequency demands explicit addressing.
fn build_require_explicit_recipient(
    classes_to_resolve: &[RecipientClass],
    recipient_count: usize,
) -> bool {
    classes_to_resolve.iter().any(|class| {
        AddressingPolicy::default_for(*class).requires_explicit_recipient(recipient_count)
    })
}

fn parse_message_phrases(grammar_json: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(grammar_json)
        .unwrap_or_default()
        .into_iter()
        .filter(|phrase| !phrase.trim().is_empty() && phrase != "[unk]")
        .collect()
}

fn collect_candidate_classes(context: &RadioContext) -> Vec<RecipientClass> {
    let mut classes: Vec<RecipientClass> = context
        .recipients_on_frequency
        .iter()
        .filter_map(|(_, category)| RecipientClass::from_category(category))
        .collect();
    dedupe_preserve_order(&mut classes);
    classes
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Arc;

    use super::*;
    use crate::grammar::GrammarManager;
    use crate::recipient_resolver::RecipientResolver;
    use kiki_core::intents::catalog::IntentCatalog;

    fn test_grammar_manager() -> GrammarManager {
        let catalog = Arc::new(
            IntentCatalog::load(&kiki_core::paths::resolve_intent_definitions_dir())
                .expect("intent catalog should load"),
        );
        GrammarManager::new(catalog)
    }

    fn test_resolver() -> RecipientResolver {
        RecipientResolver::load(&kiki_core::paths::resolve_intent_definitions_dir())
            .expect("recipient resolver should load")
    }

    fn parked_f14_atc_context() -> RadioContext {
        RadioContext {
            radio_index: 2,
            radio_name: Some("VHF/UHF ARC-182".into()),
            frequency_mhz: Some(125.0),
            player_callsign: Some("Enfield11".into()),
            recipient: Some("Khanskaya".into()),
            recipient_category: Some("ATC".into()),
            recipients_on_frequency: vec![("Khanskaya".into(), "ATC".into())],
            is_intercom: false,
        }
    }

    #[test]
    fn phrasebook_taxi_example_matches_generated_atc_grammar() {
        let gm = test_grammar_manager();
        let config =
            build_radio_session_start_config(&parked_f14_atc_context(), &gm, &[], &test_resolver())
                .unwrap();
        let includes = |text: &str| config.grammar_phrases.iter().any(|phrase| phrase == text);
        assert!(includes("ground enfield one one taxi for departure"));
        assert!(!includes("taxi for departure"));
        assert!(!includes("ground taxi for departure"));
        assert!(!includes(
            "ground enfield one one request taxi for departure"
        ));
    }

    #[test]
    fn atc_transcripts_require_the_current_players_complete_identity() {
        use crate::universal_resolver::{UniversalResolveResult, UniversalResolver};
        let catalog = Arc::new(IntentCatalog::load_default().unwrap());
        let gm = GrammarManager::new(catalog.clone());
        let resolver = UniversalResolver::new(test_resolver(), catalog);
        for (player, sender, valid) in [
            ("Enfield11", "enfield one one", true),
            ("Enfield11", "enfield", false),
            ("Enfield11", "enfield one two", false),
            ("Enfield11", "springfield one one", false),
            ("Enfield11", "", false),
            ("Enfield", "enfield", true),
            ("Enfield12", "enfield one one", false),
            ("Enfield12", "enfield one two", true),
        ] {
            let mut ctx = parked_f14_atc_context();
            ctx.player_callsign = Some(player.into());
            let config =
                build_radio_session_start_config(&ctx, &gm, &[], resolver.recipient_resolver())
                    .unwrap();
            let transcript = format!("ground {sender} taxi for departure").replace("  ", " ");
            assert_eq!(
                config.grammar_phrases.contains(&transcript),
                valid,
                "{player}: {transcript}"
            );
            let result = resolver.resolve(
                &transcript,
                config.fallback_class,
                Some(config.parser_config),
                &gm,
                config.require_explicit_recipient,
            );
            assert_eq!(
                matches!(result, UniversalResolveResult::Resolved { .. }),
                valid,
                "{player}: {transcript}"
            );
        }
    }

    #[test]
    fn radio_check_group_uses_the_release_player_and_roster() {
        use crate::universal_resolver::{UniversalResolveResult, UniversalResolver};
        let catalog = Arc::new(IntentCatalog::load_default().unwrap());
        let gm = GrammarManager::new(catalog.clone());
        let resolver = UniversalResolver::new(test_resolver(), catalog);
        let mut ctx = parked_f14_atc_context();
        ctx.player_callsign = Some("Blue-Fox11".into());
        ctx.recipient = Some("Enfield22".into());
        ctx.recipient_category = Some("Flight".into());
        ctx.recipients_on_frequency = vec![("Enfield22".into(), "Flight".into())];
        let config =
            build_radio_session_start_config(&ctx, &gm, &[], resolver.recipient_resolver())
                .unwrap();
        let words = "blue fox radio check";
        assert!(config.grammar_phrases.contains(&words.to_owned()));
        let UniversalResolveResult::Resolved {
            intent_id,
            resolved_class,
            command,
        } = resolver.resolve(
            words,
            config.fallback_class,
            Some(config.parser_config),
            &gm,
            true,
        )
        else {
            panic!("current group alias should resolve")
        };
        let recognition = crate::RecognitionResult::DispatchedStructured {
            intent_id,
            resolved_class,
            command: *command,
            session_id: None,
        };
        let dispatch = |ctx: &RadioContext| {
            crate::structured_payload::build_dispatch_payload(&recognition, ctx).unwrap()
        };
        let group = dispatch(&ctx);
        assert!(!group.skip_dispatch);
        let payload = group.payload.unwrap();
        assert_eq!(
            group.audience,
            Some(kiki_core::routing::CommAudience::OwnFlight)
        );
        assert!(payload.get("audience").is_none());
        assert!(payload.get("recipient").is_none());
        let member = ("Enfield22".to_owned(), "Flight".to_owned());
        let other = ("Enfield23".to_owned(), "Flight".to_owned());
        for roster in [
            vec![member.clone(), other.clone()],
            vec![other, member.clone()],
        ] {
            ctx.recipients_on_frequency = roster;
            let ordered = dispatch(&ctx);
            assert!(!ordered.skip_dispatch);
            assert_eq!(ordered.audience, group.audience);
            assert_eq!(ordered.payload.as_ref(), Some(&payload));
        }
        ctx.recipients_on_frequency = vec![member];
        ctx.recipients_on_frequency[0].1 = "Allies".into();
        assert!(dispatch(&ctx).skip_dispatch);
        ctx.recipients_on_frequency[0].1 = "Flight".into();
        ctx.player_callsign = Some("Blue11".into());
        ctx.recipients_on_frequency[0].0 = "Blue-Fox22".into();
        assert!(dispatch(&ctx).skip_dispatch);
        ctx.player_callsign = Some("Springfield11".into());
        assert!(dispatch(&ctx).skip_dispatch);
    }

    #[test]
    fn tanker_only_session_cannot_use_the_players_base_as_a_flight_alias() {
        use crate::universal_resolver::{UniversalResolveResult, UniversalResolver};
        let catalog = Arc::new(IntentCatalog::load_default().unwrap());
        let gm = GrammarManager::new(catalog.clone());
        let resolver = UniversalResolver::new(test_resolver(), catalog);
        let mut ctx = parked_f14_atc_context();
        ctx.player_callsign = Some("Arco11".into());
        ctx.recipient = Some("Arco21".into());
        ctx.recipient_category = Some("Tanker".into());
        ctx.recipients_on_frequency = vec![("Arco21".into(), "Tanker".into())];
        let static_tokens = resolver.recipient_resolver().all_tokens();
        let config = build_radio_session_start_config(
            &ctx,
            &gm,
            &static_tokens,
            resolver.recipient_resolver(),
        )
        .unwrap();
        let transcript = "arco radio check";
        assert!(!config.grammar_phrases.iter().any(|p| p == transcript));
        assert_eq!(
            resolver.resolve(
                transcript,
                config.fallback_class,
                Some(config.parser_config),
                &gm,
                true
            ),
            UniversalResolveResult::NoMatch
        );
    }

    #[test]
    fn dynamic_tanker_base_and_number_resolve_against_the_session_grammar() {
        use crate::universal_resolver::{UniversalResolveResult, UniversalResolver};

        let catalog = Arc::new(IntentCatalog::load_default().unwrap());
        let gm = GrammarManager::new(catalog.clone());
        let resolver = UniversalResolver::new(test_resolver(), catalog);
        let recipients = resolver.recipient_resolver();
        assert_eq!(recipients.resolve("kestrel"), None);
        let mut ctx = RadioContext {
            recipient: None,
            recipient_category: None,
            recipients_on_frequency: vec![
                ("Magic11".into(), "AWACS".into()),
                ("Kestrel21".into(), "Tanker".into()),
            ],
            ..parked_f14_atc_context()
        };
        let session = |ctx: &RadioContext| {
            build_radio_session_start_config(ctx, &gm, &recipients.all_tokens(), recipients)
                .unwrap()
        };
        let resolve = |config: &RadioSessionStartConfig, phrase: &str| {
            resolver.resolve(
                phrase,
                config.fallback_class,
                Some(config.parser_config.clone()),
                &gm,
                config.require_explicit_recipient,
            )
        };
        let config = session(&ctx);
        assert_eq!(config.fallback_class, RecipientClass::AWACS);
        for phrase in ["kestrel abort refuel", "kestrel two one abort refuel"] {
            assert!(
                config.grammar_phrases.iter().any(|p| p == phrase),
                "{phrase}"
            );
            let result = resolve(&config, phrase);
            assert!(
                matches!(
                    &result,
                    UniversalResolveResult::Resolved {
                        intent_id,
                        resolved_class: RecipientClass::Tanker,
                        ..
                    } if intent_id == "COMMS.TANKER_ABORT_REFUEL"
                ),
                "{phrase}: {result:?}"
            );
        }

        // A shared base needs a distinguishing number regardless of roster order.
        ctx.recipients_on_frequency[0].0 = "Kestrel11".into();
        for _ in 0..2 {
            let config = session(&ctx);
            assert_eq!(
                resolve(&config, "kestrel abort refuel"),
                UniversalResolveResult::NoMatch
            );
            assert!(matches!(
                resolve(&config, "kestrel two one abort refuel"),
                UniversalResolveResult::Resolved {
                    resolved_class: RecipientClass::Tanker,
                    ..
                }
            ));
            ctx.recipients_on_frequency.reverse();
        }
    }

    #[test]
    fn shared_tanker_and_player_callsign_routes_by_message() {
        use crate::universal_resolver::{UniversalResolveResult, UniversalResolver};
        let catalog = Arc::new(IntentCatalog::load_default().unwrap());
        let gm = GrammarManager::new(catalog.clone());
        let resolver = UniversalResolver::new(test_resolver(), catalog);
        let mut ctx = parked_f14_atc_context();
        ctx.player_callsign = Some("Arco11".into());
        ctx.recipient = Some("Arco21".into());
        ctx.recipient_category = Some("Tanker".into());
        ctx.recipients_on_frequency = vec![
            ("Arco21".into(), "Tanker".into()),
            ("Dodge12".into(), "Flight".into()),
        ];
        let config = build_radio_session_start_config(
            &ctx,
            &gm,
            &resolver.recipient_resolver().all_tokens(),
            resolver.recipient_resolver(),
        )
        .unwrap();
        for (phrase, class, group) in [
            ("arco abort refuel", RecipientClass::Tanker, false),
            ("arco radio check", RecipientClass::Flight, true),
            ("flight radio check", RecipientClass::Flight, true),
            ("dodge one two radio check", RecipientClass::Flight, false),
        ] {
            assert!(
                config.grammar_phrases.iter().any(|p| p == phrase),
                "{phrase}"
            );
            let UniversalResolveResult::Resolved {
                resolved_class,
                command,
                ..
            } = resolver.resolve(
                phrase,
                config.fallback_class,
                Some(config.parser_config.clone()),
                &gm,
                true,
            )
            else {
                panic!("unresolved {phrase}")
            };
            assert_eq!(resolved_class, class, "{phrase}");
            assert_eq!(
                command.audience,
                group.then_some(kiki_core::routing::CommAudience::OwnFlight)
            );
        }
    }

    #[test]
    fn awacs_alias_preserves_established_messages_and_numbered_contacts() {
        use crate::universal_resolver::{UniversalResolveResult, UniversalResolver};
        let catalog = Arc::new(IntentCatalog::load_default().unwrap());
        let gm = GrammarManager::new(catalog.clone());
        let resolver = UniversalResolver::new(test_resolver(), catalog);
        let mut context = parked_f14_atc_context();
        context.player_callsign = Some("Overlord11".into());
        context.recipient = Some("Overlord21".into());
        context.recipient_category = Some("AWACS".into());
        context.recipients_on_frequency = vec![("Overlord21".into(), "AWACS".into())];
        for has_member in [false, true] {
            if has_member {
                context
                    .recipients_on_frequency
                    .push(("Dodge12".into(), "Flight".into()));
            }
            let config = build_radio_session_start_config(
                &context,
                &gm,
                &resolver.recipient_resolver().all_tokens(),
                resolver.recipient_resolver(),
            )
            .unwrap();
            for (text, expected) in [
                (
                    "overlord request picture",
                    Some((RecipientClass::AWACS, "COMMS.AWACS_PICTURE", false)),
                ),
                (
                    "overlord two one request picture",
                    Some((RecipientClass::AWACS, "COMMS.AWACS_PICTURE", false)),
                ),
                (
                    "overlord radio check",
                    has_member.then_some((
                        RecipientClass::Flight,
                        "COMMS.FLIGHT_RADIO_CHECK",
                        true,
                    )),
                ),
                ("overlord missing phrase", None),
            ] {
                let result = resolver.resolve(
                    text,
                    config.fallback_class,
                    Some(config.parser_config.clone()),
                    &gm,
                    true,
                );
                assert_eq!(
                    config.grammar_phrases.iter().any(|p| p == text),
                    expected.is_some(),
                    "{text}"
                );
                match (result, expected) {
                    (
                        UniversalResolveResult::Resolved {
                            resolved_class,
                            intent_id,
                            command,
                        },
                        Some((class, id, group)),
                    ) => {
                        assert_eq!(resolved_class, class);
                        assert_eq!(intent_id, id);
                        assert_eq!(
                            command.audience,
                            group.then_some(kiki_core::routing::CommAudience::OwnFlight)
                        );
                    }
                    (UniversalResolveResult::NoMatch, None) => {}
                    other => panic!("unexpected result for {text}: {other:?}"),
                }
            }
        }
    }

    #[test]
    fn different_awacs_callsign_preserves_grammar_and_direct_transcript_behavior() {
        use crate::universal_resolver::{UniversalResolveResult, UniversalResolver};

        let catalog = Arc::new(IntentCatalog::load_default().unwrap());
        let gm = GrammarManager::new(catalog.clone());
        let resolver = UniversalResolver::new(test_resolver(), catalog);
        let mut context = parked_f14_atc_context();
        context.recipient = Some("Magic21".into());
        context.recipient_category = Some("AWACS".into());
        context.recipients_on_frequency = vec![
            ("Magic21".into(), "AWACS".into()),
            ("Dodge12".into(), "Flight".into()),
        ];
        let text = "overlord request picture";
        let mut baseline = None;
        for player in ["Colt11", "Overlord11"] {
            context.player_callsign = Some(player.into());
            let config = build_radio_session_start_config(
                &context,
                &gm,
                &resolver.recipient_resolver().all_tokens(),
                resolver.recipient_resolver(),
            )
            .unwrap();
            let listed = |text| config.grammar_phrases.iter().any(|p| p == text);
            assert!(listed("magic request picture"));
            assert!(!listed(text));
            assert_eq!(listed("overlord radio check"), player == "Overlord11");
            let direct = resolver.resolve(
                text,
                config.fallback_class,
                Some(config.parser_config),
                &gm,
                true,
            );
            assert!(
                matches!(&direct, UniversalResolveResult::Resolved { intent_id, resolved_class: RecipientClass::AWACS, command }
                if intent_id == "COMMS.AWACS_PICTURE" && command.audience.is_none())
            );
            assert_eq!(baseline.get_or_insert_with(|| direct.clone()), &direct);
        }
    }

    #[test]
    fn shared_phrase_prefers_the_established_class_and_preserves_arguments_and_ambiguity() {
        use crate::universal_resolver::{UniversalResolveResult, UniversalResolver};
        let dir = crate::test_helpers::unique_test_dir();
        std::fs::create_dir_all(&dir).unwrap();
        for class in ["AWACS", "Tanker", "Flight"] {
            let definition = serde_json::json!({
                "recipient_class": class,
                "intents": [{"id": format!("TEST.{class}"), "description": "Offline test",
                    "phrases": ["status check", "status check from station"]}]
            });
            std::fs::write(dir.join(format!("{class}.json")), definition.to_string()).unwrap();
        }
        let catalog = Arc::new(IntentCatalog::load(&dir).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
        let gm = GrammarManager::new(catalog.clone());
        let resolver = UniversalResolver::new(test_resolver(), catalog);
        let mut context = parked_f14_atc_context();
        context.recipient_category = Some("AWACS".into());
        context.recipient = Some("Overlord21".into());
        context.recipients_on_frequency = vec![
            ("Overlord21".into(), "AWACS".into()),
            ("Dodge12".into(), "Flight".into()),
        ];
        let resolve = |ctx: &RadioContext, text: &str, listed: bool| {
            let config = build_radio_session_start_config(
                ctx,
                &gm,
                &resolver.recipient_resolver().all_tokens(),
                resolver.recipient_resolver(),
            )
            .unwrap();
            assert_eq!(
                config.grammar_phrases.iter().any(|p| p == text),
                listed,
                "{text}"
            );
            resolver.resolve(
                text,
                config.fallback_class,
                Some(config.parser_config),
                &gm,
                true,
            )
        };
        let text = "overlord status check from station";
        let established = resolve(&context, text, true);
        context.player_callsign = Some("Overlord11".into());
        let overlapping = resolve(&context, text, true);
        assert_eq!(overlapping, established);
        let UniversalResolveResult::Resolved {
            intent_id,
            resolved_class,
            command,
        } = overlapping
        else {
            panic!("established message must resolve");
        };
        assert_eq!(intent_id, "TEST.AWACS");
        assert_eq!(resolved_class, RecipientClass::AWACS);
        assert!(command.audience.is_none());
        assert_eq!(command.appendices[0].value, "station");
        let unlisted = resolve(&context, "overlord status check from base", false);
        let UniversalResolveResult::Resolved {
            intent_id: stem_id,
            resolved_class: stem_class,
            command: stem_command,
        } = unlisted
        else {
            panic!("the catalog stem and its parsed appendix should resolve");
        };
        assert_eq!(stem_id, intent_id);
        assert_eq!(stem_class, resolved_class);
        assert!(stem_command.audience.is_none());
        assert_eq!(stem_command.command_phrase, "status check from base");
        assert_eq!(stem_command.appendices.len(), 1);
        assert_eq!(stem_command.appendices[0].introducer, "from");
        assert_eq!(stem_command.appendices[0].value, "base");
        assert_eq!(
            resolve(&context, "overlord status check unknown words", false),
            UniversalResolveResult::NoMatch
        );
        context
            .recipients_on_frequency
            .push(("Overlord31".into(), "Tanker".into()));
        assert_eq!(
            resolve(&context, text, true),
            UniversalResolveResult::NoMatch
        );
    }

    #[test]
    fn numbered_flight_radio_check_uses_the_contact_class_on_a_mixed_frequency() {
        use crate::universal_resolver::{UniversalResolveResult, UniversalResolver};
        let catalog = Arc::new(IntentCatalog::load_default().unwrap());
        let gm = GrammarManager::new(catalog.clone());
        let resolver = UniversalResolver::new(test_resolver(), catalog);
        let mut ctx = parked_f14_atc_context();
        ctx.recipients_on_frequency
            .push(("Enfield12".into(), "Flight".into()));
        let static_tokens = resolver.recipient_resolver().all_tokens();
        let config = build_radio_session_start_config(
            &ctx,
            &gm,
            &static_tokens,
            resolver.recipient_resolver(),
        )
        .unwrap();
        let transcript = "enfield one two radio check";
        assert!(config.grammar_phrases.iter().any(|p| p == transcript));
        assert_eq!(config.fallback_class, RecipientClass::ATC);
        let UniversalResolveResult::Resolved {
            intent_id,
            resolved_class,
            command,
        } = resolver.resolve(
            transcript,
            config.fallback_class,
            Some(config.parser_config),
            &gm,
            true,
        )
        else {
            panic!("the addressed Flight contact should resolve");
        };
        assert_eq!(resolved_class, RecipientClass::Flight);
        assert_eq!(command.audience, None);
        let recognition = crate::RecognitionResult::DispatchedStructured {
            intent_id,
            resolved_class,
            command: *command,
            session_id: None,
        };
        let dispatch = |ctx: &RadioContext| {
            crate::structured_payload::build_dispatch_payload(&recognition, ctx).unwrap()
        };
        let individual = dispatch(&ctx);
        assert!(!individual.skip_dispatch);
        assert_eq!(individual.audience, None);
        assert_eq!(individual.payload.unwrap()["recipient"], "Enfield12");
        ctx.recipients_on_frequency.pop();
        assert!(dispatch(&ctx).skip_dispatch);
    }

    #[test]
    fn flight_alias_matches_the_catalog_with_the_same_arguments() {
        use crate::universal_resolver::{UniversalResolveResult, UniversalResolver};
        let catalog = Arc::new(IntentCatalog::load_default().unwrap());
        let gm = GrammarManager::new(catalog.clone());
        let resolver = UniversalResolver::new(test_resolver(), catalog.clone());
        let mut context = parked_f14_atc_context();
        context.recipient = None;
        context.recipient_category = None;
        context.recipients_on_frequency = vec![
            ("Enfield12".into(), "Flight".into()),
            ("Enfield13".into(), "Flight".into()),
        ];
        let config =
            build_radio_session_start_config(&context, &gm, &[], resolver.recipient_resolver())
                .unwrap();
        let phrases: HashSet<_> = config.grammar_phrases.iter().collect();
        for entry in catalog.intents_for_class(RecipientClass::Flight) {
            let mut resolved_entry = false;
            for phrase in &entry.phrases {
                let resolve = |prefix| {
                    let text = format!("{prefix} {phrase}");
                    assert!(phrases.contains(&text), "missing {text}");
                    match resolver.resolve(
                        &text,
                        config.fallback_class,
                        Some(config.parser_config.clone()),
                        &gm,
                        config.require_explicit_recipient,
                    ) {
                        UniversalResolveResult::Resolved {
                            intent_id,
                            resolved_class,
                            command,
                        } => {
                            assert_eq!(command.recipient_token.as_deref(), Some(prefix));
                            assert_eq!(
                                command.audience,
                                Some(kiki_core::routing::CommAudience::OwnFlight)
                            );
                            Some((
                                intent_id,
                                resolved_class,
                                command.command_phrase,
                                command.cue,
                                command.appendices,
                            ))
                        }
                        _ => None,
                    }
                };
                let literal = resolve("flight");
                assert_eq!(literal, resolve("enfield"), "{}", entry.id);
                resolved_entry |= literal.is_some_and(|(id, ..)| id == entry.id);
            }
            assert!(resolved_entry, "literal Flight cannot resolve {}", entry.id);
        }
    }

    #[test]
    fn f14_atc_role_address_keeps_live_recipient_and_sender() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = parked_f14_atc_context();
        let config = build_radio_session_start_config(&context, &gm, &[], &resolver).unwrap();
        let phrase = "tower enfield one one request takeoff";
        assert!(config.grammar_phrases.iter().any(|p| p == phrase));
        assert!(config
            .grammar_phrases
            .iter()
            .any(|p| p == "khanskaya enfield one one request takeoff"));
        assert!(!config
            .grammar_phrases
            .iter()
            .any(|p| p == "request takeoff" || p == "tower request takeoff"));
        assert!(config.require_explicit_recipient);

        let catalog = Arc::new(
            IntentCatalog::load(&kiki_core::paths::resolve_intent_definitions_dir()).unwrap(),
        );
        let universal = crate::universal_resolver::UniversalResolver::new(resolver, catalog);
        let result = universal.resolve(
            phrase,
            config.fallback_class,
            Some(config.parser_config),
            &gm,
            config.require_explicit_recipient,
        );
        let crate::universal_resolver::UniversalResolveResult::Resolved {
            intent_id,
            resolved_class,
            command,
        } = result
        else {
            panic!("role-addressed request must resolve");
        };
        assert_eq!(intent_id, "COMMS.ATC_REQUEST_TAKEOFF");
        let recognition = crate::RecognitionResult::DispatchedStructured {
            intent_id,
            resolved_class,
            command: *command,
            session_id: Some("f14-role".into()),
        };
        let payload =
            crate::structured_payload::build_dispatch_payload(&recognition, &context).unwrap();
        assert!(!payload.skip_dispatch);
        let payload = payload.payload.unwrap();
        assert_eq!(payload["recipient"], "Khanskaya");
        assert_eq!(payload["recipient_class"], "ATC");
        assert_eq!(payload["sender_token"], "enfield");
        assert_eq!(payload["sender_suffix"], "11");

        // The release context can change after recognition starts. A generic
        // role must not retain the previously selected first recipient.
        let mut changed = context;
        changed
            .recipients_on_frequency
            .push(("Batumi".into(), "ATC".into()));
        let payload =
            crate::structured_payload::build_dispatch_payload(&recognition, &changed).unwrap();
        assert!(payload.skip_dispatch);

        changed.recipients_on_frequency.clear();
        assert!(
            crate::structured_payload::build_dispatch_payload(&recognition, &changed)
                .unwrap()
                .skip_dispatch
        );
        changed
            .recipients_on_frequency
            .push(("Stennis".into(), "Carrier".into()));
        assert!(
            crate::structured_payload::build_dispatch_payload(&recognition, &changed)
                .unwrap()
                .skip_dispatch
        );

        // A stale convenience field must not replace the actual unique ATC.
        changed.recipients_on_frequency = vec![("Batumi".into(), "ATC".into())];
        let dispatch =
            crate::structured_payload::build_dispatch_payload(&recognition, &changed).unwrap();
        assert!(!dispatch.skip_dispatch);
        assert_eq!(dispatch.payload.unwrap()["recipient"], "Batumi");
    }

    #[test]
    fn f14_atc_ambiguous_frequency_keeps_callsign_addressing() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let mut context = parked_f14_atc_context();
        context
            .recipients_on_frequency
            .push(("Batumi".into(), "ATC".into()));
        let config = build_radio_session_start_config(&context, &gm, &[], &resolver).unwrap();
        assert!(!config
            .grammar_phrases
            .iter()
            .any(|p| p.starts_with("tower ")));
        assert!(config
            .grammar_phrases
            .iter()
            .any(|p| p == "batumi enfield one one request takeoff"));
        assert!(config.require_explicit_recipient);
    }

    /// Simulate an ICS intercom session: freq=0.0, two recipients —
    /// Jester (AI RIO) and Ground Crew — as injected by the world model.
    fn ics_intercom_context() -> RadioContext {
        RadioContext {
            radio_index: 0,
            radio_name: None,
            frequency_mhz: Some(0.0),
            player_callsign: None,
            recipient: None,
            recipient_category: None,
            recipients_on_frequency: vec![
                ("Jester".to_string(), "Jester".to_string()),
                ("Ground Crew".to_string(), "Crew".to_string()),
            ],
            is_intercom: true,
        }
    }

    #[test]
    fn ics_launch_alias_is_in_grammar_and_resolves_to_ground_crew() {
        for (phrase, expected_intent) in [
            (
                "chief request carrier launch",
                "COMMS.CARRIER_REQUEST_LAUNCH",
            ),
            ("chief request launch", "COMMS.GROUND_CAT_LAUNCH"),
        ] {
            let gm = test_grammar_manager();
            let resolver = test_resolver();
            let config = build_radio_session_start_config(
                &ics_intercom_context(),
                &gm,
                &resolver.all_tokens(),
                &resolver,
            )
            .unwrap();
            assert!(
                config.grammar_phrases.iter().any(|p| p == phrase),
                "{phrase}"
            );
            let catalog = Arc::new(
                IntentCatalog::load(&kiki_core::paths::resolve_intent_definitions_dir()).unwrap(),
            );
            let universal = crate::universal_resolver::UniversalResolver::new(resolver, catalog);
            let result = universal.resolve(
                phrase,
                config.fallback_class,
                Some(config.parser_config),
                &gm,
                config.require_explicit_recipient,
            );
            let crate::universal_resolver::UniversalResolveResult::Resolved {
                intent_id,
                resolved_class,
                ..
            } = result
            else {
                panic!("ICS launch phrase must resolve: {phrase}: {result:?}");
            };
            assert_eq!(intent_id, expected_intent);
            assert_eq!(resolved_class, RecipientClass::GroundCrew);
        }
    }

    #[test]
    fn ics_grammar_includes_jester_and_ground_crew() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = ics_intercom_context();

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config for ICS intercom");

        // With 2 recipients and Jester first, fallback_class is Jester.
        assert_eq!(config.fallback_class, RecipientClass::Jester);

        // All non-[unk] phrases must start with an allowed prefix.
        // Jester phrases use "jester", GroundCrew phrases use "chief"/"sarge".
        let allowed_prefixes = ["jester ", "chief ", "sarge "];

        let mut has_jester = false;
        let mut has_chief = false;

        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" {
                continue;
            }
            assert!(
                allowed_prefixes.iter().any(|p| phrase.starts_with(p)),
                "ICS grammar phrase '{}' must start with 'jester', 'chief', or 'sarge'",
                phrase
            );
            if phrase.starts_with("jester ") {
                has_jester = true;
            }
            if phrase.starts_with("chief ") {
                has_chief = true;
            }
        }

        assert!(
            has_jester,
            "ICS grammar must include Jester-prefixed phrases"
        );
        assert!(
            has_chief,
            "ICS grammar must include GroundCrew-prefixed phrases"
        );

        // Verify correct prefix-phrase correlation: class-specific phrases must
        // only appear with their own class's prefix.
        let jester_only = [
            "track while scan",
            "tws",
            "phoenix",
            "sparrow",
            "break lock",
        ];
        let gc_only = [
            "place chock",
            "ground power on",
            "request rearming",
            "salute",
        ];

        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" {
                continue;
            }
            for marker in &jester_only {
                if phrase.ends_with(marker) {
                    assert!(
                        phrase.starts_with("jester "),
                        "Jester phrase '{}' must have 'jester' prefix, found: '{}'",
                        marker,
                        phrase
                    );
                }
            }
            for marker in &gc_only {
                if phrase.ends_with(marker) {
                    assert!(
                        phrase.starts_with("chief ") || phrase.starts_with("sarge "),
                        "GroundCrew phrase '{}' must have 'chief'/'sarge' prefix, found: '{}'",
                        marker,
                        phrase
                    );
                }
            }
        }
    }

    /// Normalize a phrase the same way the grammar builder does: lowercase,
    /// replace non-alphanumeric/non-whitespace with space, collapse whitespace.
    /// Needed because raw catalog phrases contain hyphens (e.g. "aim-54")
    /// which become spaces in the grammar output ("aim 54").
    fn normalize_phrase(s: &str) -> String {
        s.to_lowercase()
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch.is_whitespace() {
                    ch
                } else {
                    ' '
                }
            })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Verify zero cross-class contamination: every prefixed phrase body must
    /// belong to the class that owns the prefix token.
    #[test]
    fn ics_grammar_no_cross_class_combinations() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = ics_intercom_context();

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config");

        // Build per-class phrase sets, normalized the same way the grammar
        // builder normalizes (hyphens → spaces, etc.).
        let jester_phrases: HashSet<String> =
            parse_message_phrases(gm.get_grammar_json(RecipientClass::Jester))
                .into_iter()
                .map(|p| normalize_phrase(&p))
                .collect();
        let gc_phrases: HashSet<String> =
            parse_message_phrases(gm.get_grammar_json(RecipientClass::GroundCrew))
                .into_iter()
                .map(|p| normalize_phrase(&p))
                .collect();

        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" {
                continue;
            }
            if let Some(body) = phrase.strip_prefix("jester ") {
                assert!(
                    jester_phrases.contains(body),
                    "'jester {}' uses a non-Jester phrase body",
                    body
                );
            } else if let Some(body) = phrase.strip_prefix("chief ") {
                assert!(
                    gc_phrases.contains(body),
                    "'chief {}' uses a non-GroundCrew phrase body",
                    body
                );
            } else if let Some(body) = phrase.strip_prefix("sarge ") {
                assert!(
                    gc_phrases.contains(body),
                    "'sarge {}' uses a non-GroundCrew phrase body",
                    body
                );
            }
        }
    }

    /// Regression guard: ICS phrase count should be ~180 (not ~340 from
    /// cross-class Cartesian product).
    #[test]
    fn ics_grammar_phrase_count_within_expected_range() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = ics_intercom_context();

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config");

        assert!(
            config.grammar_phrases.len() < 250,
            "ICS grammar should have < 250 phrases (got {}), likely cross-class contamination",
            config.grammar_phrases.len()
        );
        assert!(
            config.grammar_phrases.len() > 50,
            "ICS grammar should have > 50 phrases (got {}), too few — missing a class?",
            config.grammar_phrases.len()
        );
    }

    #[test]
    fn ground_crew_grammar_no_bare_message_phrases() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = ics_intercom_context();

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config");

        // GroundCrew policy requires explicit recipient (no bare Message template).
        assert!(
            config.require_explicit_recipient,
            "GroundCrew should always require explicit recipient"
        );
    }

    #[test]
    fn ground_crew_grammar_no_sender_patterns() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let mut context = ics_intercom_context();
        context.player_callsign = Some("Colt 1-1".to_string());

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config");

        // GroundCrew policy forbids sender prefix — no "chief colt ..." patterns.
        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" {
                continue;
            }
            assert!(
                !phrase.contains("colt"),
                "GroundCrew grammar should not contain sender callsign, found: '{}'",
                phrase
            );
        }
    }

    /// Simulate a Tanker session: freq=242.000, one recipient "Arco1-1".
    /// Only "arco" (and suffix variant) should appear as prefixes — NOT
    /// "shell", "texaco", or "tanker" (other class-level tokens).
    #[test]
    fn tanker_grammar_only_uses_on_frequency_callsign() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = RadioContext {
            radio_index: 1,
            radio_name: None,
            frequency_mhz: Some(242.0),
            player_callsign: Some("Colt 1-1".to_string()),
            recipient: Some("Arco1-1".to_string()),
            recipient_category: Some("Tanker".to_string()),
            recipients_on_frequency: vec![("Arco1-1".to_string(), "Tanker".to_string())],
            is_intercom: false,
        };

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config for Tanker");

        assert_eq!(config.fallback_class, RecipientClass::Tanker);

        // Prefixed phrases should only use "arco" (the on-frequency callsign),
        // never "shell", "texaco", or generic "tanker".
        let forbidden = ["shell ", "texaco ", "tanker "];
        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" {
                continue;
            }
            for bad in &forbidden {
                assert!(
                    !phrase.starts_with(bad),
                    "Tanker grammar should not contain '{}' prefix (only Arco on freq), found: '{}'",
                    bad.trim(),
                    phrase
                );
            }
        }

        // At least some phrases should start with "arco".
        let has_arco = config
            .grammar_phrases
            .iter()
            .any(|p| p.starts_with("arco "));
        assert!(
            has_arco,
            "Tanker grammar should include 'arco' prefixed phrases"
        );
    }

    /// When multiple recipients are on a frequency, only those callsigns
    /// should appear as prefixes — not all class-level tokens.
    #[test]
    fn awacs_grammar_only_uses_on_frequency_callsigns() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = RadioContext {
            radio_index: 1,
            radio_name: None,
            frequency_mhz: Some(251.0),
            player_callsign: Some("Colt 1-1".to_string()),
            recipient: Some("Overlord".to_string()),
            recipient_category: Some("AWACS".to_string()),
            recipients_on_frequency: vec![("Overlord".to_string(), "AWACS".to_string())],
            is_intercom: false,
        };

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config for AWACS");

        assert_eq!(config.fallback_class, RecipientClass::AWACS);

        // Only "overlord" should be a prefix, not "magic", "wizard", etc.
        let forbidden = ["magic ", "wizard ", "focus ", "dark star "];
        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" {
                continue;
            }
            for bad in &forbidden {
                assert!(
                    !phrase.starts_with(bad),
                    "AWACS grammar should not contain '{}' prefix (only Overlord on freq), found: '{}'",
                    bad.trim(),
                    phrase
                );
            }
        }

        let has_overlord = config
            .grammar_phrases
            .iter()
            .any(|p| p.starts_with("overlord "));
        assert!(
            has_overlord,
            "AWACS grammar should include 'overlord' prefixed phrases"
        );
    }

    /// Flight wingman with dynamic callsign: "Dodge2-1" must survive as a
    /// prefix — not be replaced by generic "wingman"/"lead" role tokens.
    /// Two Flight recipients force explicit addressing so only prefixed phrases
    /// are generated, making it unambiguous that "wingman"/"lead" are not injected
    /// as prefix tokens.
    #[test]
    fn flight_dynamic_callsign_preserved_as_prefix() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = RadioContext {
            radio_index: 1,
            radio_name: None,
            frequency_mhz: Some(270.0),
            player_callsign: Some("Colt 1-1".to_string()),
            recipient: Some("Dodge2-1".to_string()),
            recipient_category: Some("Flight".to_string()),
            // Two recipients → OptionalWhenUnambiguous becomes Required → no bare phrases.
            // This ensures every phrase has an explicit prefix, so forbidden-word checks
            // are unambiguous: any "wingman "-prefixed phrase means injection happened.
            recipients_on_frequency: vec![
                ("Dodge2-1".to_string(), "Flight".to_string()),
                ("Viper1-1".to_string(), "Flight".to_string()),
            ],
            is_intercom: false,
        };

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config for Flight");

        assert_eq!(config.fallback_class, RecipientClass::Flight);

        // Dynamic callsign "dodge" must appear as a prefix.
        let has_dodge = config
            .grammar_phrases
            .iter()
            .any(|p| p.starts_with("dodge "));
        assert!(
            has_dodge,
            "Flight grammar must include dynamic callsign 'dodge' as prefix"
        );

        // Generic role tokens must NOT appear as prefixes (callsigns survived, no injection).
        // With 2 recipients all phrases are prefixed, so starts_with checks are unambiguous.
        let forbidden = ["wingman ", "lead ", "two ", "tree ", "fore ", "element "];
        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" {
                continue;
            }
            for bad in &forbidden {
                assert!(
                    !phrase.starts_with(bad),
                    "Flight grammar should use 'dodge'/'viper' not generic '{}', found: '{}'",
                    bad.trim(),
                    phrase
                );
            }
        }
    }

    /// JTAC with tactical callsign: "Axe" must survive as a prefix.
    /// Two JTAC recipients force explicit addressing so only prefixed phrases
    /// are generated, making forbidden-word checks unambiguous.
    #[test]
    fn jtac_tactical_callsign_preserved_as_prefix() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = RadioContext {
            radio_index: 1,
            radio_name: None,
            frequency_mhz: Some(119.0),
            player_callsign: Some("Colt 1-1".to_string()),
            recipient: Some("Axe".to_string()),
            recipient_category: Some("JTAC".to_string()),
            // Two recipients → OptionalWhenUnambiguous becomes Required → no bare phrases.
            recipients_on_frequency: vec![
                ("Axe".to_string(), "JTAC".to_string()),
                ("Spartan".to_string(), "JTAC".to_string()),
            ],
            is_intercom: false,
        };

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config for JTAC");

        assert_eq!(config.fallback_class, RecipientClass::JTAC);

        let has_axe = config.grammar_phrases.iter().any(|p| p.starts_with("axe "));
        assert!(
            has_axe,
            "JTAC grammar must include tactical callsign 'axe' as prefix"
        );

        // Generic role tokens must NOT appear as prefixes (callsigns survived, no injection).
        let forbidden = ["jtac ", "fac ", "forward "];
        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" {
                continue;
            }
            for bad in &forbidden {
                assert!(
                    !phrase.starts_with(bad),
                    "JTAC grammar should use 'axe'/'spartan' not generic '{}', found: '{}'",
                    bad.trim(),
                    phrase
                );
            }
        }
    }

    /// Two classes on the same radio frequency: Tanker (Arco1-1) + Flight
    /// (Dodge2-1).  Each callsign must appear as a prefix; no cross-class
    /// injection of generic role tokens.
    #[test]
    fn multi_class_radio_tanker_and_flight_no_cross_class() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = RadioContext {
            radio_index: 1,
            radio_name: None,
            frequency_mhz: Some(251.0),
            player_callsign: Some("Colt 1-1".to_string()),
            recipient: None,
            recipient_category: None,
            recipients_on_frequency: vec![
                ("Arco1-1".to_string(), "Tanker".to_string()),
                ("Dodge2-1".to_string(), "Flight".to_string()),
            ],
            is_intercom: false,
        };

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config");

        // Both callsign prefixes must be present.
        let has_arco = config
            .grammar_phrases
            .iter()
            .any(|p| p.starts_with("arco "));
        let has_dodge = config
            .grammar_phrases
            .iter()
            .any(|p| p.starts_with("dodge "));
        assert!(has_arco, "must have arco-prefixed phrases (Tanker)");
        assert!(has_dodge, "must have dodge-prefixed phrases (Flight)");

        // Generic role tokens for Tanker and Flight must not appear as prefixes
        // (callsigns survived, so injection should be skipped).
        // With 2 recipients, recipient_count > 1 removes bare Message phrases,
        // so any phrase starting with a forbidden word is definitely a bad injection.
        let forbidden = [
            "shell ", "texaco ", "tanker ", "wingman ", "lead ", "element ",
        ];
        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" {
                continue;
            }
            for bad in &forbidden {
                assert!(
                    !phrase.starts_with(bad),
                    "should use callsign prefixes not generic '{}', found: '{}'",
                    bad.trim(),
                    phrase
                );
            }
        }
    }

    /// ATC with multi-word callsign: "Batumi Tower" → "batumi tower" prefix.
    #[test]
    fn atc_multi_word_callsign_works_with_context_map() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = RadioContext {
            radio_index: 0,
            radio_name: None,
            frequency_mhz: Some(132.55),
            player_callsign: Some("Colt 1-1".to_string()),
            recipient: Some("Batumi Tower".to_string()),
            recipient_category: Some("ATC".to_string()),
            recipients_on_frequency: vec![("Batumi Tower".to_string(), "ATC".to_string())],
            is_intercom: false,
        };

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config for ATC");

        assert_eq!(config.fallback_class, RecipientClass::ATC);

        let has_batumi = config
            .grammar_phrases
            .iter()
            .any(|p| p.starts_with("batumi tower "));
        assert!(has_batumi, "ATC grammar must include 'batumi tower' prefix");
    }

    #[test]
    fn test_build_legacy_radio_session_start_config() {
        let gm = test_grammar_manager();
        let config = build_legacy_radio_session_start_config(RecipientClass::ATC, &gm);
        assert_eq!(config.fallback_class, RecipientClass::ATC);
        assert!(
            !config.grammar_json.is_empty(),
            "grammar JSON must be non-empty"
        );
        // Validate it's parseable JSON
        let parsed: Vec<String> =
            serde_json::from_str(&config.grammar_json).expect("grammar JSON must be valid");
        assert!(!parsed.is_empty(), "grammar must have phrases");
        assert!(!config.require_explicit_recipient);
        assert!(config.grammar_phrases.is_empty());
    }

    /// Verify "ground crew" callsign token never appears as a grammar prefix.
    #[test]
    fn ground_crew_callsign_never_used_as_prefix() {
        let gm = test_grammar_manager();
        let resolver = test_resolver();
        let context = ics_intercom_context();

        let config = build_radio_session_start_config(&context, &gm, &[], &resolver)
            .expect("should produce a config");

        for phrase in &config.grammar_phrases {
            if phrase == "[unk]" {
                continue;
            }
            assert!(
                !phrase.starts_with("ground crew ") && !phrase.starts_with("ground "),
                "GroundCrew callsign 'ground crew' must not be a prefix, found: '{}'",
                phrase
            );
        }
    }
}
