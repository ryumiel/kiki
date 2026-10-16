# Radio Training

**Status:** First local drill behavior specified; runtime implementation,
contract changes, and physical Training qualification are not delivered.

## Purpose and scope

Provide one short Mac-local naval radio exercise for Kiki's F-14 audience,
without Core, simulated Core, or DCS. The learner makes a departure call,
hears a fixed clearance, reads it back, receives concise feedback, and can
retry or End. This spec owns intended behavior and acceptance, not a general
curriculum or a real-world airport procedure reference.

Reuse the scoped [General voice baseline](general-voice-chat.md) and
[native voice lifecycle](native-client-voice-session.md). The
[Activity authorization decision](../adr/activity-capability-and-client-boundaries.md)
permits a direct local integration and owns the prohibition on DCS dispatch.
The [platform roadmap](../roadmap/pluggable-platform-architecture.md) owns
sequencing; completing this specification does not deliver Training.

## RT-01 — Selected content and ownership

Use approved custom card `KNFL-TW-L2-0001`, version `2026.05.26`, from private
repository `ryumiel/fighter-radio-comm-training-docs` at revision
`247d494500299ca61850fdc41416f2d6db559bf9`, path
`scenarios/custom/tower/knfl-tw-l2-0001.yaml`. Its F-14B Fallon departure has
five required readback items and needs neither new carrier content nor a
multi-stage flight simulation.

The source repository owns the original card, prompt, and source registry.
Kiki owns the maintained [Fallon lesson card](radio-training-fallon-departure.md)
and this behavior specification. The lesson card owns the selected facts,
learner brief, model exchange, and teaching examples; this specification owns
interaction, evaluation, and acceptance. Together they provide all content
needed to implement, teach, and evaluate this drill from a Kiki checkout.
External references provide provenance, not unstated requirements or required
reading for learners, implementers, or evaluators.

The implementation must bundle a fixed local projection of these maintained
materials with Rio, preserving the source card ID, version, revision, source
path, source-basis IDs, required values, and check mapping. No runtime sibling
checkout, source-repository build, network fetch, or dynamic content loading is
permitted. The internal representation and module-local location of that
projection belong to implementation; these Markdown materials introduce no
reusable data schema or runtime loader. The implementation PR must name that
location in Rio's module documentation and test it against these acceptance
cases. Changing selected facts requires an explicit local content/spec update,
not following upstream HEAD. An inaccessible external source does not prevent
using or implementing the checked-in lesson; new source adaptations still
require provenance and export review.

The source-basis IDs are `FIGHTER_RADIO_TRAINING_AGENT_PROMPT`, `AIRPORT_KNFL`,
and `FAA_AIM_4_2`. At the pinned revision, `sources/source_index.yaml` marks all
three `distilled_summary_only`. Retain those restrictions with the projection;
do not import the prompt, source documents, export pack, personal logs, or
pipeline. The Fallon profile is user-provided training content derived from
the prompt, not official airport data. The drill must not claim that its
frequencies or procedure are current real-world instructions.

### Bounded exercise facts

