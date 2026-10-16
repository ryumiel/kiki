# Fallon departure lesson card

**Status:** Repository-owned training material for the specified first drill;
not a delivered runtime or current real-world operating procedure.

## Lesson and objective

Practice one F-14B departure call and complete clearance readback at Fallon.
Use this card to study or rehearse the whole exchange without an external
manual or source-repository checkout. The five-item checklist below is the
answer key. There is no flight simulation, aircraft action, or second exercise.

These are fixed training facts, not verified current airport instructions.
The [Radio Training specification](radio-training.md) owns application behavior,
accepted speech variations, evidence handling, lifecycle, and acceptance tests.
This card owns the lesson content. Scripts are Kiki-authored teaching examples;
word-for-word memorization is unnecessary when all required content is present.

## Fixed facts and readback checklist

The learner is an F-14B pilot at Fallon, holding short of the assigned runway,
ready for departure. The recipient is Navy Fallon Tower.

| Item | Authoritative training value | Readback check |
| --- | --- | --- |
| Callsign | Gunfighter One One | `READBACK_CALLSIGN` |
| Runway | 31 Left | `RUNWAY_READBACK` |
| Clearance | Cleared for takeoff | `TAKEOFF_CLEARANCE_READBACK` |
| After-departure heading | 040 degrees | `HEADING_READBACK` |
| Departure frequency | 360.2 | `FREQUENCY_READBACK` |
| Wind context | 300 degrees at 8 knots | Not required in the readback |

Check all five required items in a single readback. Do not combine partial
answers from earlier attempts. Wind, the controller name, and the word
“Departure” are context, not additional required readback items.

## Learner brief

“You are Gunfighter One One, an F-14B at Fallon, holding short of Runway
Three One Left, ready for departure. This is a training-only exercise.
Call Navy Fallon Tower and request departure.”

In the initial call, include the recipient, your callsign, your holding-short
position and runway, and your departure intent. Listen to the whole clearance
before reading it back. In Kiki, use PTT for each transmission; Start alone
does not turn on the microphone.

## Model exchange

**Pilot initial call:** “Navy Fallon Tower, Gunfighter One One, holding short
of Runway Three One Left, ready for departure.”

**Tower clearance:** “Gunfighter One One, Navy Fallon Tower. Wind three zero
zero at eight knots. Runway Three One Left, cleared for takeoff. After
departure, fly heading zero four zero. Contact Departure on three six zero
point two after departure.”

**Pilot readback:** “Gunfighter One One, Runway Three One Left, cleared for
takeoff, heading zero four zero, Departure three six zero point two.”

**Coach:** “Readback correct. Drill complete.”

The initial call asks for permission; it is not a takeoff clearance. The
readback demonstrates that you heard the issued clearance and all its required
items. The exercise ends at that demonstration; no takeoff action is performed.

## Coaching and retry practice

| Learner response or situation | Teaching response and next step |
| --- | --- |
| Initial call omits the recipient | “Recipient missing. Navy Fallon Tower. Repeat the complete initial call.” |
| Readback has all five checklist items | Confirm the readback and complete the drill. |
| Readback has every item except heading | “Heading missing. Heading zero four zero. Repeat the readback.” |
| Readback gives 31 Right with all other items correct | “Runway incorrect. Runway Three One Left. Repeat the readback.” |
| Readback gives 360.3 with all other items correct | “Frequency incorrect. Frequency three six zero point two. Repeat the readback.” |
| Only “Roger” or “Wilco” while a readback is pending | The required readback is missing. First correct the missing callsign, then request the complete readback; the acknowledgement word is not itself wrong. |
| Full correct readback includes “Roger” or “Wilco” | Complete the drill without an advisory merely for the acknowledgement. |
| “Roger” or “Wilco” after completion | Keep the drill complete; no new readback or grading is required. |
| Speech is unclear, even if an acknowledgement might be present | “Say again.” Clarify without declaring a learner error or advancing. |
| Full correct readback includes “Good morning” | Complete; on requested review, give one nonblocking advisory to keep the call concise. |

For the acknowledgement-only readback, the first spoken correction is
“Callsign missing. Gunfighter One One. Repeat the readback.” Acknowledgement
can accompany a full readback but cannot supply its missing items. These
examples teach the role of an acknowledgement in this exercise; they do not
create a general ban on ROGER or WILCO.

After a correction, give a complete new transmission using the same facts.
If you notice a mistake within your own transmission, explicitly correct it:
“heading zero five zero, correction, heading zero four zero.” Two conflicting
headings without a correction need clarification.

Ask for help to hear the brief, clearance, or expected line again. Help is
not an evaluated attempt. Ask for review to hear the latest attempt's matched,
missing, or incorrect items; unclear attempts are identified as not evaluated.
Completion leaves room for review or End. To repeat the same lesson, End and
then Start; the new drill does not retain earlier attempts.

## Content identity and provenance

Adapted from approved card `KNFL-TW-L2-0001`, version `2026.05.26`, pinned to
source revision `247d494500299ca61850fdc41416f2d6db559bf9`. The five required
checks and advisory `BREVITY` mapping are preserved. Kiki's bounded adaptations
and [source provenance](radio-training.md#evidence-and-agent-context) record
source identities, export restrictions, and the Hollywood acknowledgement
evidence. External materials are supporting evidence, not lesson prerequisites.

This card contains distilled training facts and Kiki-authored explanations,
not a copied manual, training prompt, dataset transcript, or source export pack.
Source-basis export restrictions remain `distilled_summary_only`; retain them
when preparing the later bundled projection. The training content owner
maintains this card together with the behavior specification.
