# Radio Session Grammar

## Purpose

This document owns the implemented dynamic-radio grammar behavior for local
speech recognition: per-session grammar composition, recipient prefix handling,
numbered callsign normalization, and ambiguity-safe payload assembly.

The system overview remains in [architecture.md](architecture.md). This file is
the narrower owner for the details that used to live in the retired
`.context/` bucket.

## Live Session Flow

For radio PTT sessions, `SpeechHandle` builds a structured session config with
`radio_session::build_radio_session_start_config()` and starts recognition
through the structured session path in the orchestrator.

The live session grammar selects from these forms according to each recipient
class's `AddressingPolicy`:

- `<message>`
- `<recipient> <message>`
- `<recipient> <sender> <message>`
- `[unk]`

Message phrases come from the active recipient class grammar. Recipient and
sender prefixes are derived from live radio context rather than a static global
vocabulary.

ATC uses `<recipient> <sender> <message>`. A session with a known player
callsign requires that entire callsign during recognition and resolution.
For Enfield 11, say “Ground, Enfield One One, taxi for departure.” A player
whose callsign is simply Enfield can use “Ground, Enfield, taxi for departure.”

For a single ATC recipient such as Khanskaya, the grammar also accepts existing
ATC role tokens: "Tower, Enfield one one, request takeoff" addresses Khanskaya.
This supports airfield names missing from Vosk's vocabulary while retaining the
live callsign forms. Bare "request takeoff" is not an ATC session phrase.

## Prefix Sources

### Context-derived prefixes

The radio session builder constructs a prefix-to-class map from the current
`recipients_on_frequency` set.

Rules:

- normalized callsign base tokens map to their recipient class
- multi-word callsigns also insert a first-token shortcut when that shortcut is
  a natural spoken prefix
- Ground Crew is excluded from callsign-token prefix generation because its
  resolver-injected role tokens are the natural speech surface

After handling own-flight aliases, the transcript resolver checks the session
contacts before the static dictionary. A bare callsign such as “Kestrel” uses
the class shared by all matching contacts. If their classes differ, resolution
returns `NoMatch`. “Kestrel Two One” narrows the comparison to contacts with
the matching base and number.

### Resolver fallback

`RecipientResolver::resolve()` remains the fallback for resolver-injected role
tokens such as Ground Crew address words. Dynamic callsigns therefore survive
prefix filtering without requiring every live recipient to be predeclared in
`_recipient_map.json`.

When the frequency has exactly one recipient and it is ATC, resolver ATC tokens
are added to both grammar prefixes and parser-known recipients even when a live
callsign prefix survives. Multiple recipients keep callsign-specific addressing.

## Own-flight addressing

A player flying Enfield 11 can say “Flight, radio check” or “Enfield, radio
check” to address the whole flight. Both forms use the same catalog phrase and
arguments. At PTT release the transmitting radio must reach a member of the
simulator's Flight roster other than the player, on a primary or alternate
frequency. The mission and player binding captured at press must remain valid
through the outgoing datagram. Retuning within that binding uses the new
frequency. “Enfield One Two, radio check” requires that particular member.
For this numbered radio check, the queue retains the eligible member’s unit ID
as internal metadata. Before sending, the worker rechecks the Flight entry’s
unit ID, full callsign and radio eligibility.
When the player shares a bare address with an existing recipient, a message
accepted by that recipient keeps its class and arguments. The Flight alias
applies when the message has no established interpretation and a flight member
is reachable. Ambiguous existing addresses retain their ambiguity.

The local PTT dispatcher carries `OwnFlight` as typed metadata through Core
admission and queueing. External Core–Rio tool requests use ordinary recipient
validation and cannot supply this marker. VAICOM uses
the existing Flight-menu packet fields to select a communicator. A bare radio
check retains the session's usual implicit recipient handling.

## Numbered Callsign Normalization

`callsign.rs` is the single normalization source for numbered callsigns.

Each callsign is decomposed into:

- `base_token`
- optional numeric suffix in digits-only canonical form

Equivalent forms intentionally normalize to the same suffix value:

- `uzi21`
- `uzi 21`
- `uzi 2-1`
- spoken `uzi two one`

The normalizer also treats common ICAO and plain-English number variants as
equivalent, including `tree/three`, `fore/four`, `fife/five`, `niner/nine`, and
`zero`.

This equivalence is deliberate for grammar and parser matching, but it means
hyphen segmentation is not preserved as a semantic distinction. Execution and
display safety therefore rely on the resolved real callsign string rather than
the normalized suffix formatting.

## Grammar and Parser Split

The session builder keeps grammar breadth and parser acceptance separate.

- Grammar prefixes include bounded numbered spoken variants derived from the
  current context.
- Parser-known prefixes stay narrower: base tokens plus resolver tokens.

That split keeps the Vosk grammar practical without turning the parser into an
over-broad free-for-all.

## Explicit Recipient Requirements

The session requires an explicit recipient when any active class's
`AddressingPolicy` requires it for the current recipient count. ATC requires
explicit addressing even with only one recipient; other classes may allow a
bare message when their policy permits it.

If the utterance omits a recipient in a multi-recipient context, structured
finalization does not guess. It falls back so the runtime can preserve the
ambiguity instead of silently dispatching to the first candidate.

## Payload Compatibility Invariant

Structured payload assembly preserves two separate surfaces:

- `payload.recipient` carries the exact resolved on-frequency callsign string
- `payload.recipient_class` carries the resolved recipient class

Implications:

- internal suffix canonicalization can evolve without breaking downstream tool
  execution, as long as `payload.recipient` stays stable
- ambiguous numbered suffixes remain safe because dispatch routes on the fully
  resolved recipient string rather than on internal suffix formatting
- an ATC role address resolves to the sole live ATC recipient; if the dispatch
  context has no recipient, multiple recipients, or a different class, dispatch
  is withheld instead of using a cached first recipient

## Validation Surfaces

The implementation is guarded by a mix of unit and integration coverage:

- actor tests that inspect generated grammar content
- catalog-path and resolver guard tests
- dynamic WAV integration tests for live grammar behavior
- fixture-generation support for speech test phrases

## Related Docs

- [architecture.md](architecture.md)
- [README.md](README.md)
- [../../docs/arch/overview.md](../../docs/arch/overview.md)