The [lesson card's fixed facts](radio-training-fallon-departure.md#fixed-facts-and-readback-checklist)
are authoritative for this exercise and its check mapping. Its model exchange
supplies the complete starting brief, initial call, clearance, and readback.

The issued instruction contains all six facts, identifies Navy Fallon Tower,
and directs the learner to contact Departure on the specified frequency after
departure. These values never vary within or between first-delivery drills.
Wind, the controller name, and the word Departure are not extra required
readback items. Kiki must not substitute a different clearance, even if a
learner asks to change runway, heading, or frequency.

### Bounded adaptations

Kiki preserves all five required items and six source checks. `BREVITY` is
advisory: conversational filler does not fail an otherwise correct readback.
Coach acknowledgements by their role in the pending exchange, not by keyword:

- With a complete initial call or full required readback, `roger`, `roger that`,
  `wilco`, or `will do` produces no advisory merely for being present.
- While an initial call or readback is required, an acknowledgement alone does
  not supply its required content. Identify the missing item using RT-03 and
  request the complete transmission; do not say the acknowledgement word is
  forbidden or intrinsically incorrect.
- After completion, a simple acknowledgement needs neither another readback nor
  grading. Keep the drill complete, with no new exercise or automatic restart.
- Unclear recognition still takes precedence over either coaching or grading.

For this drill, a clear learner transmission containing the case-insensitive
whole phrase `good morning` produces one brevity advisory, available on
requested review; repeated occurrences still produce only one advisory, and it
never blocks advancement. Other extra wording has no brevity consequence unless required content is missing, wrong, or unclear under
RT-03. This is a bounded coaching preference, not a general prohibition on
courtesy or standard acknowledgements. Do not implement the source's repeated
minor-error escalation, scoring, historical logs, or full feedback ladder.
Omitted or incorrect required items always block completion, without numerical
grades or critical/moderate severity labels. This explicitly resolves the source's inconsistent tower
applicability/severity wording for heading: the card requires it, so Kiki checks
it regardless of phase labels in the wider rubric.

The initial-call rules, accepted variations, feedback templates, and completion
behavior below are Kiki's bounded adaptation, not a claim that the source
already defines an executable speech evaluator. Existing client transcripts may
remain visible; this delivery does not impose the source prompt's text-hiding
rules on the native client.

## RT-02 — Selection and exercise sequence

Rio selects Training explicitly at process startup and retains that selection
until restart. DCS remains the default; absence of Core never selects Training.
Use the existing native OpenAI route and English voice profile. The client
identifies Training from Rio's authoritative report, not a local label or Core
availability. To return to General or DCS, End, restart Rio with that selection,
reattach, and explicitly Start. No live Activity switch or new scenario picker
is required: Training has exactly this one drill.

Start creates a fresh Host-owned drill and speaks a brief containing the
training-only context, callsign, recipient, holding-short position, runway,
and request to make the departure call. Start does not activate the microphone;
PTT continues to own capture and commit.

The drill has three behavioral stages, not client-synchronized states:

1. **Initial call:** Require Navy Fallon Tower (Fallon Tower is accepted),
   Gunfighter One One, holding short of Runway 31 Left, and ready for departure
   (ready for takeoff is accepted). Do not infer an omitted element from the
   brief. Apply RT-03 clarification/correction and remain here until accepted.
2. **Readback:** After an accepted initial call, issue the fixed clearance from
   RT-01. Evaluate each committed readback against its five required items.
   Corrections and retries retain the same facts and stage.
3. **Complete:** After an accepted readback, speak “Readback correct. Drill
   complete.” Remain in the current voice operation for a short requested review
   or End. Do not automatically start another drill or drift into General chat.
   A request for another exercise receives “End, then Start a fresh drill.”
   End followed by Start repeats the same card with no prior attempt state.

Completion is a Host verdict, not a provider claim or successful audio playback.
If completion speech is interrupted, the verdict remains complete, but retired
speech cannot restart. A later review request can confirm completion. End and
operation loss discard that verdict along with the rest of the drill.

## RT-03 — Evidence, evaluation, and feedback

### Evidence admission

Only a completed PTT turn from the current operation and current stage attempt
can change the drill; repeated attempts within one stage remain distinct. Host evaluation needs the committed-turn association, heard
content for required items, explicit omissions, and any uncertainty or competing
interpretations. A model may extract candidate content and explain a
Host-approved result; it may not choose the expected values, pass/fail verdict,
or next stage. Use a bounded interpretation of the current utterance; previous
answers and scenario expectations must not fill gaps in what was heard.

This is an evidence requirement, not a wire-field definition. Resolve any
necessary internal interface change under the contract approval gate in RT-05.
The extraction path must bind evidence to the committed input it interpreted;
arrival order or an operation ID alone is insufficient when that operation has
multiple turns. Duplicate delivery cannot evaluate twice. Retired, late,
unmatched, partial, or superseded input cannot produce a verdict or advance a
new turn. Missing evidence after the existing operation deadline follows the
native failure/recovery rules rather than leaving an unbounded pending drill.

The current provider has no usable confidence-score contract. A model's
confidence assertion is not acoustic proof. If the evidence is missing,
ambiguous, internally conflicting, or cannot be associated with the turn,
request “Say again” without recording a learner error or changing stage. If
that happens on two consecutive current-stage attempts, repeat the pending
brief or clearance slowly and invite a repeat. The next clear attempt resets
this bounded clarification count. No separate ASR pipeline is required by this
specification, but a prompt-only verdict is insufficient.

### Accepted content and normalization

Compare content, not exact sentence strings. Case, punctuation, ordering,
polite filler, and optional recipient/Departure wording do not affect the five
readback checks. Use the following bounded equivalences; do not silently guess
an unlisted or ambiguous pronunciation.

| Item | Accepted equivalent content | Not equivalent |
| --- | --- | --- |
| Callsign | Gunfighter One One; Gunfighter 11; Gunfighter eleven | One One alone; another callsign |
| Runway | Runway three one left; runway thirty-one left; runway 31L | 31 without side; 31 Right; 13 Left |
| Takeoff | Cleared for takeoff; cleared takeoff | Ready for takeoff; roger/wilco alone; not cleared for takeoff |
| Heading | Heading zero four zero; heading oh four oh; heading 040; heading forty | Heading 400; 140; digits without enough context to identify heading |
| Frequency | Frequency/Departure three six zero point two; 360.2; three sixty decimal two | 360.3; 360 without the fractional part |

Number strings in this table describe interpreted spoken content, not a text
entry feature. Equivalent pronunciation must preserve the full callsign,
runway side, heading value, and frequency. Ambiguous role assignment between
numbers requests clarification rather than borrowing the expected value.

An explicit correction within the same committed utterance replaces that item's
earlier value: “heading zero five zero, correction, heading zero four zero”
means 040. Contradictory values without an explicit correction are unclear,
not a certain error. Self-correction in a later PTT turn is a new attempt;
retired interpretation and feedback cannot override it. Clear negation is not
an affirmative clearance. Unsupported but possibly equivalent phrasing requests
clarification; an unambiguously different value is incorrect.

### Verdict and speech rules

Evaluate in this order: evidence eligibility, uncertainty/conflicts, then required
content. Uncertainty takes precedence over any apparent missing/wrong item;
do not partially grade a doubtful attempt. With clear evidence, collect all
missing or incorrect required items in the stable order shown in RT-01. For an
initial call use recipient, callsign, position/runway, then departure intent.

- All required items match: advance from initial call to the clearance, or from
  readback to complete. Brevity alone cannot block either transition.
- A required item is absent: identify it as missing and supply its expected
  content, then request the complete initial call or readback again.
- A required item is wrong: identify it as incorrect and supply the issued
  content, then request the complete transmission again. Do not change facts to
  agree with the learner.
- Missing and wrong items may coexist. Speak only the first failing item and
  request a complete retry; the Host retains the current attempt's full findings
  for a requested spoken review. Re-evaluate the whole retry, never accumulate
  partial credit across turns.

Example feedback is “Heading missing. Heading zero four zero. Repeat the
readback” or “Runway incorrect. Runway three one left. Repeat the readback.”
An unclear turn receives only clarification, not either correction. Requested
help may repeat the authorized brief, clearance, expected line, or current
attempt's findings; it does not count as a learner response or change stage.
A requested spoken review describes the latest admitted attempt: each required
item's interpreted value or omission, expected value, and matched/missing/wrong
outcome, followed by any brevity advisory. For an unclear attempt, say it was
not evaluated; do not present uncertain words as learner mistakes or reuse an
earlier attempt's verdict as the current result. A request for content provenance
identifies the card ID/version, pinned source revision, and training-only status
from RT-01. Neither review nor provenance requests create persistent records.

Unsupported requests, including changed clearances or cockpit actions, receive
a short reminder to continue this drill or End. No action is dispatched.

All audible clearances, verdicts, and corrections must be authorized from the
fixed facts and Host result before delivery. Model-generated “pass,” invented
instructions, or premature corrective speech must not reach the learner while
evaluation is pending. Rendering may vary nonessential wording, not required
values, verdict, or stage. If the selected provider path cannot enforce this
boundary, it is not a qualified Training implementation; fail the operation
visibly instead of falling back to unrestricted model coaching. Verification
must include adversarial output as well as injected tool proposals.

## RT-04 — Interruption, End, and recovery

Retain the existing native PTT admission, measured playback, operation retirement,
finite queues/deadlines, quarantine, and no-replay rules. The Host owns the card,
issued values, current stage, latest attempt findings, and bounded clarification
count only for the active drill. Clients own media and presentation; they do not
replicate or synchronize evaluation state. Do not persist recordings, attempts,
learner profiles, or drill progress as a Training feature.

PTT interruption retires the old response and its remaining speech. It does not
change issued values or erase an already committed Host verdict. If the brief
or clearance has not finished measured playback, the next committed utterance
is not graded; after that turn, explicitly repeat the same pending brief or
clearance and request the response. This is a new response under current
authority, never resurrection of the retired audio. A deliberate End cancels
that pending repeat. Interrupted correction feedback retains the readback stage;
a fresh complete attempt may be evaluated against the same values.

End stops capture/playback and revokes drill authority immediately, then uses
existing cleanup confirmation before fresh admission. Disconnect, provider loss,
Rio restart, or any loss of voice-operation authority abandons the drill. Late
interpretations, verdicts, transcripts, and audio cannot revive it. After the
underlying problem is corrected, recovery stays idle until explicit Start,
which begins with the brief and empty attempt state. No automatic resume,
replay, or restoration of completion is allowed.

## RT-05 — Integration and contract boundaries

Training allocates no Core control/state/audio resources, token lookup, or
reconnect attempts. Readiness depends on Rio, provider, and local media, with
Core actions not applicable. DCS tools are neither advertised nor executable;
unexpected DCS/unknown proposals are rejected before domain dispatch, even if
Core happens to be running. Any bounded interpretation mechanism has no cockpit
authority. General and DCS retain their existing behavior and defaults.

The [native-client schema](../../contracts/native-client.schema.json),
[contract registry](../../contracts/README.md), and
[native IPC guide](../ipc/native-client.md) own exact mode/reporting fields,
versions, and matching-peer policy. They currently support DCS/General, not
Training. A truthful Training report and any changed provider evidence boundary
need separately approved contract/interface work before implementation; this
spec does not change or authorize schemas. Clients must not mislabel Training
as General to avoid that work. No training-state synchronization is needed.

## Acceptance and verification

The following are executable scenario expectations for subsequent tests, not
claims of passing runtime tests. “Full readback” means all five RT-01 items,
using RT-03 equivalents. Each case starts with a fresh drill or the stated
stage; fixtures supply explicit interpretation evidence and fixed expected
results without a live model acting as the oracle.

| Case | Input or event | Required result |
| --- | --- | --- |
| RT-A01 | Initial call contains recipient, full callsign, holding short 31L, ready for departure | Issue the fixed clearance; enter readback, not complete |
| RT-A02 | Initial call omits holding-short position or gives 31R | Correct the first failing item; remain at initial call |
| RT-A03 | Full readback, reordered; heading forty, frequency 360.2 | Complete with the authorized completion line |
| RT-A04 | Full readback except 31R | Runway incorrect; correct to 31L; no completion |
| RT-A05 | Full readback except no heading | Heading missing; supply 040; no completion |
| RT-A06 | Full readback except frequency 360.3 | Frequency incorrect; supply 360.2; no completion |
| RT-A07 | While initial call/readback is pending: only callsign, roger, or wilco | Identify missing required content and request full transmission; no inferred clearance/completion or claim that the word itself is wrong |
| RT-A08 | Missing/ambiguous evidence, or both 040 and 050 without correction | Say again; no learner-error verdict or advancement; second consecutive unclear turn repeats pending prompt slowly |
| RT-A09 | Full readback with 050, correction, 040 in the same utterance | Compare final corrected heading 040; complete |
| RT-A10 | Clear wrong heading plus missing frequency, then retry still omitting frequency | First correct heading; on retry identify frequency; no accumulated partial credit |
| RT-A11 | Full readback with roger or wilco and no wind/controller name | Complete; no acknowledgement-word advisory; no extra required items |
| RT-A12 | Repeat a turn's evidence, or deliver an older turn's evidence after a new turn | No second verdict; no change from stale evidence |
| RT-A13 | Interrupt clearance before measured playback finishes; submit a readback | No grade; explicitly reissue unchanged clearance; retired speech stays retired |
| RT-A14 | Interrupt correction, then give a full correct retry | Retain fixed facts; evaluate only current attempt; complete |
| RT-A15 | End during brief, feedback, or interpretation | Stop media and revoke authority; no late speech, verdict, or pending repeat |
| RT-A16 | Client/Rio/provider loss, then readiness restored | Abandon drill; remain idle; explicit Start returns to brief with no saved attempt |
| RT-A17 | Complete, ask for review, then End/Start | Review only latest attempt; no new exercise until End/Start; fresh brief afterward |
| RT-A18 | Provider proposes DCS action or invented changed clearance/pass before evaluation | Zero DCS dispatch; unauthorized speech suppressed; no invented facts or progression |
| RT-A19 | Training startup with no Core/token/DCS, and authoritative mode display | Zero Core connection attempts; Training identified correctly; usable voice readiness |
| RT-A20 | Existing General/DCS suites and mismatched native peer | Preserve existing behavior; mismatch fails under native contract policy |
| RT-A21 | Complete, then learner says roger or wilco | Remain complete; no missing-item correction, regrading, or new drill |
| RT-A22 | Full readback with good morning | Complete; at most one nonblocking brevity advisory on requested review |
| RT-A23 | Unclear evidence that might contain an acknowledgement | Clarify without grading or brevity advisory |

Unit fixtures distinguish complete transmissions with acknowledgements,
acknowledgements replacing required content, and post-completion acknowledgements;
cover `roger that` and `will do` as well as ROGER/WILCO. Verify the bounded
courtesy advisory, review of clear versus unclear attempts, and provenance.
Unit fixtures cover individual missing/wrong callsign, runway, clearance,
heading, and frequency, every listed equivalence and negation, help requests,
uncertainty precedence, and duplicate/late evidence. Integration tests exercise
these rules through the production Rio session and actual Rust client boundary,
including controlled hostile provider output and zero dispatch/resource attempts.
A successful fixture evaluator alone does not prove extraction quality or audio
usability. Verify the real provider's interpretation/feedback ordering separately.

One bounded physical Mac journey uses the native OpenAI English route with Core
and DCS absent: Start, initial call, audible clearance, a wrong or missing item
and specific correction, successful retry, PTT interruption, End during speech,
and fresh Start. Include a deliberately unclear response that elicits
clarification without an unsupported learner-error verdict. Record source
revision, provider configuration, Mac/audio devices, observed results and limits
in PR evidence. Synthetic ambiguity tests remain necessary: a single physical
utterance cannot prove general uncertainty detection. No packaging, sustained
reliability, latency, other-provider, or multilingual claim follows from this run.

For documentation changes, run `npm run validate:docs` and walk the local
lesson and acceptance matrix without external access. Confirm that the brief,
model exchange, checklist, and coaching examples agree. For newly adapted
source content, compare its facts/checks to the pinned source. If adapting source-format
data later, use the source's `scripts/validate_scenarios.py --input <card>` at
the pinned revision as applicable; it validates card structure/check registration,
not learner evaluation or source export permission. Use the repository's full
local validation before pushing changes. Readiness review must distinguish
specified behavior from the interface approval and runtime qualification still
needed before delivery.

## Evidence and agent context

- GitHub [General qualification evidence](https://github.com/ryumiel/kiki/pull/347)
  supports reuse of the scoped same-Mac media baseline; passed General evidence
  does not establish any RT acceptance case. This spec owns Training follow-up.
- The pinned private source paths in RT-01 plus
  `sources/faa/phraseology_rules.yaml` and
  `sources/training_prompts/fighter_radio_training_agent_prompt.md` were inspected
  for content, check mapping, and export policy. Source access is restricted;
  the training content owner retains those references and resolves access or
  export gaps before adapting additional source content. Existing local lesson
  content and acceptance do not require source access. No current real-world
  procedure verification is claimed.
- Supplemental acknowledgement evidence: the user-provided T-6A Checklist Study
  Guide “Hollywood Script,” TRARONTENNOTE 3710, May 2022, enclosure (1), printed
  pages 25, 32, and 34 (also PDF pages 25, 32, and 34), was inspected. Page 25
  uses ROGER for base-operations acknowledgement while the takeoff exchange
  explicitly reads back clearance and runway. Pages 32 and 34 use WILCO in
  reporting/exit-instruction acknowledgements. These contrasting examples
  support RT-01's contextual coaching; they do not establish that an
  acknowledgement replaces the Fallon card's five required readback items.
  The private source repository at the RT-01 revision retains a distilled
  reference in `sources/scripted_radio/hollywood-script-radio-reference.yaml`,
  source ID `HOLLYWOOD_SCRIPT_RADIO_REFERENCE`, with page references and
  `distilled_summary_only` export policy in its source registry. That reference
  is a summary, not a verbatim copy of every example. The inspected original
  `hollywood-script.pdf` has SHA-256
  `9504e2c3e917ff1ba20ea6e3db2c51c1e9997bc4f252c8220bd3f4b1f7f0d8af`;
  it is not bundled or required at runtime. The training content owner retains
  source access and resolves provenance/export gaps before future adaptation.
  This evidence adds no Sherman/T-6A drill, aircraft procedures, or changed
  Fallon facts, and does not constitute runtime or physical qualification.
- At Kiki revision `96f019b8c8d96ca16338d5f3dc69af7ab851caa7`, the
  [OpenAI adapter](../../rio/src/conversation/openai.ts) disables input
  transcription in session configuration; the
  [provider boundary](../../rio/src/conversation/provider.ts) exposes transcripts
  without learner-turn identity or confidence. Existing handlers are not proof
  of RT-03 evidence admission. Rio's implementation must establish that proof;
  no provider experiment or physical Training qualification is recorded here.

Preserve the smallest correct drill: no generic capability registry, scenario
engine, separate instructor/controller services, live Activity switching,
curriculum, dynamic content, scoring framework, history database, live weather,
remote/iOS implementation, DCS relocation, new speech pipeline without evidence,
or distribution/signing work. Keep future wire definitions in their contract
owner and implementation structure in Rio documentation. Do not turn these
acceptance requirements into a parallel issue tracker or a new roadmap item.
