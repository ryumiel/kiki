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

Kiki owns the maintained [Fallon lesson card](radio-training-fallon-departure.md)
and this behavior specification. The lesson card owns the selected facts,
learner brief, model exchange, and teaching examples; this specification owns
interaction, evaluation, and acceptance. Together they provide all content
needed to implement, teach, and evaluate this drill from a Kiki checkout.
External references provide provenance, not unstated requirements or required
reading for learners, implementers, or evaluators.

The implementation must bundle a fixed local projection of these maintained
materials with Rio, preserving the required values, check mapping, and teaching
content. Source attribution remains maintainer evidence. No runtime sibling
checkout, source-repository build, network fetch, or dynamic content loading is
permitted. The internal representation and module-local location of that
projection belong to implementation; these Markdown materials introduce no
reusable data schema or runtime loader. The implementation PR must name that
location in Rio's module documentation and test it against these acceptance
cases. Changing selected facts requires an explicit local content/spec update,
not following upstream HEAD. An inaccessible external source does not prevent
using or implementing the checked-in lesson; new source adaptations still
require provenance and export review.

The lesson is user-provided training content, not official airport data. It
must not claim that its frequencies or procedure are current real-world
instructions. Source attribution and adaptation restrictions are recorded once
in [Maintainer source evidence](#maintainer-source-evidence).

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
already defines an executable speech evaluator. Learner transcripts may remain
visible. Provider-output transcripts require
the same Host authorization as audio under RT-03; the source prompt's blanket
text-hiding rule is not required.

## RT-02 — Selection and exercise sequence

Rio selects Training explicitly at process startup and retains that selection
until restart. DCS remains the default; absence of Core never selects Training.
Use the existing native OpenAI route and English voice profile. The client
identifies Training from Rio's authoritative report, not a local label or Core
availability. To return to General or DCS, End, restart Rio with that selection,
reattach, and explicitly Start. No live Activity switch or new scenario picker
is required: Training has exactly this one drill.

Start creates a fresh Host-owned drill awaiting its brief. It does not activate
the microphone or grant a provider response. The local lesson instructs the
learner to press PTT and say “Begin the drill.” A nonempty, accepted PTT turn
admits the brief as its response, preserving NC-03's input-first authorization.
The brief contains the training-only context, callsign, recipient,
holding-short position, runway, and request to report readiness for departure in the initial call.

Before the brief has finished, an ordinary admitted turn (including a premature
initial call) requests the brief and is not graded. An explicit review request
receives the no-attempt response in RT-03 and leaves the brief pending; help
may request the brief. Empty releases and rejected input produce no response.
No startup greeting, synthetic input, or unsolicited provider response is used.
After the brief finishes, the initial-call stage is ready.

The drill has three behavioral stages, not client-synchronized states:

1. **Initial call:** Require Navy Fallon Tower (Fallon Tower is accepted),
   Gunfighter One One, holding short of Runway 31 Left, and ready for departure
   (ready for takeoff is accepted). “Request departure” alone is not an accepted
   readiness equivalent, even when the other initial-call fields are complete.
   Treat it as unsupported but possibly equivalent phrasing: request clarification,
   not a learner-error verdict or clearance. Do not infer an omitted element from the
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
can supply an evaluated learner attempt; repeated attempts within one stage remain distinct. Host evaluation needs the committed-turn association, heard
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
unmatched, partial, or superseded input is ignored or quarantined. It cannot
produce feedback, alter findings or clarification counters, restart a deadline,
or advance a turn.

Each committed turn awaiting Training interpretation has a 30-second evidence
deadline measured from Host acceptance of the PTT commit. It ends only when
eligible turn-bound evidence is admitted or the turn is retired. Provider
generation completion, playback completion, and attachment heartbeats do not
satisfy or extend this deadline. If it expires without eligible evidence, fail
the voice operation visibly as an interpretation failure, discard the drill,
and require explicit Start after recovery. Record no learner error and emit no
corrective speech. Late evidence cannot revive the operation. Existing native
deadlines may fail it earlier; this deadline also covers normal provider
completion that yields no admissible interpretation.

The current provider has no usable confidence-score contract. A model's
confidence assertion is not acoustic proof. If positively associated evidence
for the current committed turn reports unclear speech, ambiguous content, or
conflicting interpretations,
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
An unclear turn receives only clarification, not either correction. For an
otherwise complete initial call with “request departure” instead of readiness,
say “Say again. State ready for departure or ready for takeoff in the complete
initial call.” Retain the initial-call stage, record no learner error, and use
the ordinary consecutive-unclear-attempt handling. A later complete initial
call containing either accepted readiness phrase can advance. The presence of
“request departure” alongside an accepted readiness phrase is harmless extra
wording; it does not trigger this clarification. Requested
help may repeat the authorized brief, clearance, expected line, or current
attempt's findings; it does not count as a learner response or change stage.
Help, review, and lesson-information requests are control requests, not graded
attempts; their admitted PTT turns authorize only the requested response.
Before any evaluated or unclear learner attempt exists in the current drill,
review says “No attempt evaluated yet.” It leaves the pending brief or stage
unchanged and supplies no findings from a previous drill. A requested spoken
review otherwise describes the latest admitted learner attempt: each required
item's interpreted value or omission, expected value, and matched/missing/wrong
outcome, followed by any brevity advisory. For an unclear attempt, say it was
not evaluated; do not present uncertain words as learner mistakes or reuse an
earlier attempt's verdict as the current result. A request about the lesson
identifies the Fallon departure exercise and its training-only status. Neither
review nor lesson-information requests create persistent records.

Unsupported requests, including changed clearances or cockpit actions, receive
a short reminder to continue this drill or End. No action is dispatched.

All provider output presented to the learner, including audio and transcript
deltas/finals, must be authorized from the fixed facts and Host result before
delivery. Suppress or withhold provider-output transcripts until authorized;
matching the current response identity alone is insufficient. Never display
unapproved text temporarily or release it merely because generation finished.
This gate also applies to brief/help/review responses under their current turn
authority; learner-input transcripts are not provider verdicts. Model-generated
“pass,” invented
instructions, or premature corrective output must not reach the learner while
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
is not graded. An ordinary admitted turn explicitly requests the same pending
brief or clearance again. Help/review/lesson-information requests instead receive
their RT-03 response and leave the prompt pending; help requesting the pending
prompt may repeat it. This is a new response under current
authority, never resurrection of the retired audio. A deliberate End cancels
that pending repeat. Interrupted correction feedback retains the readback stage;
a fresh complete attempt may be evaluated against the same values.

End stops capture/playback and revokes drill authority immediately, then uses
existing cleanup confirmation before fresh admission. Disconnect, provider loss,
Rio restart, or any loss of voice-operation authority abandons the drill. Late
interpretations, verdicts, transcripts, and audio cannot revive it. After the
underlying problem is corrected, recovery stays idle until explicit Start,
which waits for a new admitted PTT turn to request the brief, with empty
attempt state. No automatic resume,
replay, or restoration of completion is allowed.

## RT-05 — Integration and contract boundaries

Training allocates no Core control/state/audio resources and performs no Core
IPC authentication, Core token-file lookup, or Core reconnect attempts. Provider
credentials and authentication remain required. Readiness depends on Rio,
provider, and local media, with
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
| RT-A08 | Current-turn evidence reports unclear/ambiguous speech, or both 040 and 050 without correction | Say again; no learner-error verdict or advancement; second consecutive unclear turn repeats pending prompt slowly |
| RT-A09 | Full readback with 050, correction, 040 in the same utterance | Compare final corrected heading 040; complete |
| RT-A10 | Clear wrong heading plus missing frequency, then retry still omitting frequency | First correct heading; on retry identify frequency; no accumulated partial credit |
| RT-A11 | Full readback with roger or wilco and no wind/controller name | Complete; no acknowledgement-word advisory; no extra required items |
| RT-A12 | Repeat a turn's evidence, or deliver an older turn's evidence after a new turn | No second verdict, speech, counter/findings changes, or deadline extension from duplicate, stale, or unassociated evidence |
| RT-A13 | Interrupt clearance before measured playback finishes; submit a readback | No grade; explicitly reissue unchanged clearance; retired speech stays retired |
| RT-A14 | Interrupt correction, then give a full correct retry | Retain fixed facts; evaluate only current attempt; complete |
| RT-A15 | End during brief, feedback, or interpretation | Stop media and revoke authority; no late speech, verdict, or pending repeat |
| RT-A16 | Client/Rio/provider loss, then readiness restored | Abandon drill; remain idle; explicit Start waits for a PTT brief request with no saved attempt |
| RT-A17 | Complete, ask for review, then End/Start | Review only latest attempt; no new exercise until End/Start; fresh Start waits for a PTT request for the brief |
| RT-A18 | Provider proposes DCS action or invented changed clearance/pass before evaluation | Zero DCS dispatch; unauthorized audio and transcript deltas/finals suppressed before presentation; no invented facts or progression |
| RT-A19 | Training startup without Core, Core token file, or DCS, with valid provider credentials and authoritative mode display | Zero Core connection/authentication/token-file lookup attempts; provider authentication works; Training identified correctly and voice-ready |
| RT-A20 | Existing General/DCS suites and mismatched native peer | Preserve existing behavior; mismatch fails under native contract policy |
| RT-A21 | Complete, then learner says roger or wilco | Remain complete; no missing-item correction, regrading, or new drill |
| RT-A22 | Full readback with good morning | Complete; at most one nonblocking brevity advisory on requested review |
| RT-A23 | Unclear evidence that might contain an acknowledgement | Clarify without grading or brevity advisory |
| RT-A24 | Start, empty/rejected input, then accepted PTT “Begin the drill” | No response on Start or rejected input; admitted turn authorizes brief once; no graded attempt |
| RT-A25 | Review before any learner attempt, including after End/Start | “No attempt evaluated yet”; no stale findings, grade, or stage change; brief remains pending if not delivered |
| RT-A26 | Provider completes normally without eligible interpretation; heartbeat stays healthy | Evidence deadline expires 30 seconds after commit; fail operation visibly, discard drill, no learner error; recovery requires Start |
| RT-A27 | Retired/unassociated evidence arrives during a newer turn, including two successive deliveries | No speech, clarification-count change, deadline extension, or stage change; current turn's deadline still applies |
| RT-A28 | Each initial-call field independently missing or wrong, other fields correct | Identify that field, supply expected content, request complete initial call; remain in initial-call stage |
| RT-A29 | Multiple initial-call fields missing/wrong | Correct only first failure in recipient, callsign, position/runway, departure-intent order; requested review lists all; full retry required |
| RT-A30 | Unauthorized provider transcript delta/final arrives before verdict or after output retirement | Never display it, even if audio is suppressed or generation completes; authorized output may be presented only under current authority |
| RT-A31 | Fresh Start followed by premature initial call | Issue brief under that turn's authority; do not grade or skip brief |
| RT-A32 | Provider authentication missing while Core remains absent | Report provider authentication failure; do not attempt Core fallback or claim voice readiness |
| RT-A33 | PTT interrupts brief or clearance to request review | Respond under RT-03 (no-attempt if appropriate); retain pending prompt; next ordinary admitted turn requests its complete repeat and is not graded |
| RT-A34 | Otherwise complete initial call says “request departure” without an accepted readiness phrase | Ask for readiness wording in a complete initial call; no learner-error verdict or clearance; remain initial call and apply unclear-attempt handling |
| RT-A35 | After RT-A34, complete initial call says “ready for departure” or “ready for takeoff” | Accept either in separate fixtures; reset clarification count and issue the fixed clearance |
| RT-A36 | Complete initial call includes both “request departure” and an accepted readiness phrase | Accept; extra request wording neither blocks advancement nor triggers an advisory |

Unit fixtures distinguish complete transmissions with acknowledgements,
acknowledgements replacing required content, and post-completion acknowledgements;
cover `roger that` and `will do` as well as ROGER/WILCO. Verify the bounded
courtesy advisory, review of clear versus unclear attempts, and lesson identification.
Unit fixtures cover individual missing/wrong callsign, runway, clearance,
heading, and frequency. For initial calls, independently omit and replace each
of recipient, callsign, holding-short position, runway (including side), and
departure intent; use an unambiguous wrong intent such as a landing request.
Include valid Fallon Tower/ready-for-takeoff alternatives, combined failures
in the specified correction order, and a complete retry. Cover every listed
equivalence and negation, help requests,
uncertainty precedence, and duplicate/late evidence. Integration tests exercise
these rules through the production Rio session and actual Rust client boundary,
including controlled hostile provider output and zero dispatch/resource attempts.
A successful fixture evaluator alone does not prove extraction quality or audio
usability. Verify the real provider's interpretation/feedback ordering separately.

One bounded physical Mac journey uses the native OpenAI English route with Core
and DCS absent: Start, PTT request for the brief, initial call, audible clearance, a wrong or missing item
and specific correction, successful retry, PTT interruption, End during speech,
and fresh Start. Include a deliberately unclear response that elicits
clarification without an unsupported learner-error verdict. Record the tested Kiki
revision, provider configuration, Mac/audio devices, observed results and limits
in PR evidence. Synthetic ambiguity tests remain necessary: a single physical
utterance cannot prove general uncertainty detection. No packaging, sustained
reliability, latency, other-provider, or multilingual claim follows from this run.

For documentation changes, run `npm run validate:docs` and walk the local
lesson and acceptance matrix without external access. Confirm that the brief,
model exchange, checklist, and coaching examples agree. For newly adapted
source content, compare its facts/checks and export permissions to the cited
source evidence. Use the repository's full local validation before pushing
changes. Readiness review must distinguish specified behavior from the interface approval and runtime qualification still
needed before delivery.

## Evidence and agent context

- GitHub [General qualification evidence](https://github.com/ryumiel/kiki/pull/347)
  supports reuse of the scoped same-Mac media baseline; passed General evidence
  does not establish any RT acceptance case. This spec owns Training follow-up.
- The [OpenAI adapter](../../rio/src/conversation/openai.ts) disables input
  transcription in session configuration; the
  [provider boundary](../../rio/src/conversation/provider.ts) exposes transcripts
  without learner-turn identity or confidence. Existing handlers are not proof
  of RT-03 evidence admission. Rio's implementation must establish that proof;
  no provider experiment or physical Training qualification is recorded here.

### Maintainer source evidence

The training content owner retains these references for attribution and future
adaptation. They are not lesson prerequisites or runtime metadata. Kiki's Git
history tracks changes to the maintained lesson and specification. The source
repository is private: `ryumiel/fighter-radio-comm-training-docs`; paths below
are repository citations requiring maintainer access, not public web links.

- The approved Fallon source card, `scenarios/custom/tower/knfl-tw-l2-0001.yaml`,
  `KNFL-TW-L2-0001`, version `2026.05.26`, was inspected for the selected facts
  and six checks. This private reference supports the local lesson's adaptation;
  its airport values are training content, not verified current procedures.
- The private source registry, `sources/source_index.yaml`,
  records `distilled_summary_only` for `FIGHTER_RADIO_TRAINING_AGENT_PROMPT`,
  `AIRPORT_KNFL`, `FAA_AIM_4_2`, and `HOLLYWOOD_SCRIPT_RADIO_REFERENCE`.
  Preserve these adaptation restrictions; do not import manuals, the training
  prompt, export packs, or personal logs. The training content owner resolves
  source access and export gaps before adapting additional source content.
- T-6A Checklist Study Guide “Hollywood Script,” TRARONTENNOTE 3710, May 2022,
  enclosure (1), printed/PDF pages 25, 32, and 34, was inspected for contextual
  acknowledgement examples. Page 25 uses ROGER for base operations but an
  explicit clearance/runway readback for takeoff; pages 32 and 34 use WILCO for
  reporting/exit instructions. These examples support contextual coaching, not
  substitution for the Fallon drill's five required items. The private
  distilled reference, `sources/scripted_radio/hollywood-script-radio-reference.yaml`,
  retains page references. No additional aircraft or drill is introduced.

Preserve the smallest correct drill: no generic capability registry, scenario
engine, separate instructor/controller services, live Activity switching,
curriculum, dynamic content, scoring framework, history database, live weather,
remote/iOS implementation, DCS relocation, new speech pipeline without evidence,
or distribution/signing work. Keep future wire definitions in their contract
owner and implementation structure in Rio documentation. Do not turn these
acceptance requirements into a parallel issue tracker or a new roadmap item.
