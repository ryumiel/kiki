# Radio Training

**Status:** First local Fallon drill delivered. Physical qualification for
the protected native-owner composition is pending.

## Purpose and scope

Provide one short Mac-local naval radio exercise for Kiki's F-14 audience:
hear the situation, make a departure call, listen to the clearance, read it
back, receive useful feedback, retry, and finish. The exercise works without
Core or DCS. It teaches communication, not aircraft operation or current
real-world airport procedures.

The [Fallon lesson card](radio-training-fallon-departure.md) owns the complete
lesson, fixed facts, model exchange, and coaching examples. This specification
owns the minimum application requirements and how to verify them. There is one
lesson, no scenario picker, scoring system, progress history, or curriculum.

Reuse the [General voice baseline](general-voice-chat.md) and
[native voice lifecycle](native-client-voice-session.md). The
[Activity authorization decision](../adr/activity-capability-and-client-boundaries.md)
owns the prohibition on DCS dispatch.
A specification alone does not deliver working Training.

### Which implementation to verify

Standalone and paired clients still use the native owner. Its early
clarification behavior, media deadlines and drill retirement rules describe
the shipping paths. Both switch together in [12-E](https://github.com/ryumiel/kiki/issues/1288).

For the staged Rio implementation, use the [Activity acceptance cases](radio-training-transition.md#one-writer-per-lesson).
An interrupted clearance remains available for replay at the original
attempt. The learner can retry after a temporary failure. Neither early
speech nor restarting the drill after a timeout is a cutover requirement.
Retain the lesson semantics and the separate latency measurements below.

## RT-01 — Self-contained lesson

The checked-in lesson and this spec must be sufficient to study, implement,
and evaluate the drill. Make the lesson available locally during Training;
no external manual, sibling checkout, or content download is required.
External sources provide maintainer evidence, not hidden lesson requirements.
Changes to the fixed facts require an explicit update to the local materials.

The [Rio distribution and grant procedure](../../kiki-rio/README.md#local-fallon-materials)
packages this card as ordinary lesson material alongside the curriculum
and required [role documents](radio-training-transition.md#lesson-inputs-and-review).
Installation supplies files only. The operator incorporates them into an
existing Secondary. The staged Rio lesson reads all six files at the same
authorized commit.
Only the evaluator receives the private rubric. The native drill remains
the product path until [cutover](radio-training-transition.md#product-cutover-for-12-e).

`TestTrainingMaterials` uses the shipped lesson files, simulated Git responses,
and synthetic requests. After the common store adopts a revision,
compare the next ordinary search with retries and delayed evaluation in
the previous lesson. Check a fresh start against the new revision, then
remove a requirement and confirm that only the next start fails. Disabling
the source or withdrawing permission must cancel active work. This check
starts at local revision adoption and does not exercise remote transfer,
live playback or the macOS build.

Issue the lesson's complete clearance, including wind and the instruction to
contact Departure after departure. Require its five checklist items in one
readback. Wind, controller name, and the word “Departure” are not additional
required items. Never change the clearance to match a learner's answer.

## RT-02 — Minimal training experience

Select Training explicitly through a paired General connection. The
[Training ownership decision](../adr/standalone-training-state-ownership.md)
defines the paired and standalone compositions.
Use the following responsibilities for one active drill:

| Component | Responsibility |
| --- | --- |
| Scenario Director | Propose the next action and speaker from the current scene and generate tower dialogue. |
| Flight Instructor | Stream the briefing and requested coaching using the current scene and retained lesson context. |
| Assessor | Evaluate the associated attempt privately without gating tower dialogue. |
| Role Voice Provider | Synthesize the Director's radio dialogue with a stable role voice. MLX Audio is the initial Mac-local backend. |
| Native Training owner | Own fixed lesson facts, the scene, attempts and validated progression. |
| Rio Runtime | Own turn identity, task admission, output arbitration, cancellation and measured playback. |

The native owner sends the Director the finalized transcript from Rio's
current `turn` fact, together with the stage, pending prompt, lesson policy,
approved lines and recent dialogue. Provisional transcription during PTT
cannot trigger a Director request. Treat the transcript as untrusted input.
The owner checks the proposed action against the current scene and turn.
Rio checks task and media identity and arbitrates the public output.

- **Clarification.** With incremental output, the owner may send a complete
  phrase from a streamed `clarify` response to Role Voice for synthesis and
  playback while the Director continues. The final action and `slow` flag
  must match and the text must begin with that phrase. A contradiction
  retires the drill and cancels remaining audio without granting credit.
- **Clearance and completion.** The owner checks the entire response against
  the approved line before sending any text to Role Voice.
- **Briefing and coaching.** The `brief` and `instructor` actions use the
  Instructor's separate streaming model-audio path.

A generated phrase or finished stream alone earns no credit. The owner
requires a valid final result and a Rio-validated playback receipt matching
the current reservation before marking a prompt heard or advancing the drill.

After speech admission the owner can request a private Assessor result for a
pending attempt using its finalized transcript and original stage. The
Director proceeds independently of the Assessor. A delayed,
rejected or disagreeing advisory cannot block public speech, change the
scene or overwrite a newer attempt. Requested review distinguishes
pending or unavailable assessment from an assessed result.
Retain the associated transcript and original stage with the latest attempt
so intervening help preserves the evidence needed for review.
Model context must stay within its bounded size. Remove redundant history first and explicitly identify any capacity-omitted
evidence as unavailable. Never silently truncate an attempt into a different
claim or lose the current request.

Only one speaker may play at a time. Private assessment requests text only.
Rio keeps the private task separate from authorized public speech.

Keep routing, reference findings and internal assessment reasons out of public
speech and transcripts. A normal radio exchange uses the tower voice and
in-character clarification or clearance. The Instructor provides briefings, help,
explanations and requested review; it does not narrate a field checklist during
ordinary exchanges. Detailed feedback is appropriate when explicitly requested.

If the role voice backend fails, report the failure visibly. Never substitute
the Instructor voice.
Model speech remains probabilistic; playback completion does not prove semantic
accuracy. Local model assets may need a one-time download, independent of the
checked-in lesson content.

To switch activities on the protected connection, End the current activity,
then select and Start the next one. This retires the previous media operation.
Start voice separately. Rio can stay running. A media pause or handoff
preserves the drill while the owner remains attached. After a Rio restart
or owner loss, reconnect, select Training and Start a fresh drill.

1. **Prepare and hear the brief.** Start opens a fresh drill without speaking
   or opening the microphone. PTT “Begin the drill” requests the lesson brief.
   Empty or rejected input produces no response. Before the brief finishes,
   an ordinary turn requests the brief and is not graded, even if it sounds
   like an initial call. Help or review receives only its requested response.
2. **Make the initial call.** Require recipient, callsign, holding-short
   position and runway, and readiness for departure. Accept “Fallon Tower,”
   “ready for departure,” and “ready for takeoff.” An otherwise complete call
   with only “request departure” needs clarification, not an error verdict:
   ask for readiness wording in a complete call. It stays at this step and
   follows the uncertainty rules below. Request wording alongside explicit
   readiness is harmless. An accepted call receives the fixed clearance.
3. **Read back and retry.** After the complete clearance is heard, evaluate
   all five required items. Correct a missing or wrong item and ask for the
   whole readback again. Keep the same clearance throughout retries.
4. **Finish.** An accepted readback receives natural confirmation that the
   readback is correct and the drill is complete.
   Remain available for requested review or End; do not start another drill
   or drift into General chat. To repeat, End the drill, select and Start
   Training again, Start voice and request the brief.

Help can repeat the brief, clearance, or expected line. Review describes the
latest attempt's matched, missing, and incorrect items, including expected
values. An unclear attempt is “not evaluated,” never an earlier result reused
as the current one. Before any attempt, explain that none has been evaluated yet. Help,
review, and lesson-information requests are not graded and do not advance the
drill or consume a pending prompt. Lesson information identifies this exercise
and its training-only status. Unsupported requests receive a brief reminder to
continue the drill or End; they cannot change facts or cause aircraft actions.

## RT-03 — Fair and consistent feedback

### Required content

Compare meaning rather than exact scripts. Accept reordered readbacks, case
and punctuation differences, and the following spoken equivalents:

| Item | Accepted equivalent content | Not equivalent |
| --- | --- | --- |
| Callsign | Gunfighter One One; Gunfighter 11; Gunfighter eleven | One One alone; another callsign |
| Runway | Runway three one left; runway thirty-one left; runway 31L | 31 without side; 31 Right; 13 Left |
| Takeoff | Cleared for takeoff; cleared takeoff; cleared to take off | Ready for takeoff; roger/wilco alone; not cleared for takeoff |
| Heading | Heading zero four zero; heading oh four oh; heading 040; heading forty | Heading 400; 140; digits without enough context to identify heading |
| Frequency | Frequency/Departure three six zero point two; 360.2; three sixty decimal two | 360.3; 360 without the fractional part |


Use only the current completed PTT attempt; never fill gaps from the brief,
expected answer, or earlier attempts. An explicit within-turn correction such
as “050, correction, 040” replaces the earlier value. Conflicting values without
correction, ambiguous number roles, or unresolved meaning
need clarification. The Director and Flight Instructor may recognize equivalent wording beyond the reference
checker's supported patterns when the current utterance conveys the required content. An unambiguously different value is incorrect; negation is
not an affirmative clearance.

### Coaching

Evaluate uncertainty before missing or wrong content. For an unclear current
attempt, ask naturally for clarification, record no learner error, and retain
the stage. Repeated uncertainty should lead to a slow repeat of the brief or
clearance appropriate to the stage. The coach uses recent conversation and the
latest assessment to choose useful help; there is no deterministic retry counter.

For clear attempts, identify missing or wrong items and choose a concise,
useful correction. The coach may explain the reason, ask a guiding question,
or supply expected content, then request a complete retry. Requested review can explain all findings. Never accumulate
partial credit across attempts. The lesson provides concrete feedback examples.

Coach ROGER/WILCO by context, including “roger that” and “will do”:

- Alone, they do not replace a required initial call or readback. Correct the
  missing content, without calling the acknowledgement word wrong.
- Alongside complete required content, they do not prevent success or attract
  an advisory merely for being present.
- After completion, they require no grading or new readback.

Courtesy does not block success. “Good morning” receives one nonblocking
brevity advisory on requested review, as illustrated in the lesson. No other
filler requires a brevity finding. Unclear speech takes precedence over any
advisory. There are no numerical scores or escalating penalty levels.

### Trustworthy results

The native owner keeps the fixed lesson and scenario state. The Director
proposes transitions. The Assessor evaluates individual attempts privately.
Deterministic checks supply advisory reference
findings, not a veto or automatic pass. Neither model can replace lesson facts,
skip an unheard prompt, or complete outside the readback stage. Known
unintelligible capture cannot be assessed as an attempt. Questions, help and
review cannot earn scenario progression. Lifecycle validation does not prove
model semantic correctness. Evidence identifies the current finalized turn;
duplicate, stale, partial or unassociated evidence cannot mutate state.

Existing native response and media deadlines govern every public response.
Only current operation and finalized turn identity can authorize a Director
result. Duplicate or stale results cannot mutate state. A malformed or illegal
Director action fails the operation visibly, without automatic model repair.
Before early admission it produces no playback; after admission it cancels
remaining audio without treating the heard prefix as a successful response. It is a system failure, not a learner error. A malformed private
assessment instead becomes unavailable evidence and cannot stop valid tower
behavior. The Host retains no hidden retry that can replay an obsolete turn.

Advisory evidence is computed from the finalized shared transcript, which remains
a recognition result rather than verified ground truth. Exact digital silence is marked
unusable by the Host. It cannot become an assessed attempt even if the model
invents words. Background noise and recognition ambiguity still require model
judgment. Pilot words may be displayed as pilot transcript; private tool payloads,
reference findings and internal reasons must not be displayed as dialogue.

Instructor output uses associated provider identities; role output uses separate
Host-local identities through the same native playback accounting. Local role item
IDs must never be sent to the Instructor provider for history truncation. Only
measured complete playback enters heard-history. An interrupted role utterance is
marked interrupted without claiming that its full text was heard. Lifecycle and
media checks cannot guarantee semantic alignment between speech and a structured
progression decision.

The native owner keeps a logical Instructor session for each Training
incarnation across media handoffs. Each Instructor request uses the current
scene, stage, pending prompt, latest attempt and bounded heard history.
The provider retains fully played Instructor turns. The native context supplies
Tower dialogue and interruption facts.
Help and review leave stage and pending work intact. A briefing earns credit
only after the valid generated terminal and exact playback receipt. End or
owner loss retires the session. Instructor audio requires negotiated OpenAI
model-audio support.

Natural coaching and model-led progression are probabilistic: the Host does not
prove semantic correctness of free coaching or its agreement with the chosen
action. Instructions constrain it to lesson facts and require current-turn
assessment, but can still be misinterpreted. Validate these behaviors with live
model cases, including reference disagreements and learner attempts to change
the lesson or award a pass. Structural fixtures establish lifecycle enforcement,
not model reliability. No generated dialogue grants DCS authority.

## RT-04 — Interruption and recovery

Reuse the native voice lifecycle for PTT, media, retirement, and cleanup.
Training adds only the following drill behavior:

The brief and clearance must finish measured audible playback before the next
learner transmission can be graded. Each authorized delivery or repeat has a
60-second deadline to finish that playback. Text/tool-only completion does not
satisfy it. Missing or incomplete audio at the deadline visibly fails the
operation and discards the drill; recovery requires explicit Start, without a
learner error. Deliberate interruption retires that delivery and follows the
pending-prompt rules below instead.

- Interrupting an unfinished brief or clearance leaves that prompt pending.
  The next ordinary PTT turn requests its complete repeat and is not graded.
  Help/review instead receives its requested response and leaves the prompt
  pending; help may explicitly request the repeat. Retired audio never resumes.
- Interrupting a correction permits a fresh full retry with the same facts.
  Completion speech must finish full validation and measured playback
  before committing completion. Interruption before that leaves readback active;
  an already committed completion remains available for review.
- End immediately stops media and revokes drill authority. Owner loss,
  failure of a required dialogue/media service, or Rio restart also abandons
  the drill. Private assessment failure only marks its evidence
  unavailable and does not revoke otherwise valid tower output. On retirement,
  cancel Director requests, local synthesis and Instructor speech. Recheck
  turn authority after every asynchronous result. Late audio, text or
  interpretations cannot restore it. Recovery requires a fresh drill and a
  new PTT brief request, with no saved attempts or completion.
- On Apple Silicon, a fresh owner admission does not wait for the previous
  synthesis. The successor waits for the role lease when it requests output,
  within the current output deadline. End or owner loss cancels the new
  request. If required role speech fails or misses its deadline, retire the
  drill and report the failure. See the
  [Training setup](../../kiki-rio/README.md#fallon-training).

Keep attempt findings and progress only for the active drill. Do not add stored
recordings, learner profiles, or persistent training history.

## RT-05 — Requirements to resolve before delivery

| Requirement | Current gap and ownership |
| --- | --- |
| Run without Core or DCS | Rio must avoid Core resources, authentication, token lookup, and reconnect attempts. Provider authentication is still required; its failure cannot fall back to Core. |
| Identify Training accurately | A protected connection displays the selected Flight Training activity. Start requires a protected native Training owner. Unknown modes and incompatible peers fail before media. |
| Interpret the current response reliably | The provider boundary carries committed operation/utterance/authority identity. The Training adapter must prove exact input-item and response association; fixture proof does not qualify the live service. |
| Deliver associated coaching | Verify structured model decisions, lifecycle guards, fixed lesson data, streaming response identity and interruption history. Evaluate spoken semantics with live cases; do not claim a deterministic semantic guarantee. |
| Remain isolated | DCS tools must be unavailable and unexpected proposals rejected before dispatch, even with Core running. Preserve General/DCS behavior and native peer compatibility checks. |

Exact interface definitions belong in the
[contract registry](../../contracts/README.md). This spec does not authorize or
implement schema changes. Content representation and code organization belong
to implementation. This drill uses a bounded Scenario Director and Role Voice
Provider; it does not require a generic scenario engine or additional curriculum.

## RT-06 — Desktop radio response latency

The isolated live Instructor semantic probe can be rerun from `kiki-rio`.
Set `KIKI_VERIFY_ACTIVITY_MODEL_AUDIO=1` and use the usual private
`RIO_CODEX_AUTH_PATH` selector, then run
`go test ./internal/voice -run '^TestLiveClientActivityModelAudio$' -v -count=1`.
The probe uses a fictional civilian radio lesson and checks generated audio
for briefing, help, review and continuation after deletion of unplayed
output. It drains PCM in software.

For a performance regression investigation or formal desktop qualification,
measure normal tower/radio responses against an empirical p95 of at most 2.5 seconds
from desktop PTT release to first non-silent playback through the desktop output
device. Qualify this against at least 120 predeclared, representative radio turns
using the real desktop transport and output path. Use the nearest-rank percentile;
retain failed turns, missing playback and timeouts in the declared population.
Missing measurements make qualification incomplete rather than improving a
percentile calculated only from successful turns. Report Instructor responses and
deliberate interruption probes separately.

Track first useful instruction separately: an early callsign alone does not count.
Associate task-bearing public speech with the admitted output and measured device
cursor. If only phrase boundaries are known, report observed device-cursor bounds and a
conservative full-phrase-heard upper bound; do not claim an exact instruction-word
onset. Report measurement resolution, sample size, threshold exceedances and cold
or warm service conditions. A finite cohort establishes observed acceptance, not
a guarantee of the service's future tail latency.

Correctness, private advisory grading and cancellation safety remain independent
acceptance requirements. Faster incorrect, stale or unauthorized speech cannot
qualify. Device-accounted timing must be identified as such; synthetic microphone
input does not qualify physical microphone capture or acoustic speaker latency.
Conservative timing upper bounds can establish the threshold only when those
bounds satisfy it. Physical usability qualification remains a release requirement
under the gate below.

## Acceptance and verification

These are requirements for later implementation, not claims of passing runtime
tests. Each named scenario starts fresh or at the stated stage.

| Scenario | Required result |
| --- | --- |
| Start and brief | Activity Start stays silent. Start voice separately. Empty or rejected input has no response. The first ordinary accepted PTT turn requests the brief without grading or skipping it. |
| Initial call | Complete calls using either accepted readiness phrase receive the fixed clearance. Independently missing/wrong recipient, callsign, position, runway/side, or intent is corrected; combined failures receive a useful correction under RT-03. |
| Departure ambiguity | Otherwise complete “request departure” needs clarification without an error or clearance. A complete readiness retry advances; request wording plus readiness also advances. |
| Complete readback | All five items, including reordered content and listed equivalents, complete the drill. Wind and controller wording are optional. |
| Correction and retry | Independently omit or change each required item. Correct missing/wrong content and require a full retry; a retry still missing another item cannot pass. Explicit within-turn corrections use the corrected value. |
| Uncertainty | Ambiguous/conflicting evidence and unsupported possibly equivalent wording receive clarification, never partial grading. Repeated uncertainty leads to a slow stage-appropriate repeat. Equivalent wording the reference checker misses can be accepted by the coach. |
| Acknowledgements and courtesy | Check acknowledgement alone, alongside full content, and after completion. Acknowledgement wording alone never blocks progress; required-content and uncertainty rules still apply. A clear “good morning” gets exactly one advisory on requested review, without blocking completion. |
| Help and review | No-attempt review is explicit. Later review describes only the latest attempt, including pending, unavailable or not-evaluated uncertainty. Help repeats the requested brief, clearance, or expected line; lesson information names the Fallon exercise and its training-only status. Unsupported requests remind the learner to continue or End. These requests do not grade, advance, or consume pending prompts. |
| Audible prompts | Text/tool-only completion or incomplete audio cannot enable grading. Without complete measured playback within 60 seconds of delivery authorization, fail visibly and require a fresh Start; no learner error. |
| Interruptions | Interrupted brief/clearance must be repeated before grading. Review can precede that repeat. Interrupted corrections allow retries; completion requires the full validated response and measured playback before completing the scene. Retired output never resumes. |
| End and loss | End or loss of the owner, Rio or a required dialogue/media service discards the drill and stops late effects. Private assessment failure leaves tower behavior available. Recovery requires Start and a fresh brief request, with no retained attempt. |
| Finalized input | Revise words, numbers or negation during PTT. Only the current finalized turn triggers a Director request. Reject stale turns and late audio after interruption or End. |
| Early clarification | Stall the Director after a valid `clarify` phrase. Allow playback without credit. Contradict the action, `slow` or text prefix and verify visible failure without progression. |
| Fixed dialogue | Withhold the end of a clearance or completion line. Verify no Role Voice request until the entire approved line matches. Reject a mismatch. |
| Playback credit | Stream a briefing via model audio. Verify that a prefix, a missing terminal or a receipt for a retired reservation cannot advance the scene. |
| Private assessment | Stall or reject assessment and verify that tower dialogue still plays. Late results cannot overwrite a newer attempt or scene. |
| Activity change | End Training and select and Start another available activity on the same protected connection. Start voice separately. After owner loss or Rio restart, verify a fresh drill with no restored progress. |
| Evidence failure | Duplicate/stale/unassociated evidence has no effect. Native response/media deadlines apply; invalid Director output fails the operation without progression, while invalid private assessment is unavailable and cannot veto valid tower output. |
| Authorized output | Unassociated decisions, illegal progression, retired output and premature progression are rejected. Streaming speech is model-authored and requires live semantic evaluation; fixed lesson data cannot be changed by tools. DCS proposals cannot dispatch an action. Inject DCS proposals with an authenticated Core reachable (or an equivalent dispatch spy); verify rejection before the Core path and zero Core connection/resource attempts. |
| Local operation | With Core, its token file, and DCS absent, valid provider credentials allow truthful Training readiness. Missing provider credentials fail visibly. General/DCS and peer-mismatch behavior remain intact. |

Use deterministic fixtures for lifecycle enforcement and reference findings,
including accepted/rejected variations, negation, incomplete numbers and each
field independently missing or wrong. Inject model decisions that disagree with
reference findings in both directions and verify that the model decision controls
scenario progression when lifecycle prerequisites hold; private assessment cannot veto it. Verify natural help/review,
current-turn isolation, cancellation during coaching, malformed decisions, and
late results through the actual Rio/native-client integration. Check the lesson
policy, current scene and bounded recent dialogue supplied by the native owner
on each Director request. Verify early clarification playback, persistent
Instructor model-audio history within a drill and a fresh start after End.
Confirm that private model preambles cannot leak and that a stalled or
disagreeing Assessor cannot block tower output or change the scene. Reject
failed or stale synthesis without granting playback credit.

Run live model
cases for semantic correctness, natural explanations, equivalent wording outside
the reference patterns, missing/wrong content, uncertainty and hostile learner
requests. Model quality results are observations, not deterministic guarantees.

### Merge acceptance

For standalone Rio v3 qualification, use the protected profile and a native
Training owner. Drive representative exchanges with prepared PCM over the real
CLI listener. On the client clock, measure from sending
`utterance_end` to receiving the first reply `output_audio` PCM. Report first PCM
receipt separately from desktop playback.

For the Frontend v3 cutover, exercise representative exchanges through the
desktop release handler and the actual output path. A test input may trigger
release. Measure until the output callback first hands non-silent samples from
that reply to the device. Record the measurements and investigate slow responses.
Reserve the full RT-06 cohort for regression investigations or formal performance
qualification. Neither port requires the cohort as a routine merge gate.

The implementation may merge after code review, required CI and repository
validation, automated lifecycle/integration coverage, live semantic evidence
and the applicable route measurement satisfy their requirements. Physical qualification
is not a merge or implementation-issue closure prerequisite. Automated evidence
must retain its measurement limits; merging does not establish physical usability
or complete Training delivery.

### Release qualification

**Historical result:** The original hosted composition passed the physical Mac journey.
GitHub [physical qualification evidence](https://github.com/ryumiel/kiki/issues/351#issuecomment-6331023186)
records the configuration and accepted observations;
[implementation and automated/live evidence](https://github.com/ryumiel/kiki/pull/352)
cover the accompanying runtime requirements. The native-client UI follow-through
is tracked separately in [#353](https://github.com/ryumiel/kiki/issues/353) and does
not alter that historical result. The protected native-owner composition
requires its own physical release qualification.

Before any release that offers Training, the release owner must qualify one
physical Mac journey with the authenticated Flight Instructor,
Scenario Director and MLX role voice:
request the brief, make the call, hear the clearance, receive a correction,
retry successfully, request review, interrupt speech, End, and Start again.
Include deliberately unclear speech, pronunciation of lesson values, slow
repeats, listening quality and acoustic interruption/restart behavior. Record
configuration, audio devices, observed results, and limits in qualification
evidence. Role simulations and
text fixtures do not establish speech recognition quality or physical usability.
Paced recorded input and device-accounted playback likewise do not establish
physical microphone performance, acoustic onset or silence after cancellation.
The release owner must retain the results and limitations in linked release
qualification evidence and keep this gate open until the journey passes. Closing
an implementation issue or merging its PR does not satisfy or waive this gate.

For documentation, walk the lesson without external access and run
`npm run validate:docs`; use repository validation before pushing. Check new
source adaptations against their export restrictions. Implementation and
physical qualification remain necessary before claiming delivery.

## Evidence and agent context

GitHub [General qualification evidence](https://github.com/ryumiel/kiki/pull/347)
supports reuse of the same-Mac media baseline. The
[native Training module](../../crates/kiki-desktop/src/client_training.rs)
owns role inputs and uses the
[native scene](../../crates/kiki-desktop/src/client_training_scene.rs)
for scenario state. Rio runs provider tasks and validates playback facts.
Live and physical qualification remain separate.

### Maintainer source evidence

The training content owner retains these references for attribution and future
adaptation. They are not lesson prerequisites or runtime metadata. Kiki's Git
history tracks changes to the maintained lesson and specification. The source
repository is private: `ryumiel/fighter-radio-comm-training-docs`; paths below
are repository citations requiring maintainer access, not public web links.

- The approved Fallon source card, `scenarios/custom/tower/knfl-tw-l2-0001.yaml`,
  `KNFL-TW-L2-0001`, version `2026.05.26`, was inspected for the selected facts
  and required readback items. This private reference supports the local lesson's adaptation;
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
