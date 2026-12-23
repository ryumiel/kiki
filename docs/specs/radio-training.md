# Radio Training

**Status:** Rio owns the standalone and paired lesson. Live semantic,
latency and physical qualification require separate evidence.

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

Use the [Activity acceptance cases](radio-training-transition.md#one-writer-per-lesson)
on both paths. An interrupted clearance remains available for replay at the
original attempt. Temporary failures allow retry. Record the separate latency
measurements below.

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
existing Secondary. The Rio lesson reads all six files at the same
authorized commit.
The Training model receives the private rubric under the existing evaluator grant. The
[product test](../../kiki-rio/internal/voice/training_exchange_test.go)
uses a temporary local Git checkout with the shipped files.

`TestTrainingMaterials` uses the shipped lesson files, simulated Git responses,
and synthetic requests. After the common store adopts a revision,
compare the next ordinary search with retries and review in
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

Select Training explicitly on a protected General connection. The
[Training ownership decision](../adr/standalone-training-state-ownership.md)
defines the paired and standalone compositions.
Use the following responsibilities for one active drill:

| Component | Responsibility |
| --- | --- |
| Training model | Choose one action, write the final line, identify any explicit Memory request and assess the new answer in one response. |
| Tower | Speak clearances and in-character retries with Kokoro `am_adam`. |
| Instructor | Speak briefings, help, general reminders, requested review and completion with Kokoro `af_heart`. |
| Rio Training Activity | Select the speaker from the action and stage. Own fixed lesson facts, the scene, attempts and validated progression. |
| Rio Runtime | Own turn identity, task admission, output arbitration, cancellation and measured playback. |

Rio separates the current finalized transcript into lesson input and any
explicit Memory request. Only the lesson input can create an attempt. A
record failure does not resubmit it. The model proposes a final action
and line for the current stage. Training validates the complete decision
before speech. The model generates the words of the clearance and
completion from the pinned lesson. Rio checks the stage, request and
nonempty bounded speech. Reject embedded NUL before retaining a decision.
Each synthesizer enforces its own input limits. Training does no platform
preflight. Rio never fills in the words or compares them to
a reference sentence. When repeating a pending instruction, preserve the
accepted content, speaker, speed and original attempt. A clarification cannot advance the lesson. Verified full playback applies
only to the corresponding reservation.

Use one Training decision for each finalized turn that needs a model.
No preliminary classifier, keyword filter, separate grader or Instructor
handoff is needed. Only explicit review and Memory requests use tool continuations. Training owns the pinned lesson, role context,
attempt and private assessment. Rio's [Memory path](rio-memory-sources.md) owns lookup,
citation verification, edit targets, saves, synchronization and permissions.
When the answer and a separate lookup are clear, process the answer once
while the request and required materials remain valid. Lookup failure
does not invalidate the answer. Common Memory validates the arguments
and permissions. Ambiguous input still needs clarification, and writes
retain their existing order and cancellation rules.
The Activity adapter translates model requests and results. Realtime
uses a standalone function call. Activity proposes the tool and arguments
as fields of the structured decision and waits for the shared result. Rio handles
synthesis, cancellation, delivery and playback confirmation under the
same voice and withdrawal rules as other Activities. [Published answers](shared-rio-conversation.md#conversation-voice-and-activities)
stay readable across a handoff without restoring a lesson or its audio.

Validate the lesson action independently of the optional assessment. A
missing, invalid or disagreeing assessment cannot block public speech, change the
scene or overwrite a newer attempt. Requested review distinguishes
pending or unavailable assessment from an assessed result.
Retain the associated transcript and original stage with the latest attempt
in the lesson job. Every first decision excludes previous transcripts and
assessment summaries, including the decision immediately after review.
For an explicit request for feedback on the last attempt, the model selects
the read-only `training_review` tool with no arguments. Rio reads the latest
attempt in the current lesson once. Only the same model's explanation request
receives the original stage, stored status, supported improvements and any
brevity advice. The advice never affects status or progression. Distinguish
no attempt, unclear speech, a pending assessment and an unavailable result.
Return only spoken guidance. Never quote or reassess the original answer.
The explanation offers no tools and cannot authorize Memory, create an attempt
or change progress. Reject invalid proposals and stale results under the
original request and lesson lifetime. Judge
a new answer from the current utterance and stage. Explain all supported
improvements using the fixed lesson values. A status without items cannot
justify a specific correction.
Model context must stay within its bounded size. Remove redundant history first and explicitly identify any capacity-omitted
evidence as unavailable. Never silently truncate an attempt into a different
claim or lose the current request.

Only one speaker may play at a time. The selected action determines the
speaker. Rio sends only the validated line to the common synthesis path.
The model can use the approved coaching and assessment instructions together.
They remain private to the lesson. The audio backend never rewrites a line.

Keep routing and internal assessment reasons out of public
speech and transcripts. A normal radio exchange uses the tower voice and
in-character clarification or clearance. The Instructor provides briefings, help,
explanations and requested review; it does not narrate a field checklist during
ordinary exchanges. Detailed feedback is appropriate when explicitly requested.

If a selected voice is missing, invalid or fails synthesis, report the
failure visibly. Never substitute the other speaker or credit playback.
Verify both voices using the same sentence and compare their PCM. Confirm
speaker selection, failure, interruption and handoff on each product route.
Record which platforms ran the test and which received source review only.
On Windows check both speakers on a normal line, “Certain.” and “Call the
tower.” in isolation. Distinguish unsupported phones before inference,
native inference exceptions and finite peaks above PCM full scale. Reject
non-finite samples and silence. Exercise each speaker twice and both orders
of switching speakers. Stop on a native exception and retain the failed
turn and unattempted inputs separately. A short successful run cannot
establish that a previous native exception was fixed.
Model speech remains probabilistic; playback completion does not prove semantic
accuracy. Local model assets may need a one-time download, independent of the
checked-in lesson content.

To switch activities on the protected connection, End the current activity,
then select and Start the next one. An ordinary return to General can
keep the current voice operation. Start voice again if it ended. A media pause or handoff
preserves the drill even if the starting client leaves. A new Rio job
requires a fresh selection and briefing.

1. **Prepare and hear the brief.** Start opens a fresh drill without speaking
   or opening the microphone. PTT “Begin the drill” requests the lesson brief.
   Empty or rejected input produces no response. Before the brief finishes,
   an ordinary turn requests the brief and is not graded, even if it sounds
   like an initial call. Help or review receives only its requested response.
2. **Make the initial call.** Require recipient, callsign, holding-short
   position and runway, and readiness for departure. Accept “Fallon Tower,”
   “ready for departure,” and “ready for takeoff.” A definite omission of recipient, callsign, holding position or runway
   requires `correct_error` and `needs_practice`. Include the missing facts
   and any omitted readiness statement in the correction. An otherwise complete call
   with only “request departure” needs clarification, not an error verdict:
   ask for readiness wording in a complete call and record `unclear` for
   that attempt. It stays at this step and
   follows the uncertainty rules below. Request wording alongside explicit
   readiness is harmless. An accepted call receives the complete lesson clearance.
3. **Read back and retry.** After the complete clearance is heard, evaluate
   all five required items. Correct a missing or wrong item and ask for the
   whole readback again. Keep the same clearance throughout retries.
4. **Finish.** An accepted readback receives natural confirmation that the
   readback is correct and the drill is complete.
   Remain available for requested review or End; do not start another drill
   or drift into General chat. To repeat, End the drill, select and Start
   Training again, Start voice and request the brief.

Help can explain an instruction or repeat an individual value. A request for the entire instruction follows the replay rule below. Review describes the
latest attempt using only supported feedback and relevant expected values. An unclear attempt is “not evaluated,” never an earlier result reused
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
need clarification. The Training model may recognize equivalent wording beyond the lesson examples when the current utterance conveys the required content. An unambiguously different value is incorrect; negation is
not an affirmative clearance.

### Private assessment and review

Bind the assessment from the same decision to the submitted answer and its
original stage. Never assess a standalone request for help, repetition or
review. Explain the stored verdict and supported items without regrading.
An uncertain answer differs from a request to hear the prompt again. The advisory
status is `correct`, `needs_practice` or `unclear`. Improvement items are
optional and may be multiple. Preserve a valid status even if details are
absent or unusable. Only `needs_practice` can supply improvements. Keep each
applicable item once and omit contradictions and unsupported specifics.
With no supported item, give general practice advice without inventing an
error. Distinguish an unclear attempt from pending or unavailable assessment.
Invalid status or model failure means unavailable. Assessment cannot authorize
tools, change progression or delay the public response.

### Coaching

Evaluate uncertainty before missing or wrong content. For an unclear current
attempt, ask naturally for clarification, record no learner error, and retain
the stage. Repeated uncertainty should lead to a slow repeat of the brief or
clearance appropriate to the stage. The coach uses the current utterance and
stage for help. The previous attempt summary is only for requested review.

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

The Rio Training Activity keeps the fixed lesson and scenario state.
The model proposes a transition and may include a private assessment.
Rio validates the action and playback independently of the assessment. The model cannot replace lesson facts,
skip an unheard prompt, or complete outside the readback stage. Known
unintelligible capture cannot be assessed as an attempt. Questions, help and
review cannot earn scenario progression. Lifecycle validation does not prove
model semantic correctness. Evidence identifies the current finalized turn;
duplicate, stale, partial or unassociated evidence cannot mutate state.

The common Activity path owns request cancellation, model deadlines and
playback validation. Reject stale results and incomplete lines. Briefing,
review and help use the pinned Instructor guidance. Review uses the latest
attempt and its available private result. A new lesson inherits neither.

Natural coaching and model-led progression are probabilistic: the Host does not
prove semantic correctness of free coaching or its agreement with the chosen
action. Instructions constrain it to lesson facts and require current-turn
assessment, but can still be misinterpreted. Validate these behaviors with live
model cases, including disagreements with expected facts and learner attempts to change
the lesson or award a pass. Structural fixtures establish lifecycle enforcement,
not model reliability. No generated dialogue grants DCS authority.

## RT-04 — Interruption and recovery

Reuse the native voice lifecycle for PTT, media, retirement, and cleanup.
Training adds only the following drill behavior:

The brief and clearance must finish measured audible playback before the next
learner transmission can be graded. Each authorized delivery or repeat has a
60-second deadline to finish that playback. Text/tool-only completion does not
satisfy it. Missing or incomplete audio at the deadline visibly fails the
operation. Preserve the stage for retry without assigning a learner error.

- The common Rio speech path reports synthesis failure before playback.
  A failed initial or repeated line earns no playback credit and does not
  remain pending. Keep the stage and existing assessment. A new explicit
  request may generate a different response at that stage. Do not call the
  model again automatically, reassess the failed output or switch speakers.
  Help and review failures leave other pending instructions intact. Cancellation,
  device changes, withdrawal, End and stale results retain their own handling.
- Interrupting playback of a synthesized brief or clearance leaves it pending.
  The next ordinary PTT turn requests its complete repeat and is not graded.
  Help/review instead receives its requested response and leaves the prompt
  pending. Retired audio never resumes.
- The single model decision uses `replay` for a request to hear the whole
  instruction again and prepares a general reminder in the same response.
  Use `coach` for help, individual values and explanations. The model
  receives no playback state. At execution Rio checks the current lesson
  with `Job.Pending`. With an unfinished instruction, bind its original
  decision to this request through `Input` and `Repeat`. Only verified full
  playback advances once. Otherwise speak the reminder without an attempt,
  assessment or progress. Neither path needs a second model call.
- Interrupting a correction permits a fresh full retry with the same facts.
  Completion speech must finish full validation and measured playback
  before committing completion. Interruption before that leaves readback active;
  an already committed completion remains available for review.
- Activity End, conversation restart, job termination, confirmed withdrawal
  of required instructions and Rio restart cancel the drill. Ignore late
  model and playback results. Private assessment failure leaves public speech
  available. Temporary model or speech failure permits retry.
- Voice loss retires the current delivery. Select voice explicitly to resume
  after all devices depart. A new request uses a fresh reservation.

Keep attempt findings and progress only for the active drill. Do not add stored
recordings, learner profiles, or persistent training history.

## RT-05 — Requirements to resolve before delivery

| Requirement | Current gap and ownership |
| --- | --- |
| Run without Core or DCS | Rio must avoid Core resources, authentication, token lookup, and reconnect attempts. Provider authentication is still required; its failure cannot fall back to Core. |
| Identify Training accurately | A protected connection displays the selected Flight Training activity. Start requires authorized local materials and a supported Rio provider. Unknown modes and incompatible peers fail before media. |
| Interpret the current response reliably | The provider boundary carries committed operation/utterance/authority identity. The Training adapter must prove exact input-item and response association; fixture proof does not qualify the live service. |
| Deliver associated coaching | Verify structured model decisions, lifecycle guards, fixed lesson data, streaming response identity and interruption history. Evaluate spoken semantics with live cases; do not claim a deterministic semantic guarantee. |
| Remain isolated | DCS tools must be unavailable and unexpected proposals rejected before dispatch, even with Core running. Preserve General/DCS behavior and native peer compatibility checks. |

Exact interface definitions belong in the
[contract registry](../../contracts/README.md). This spec does not authorize or
implement schema changes. Content representation and code organization belong
to implementation. The drill uses one Training model and two local voices.

## RT-06 — Desktop radio response latency

The generic client Activity model-audio probe can be rerun from `kiki-rio`.
Set `KIKI_VERIFY_ACTIVITY_MODEL_AUDIO=1` and use the usual private
`RIO_CODEX_AUTH_PATH` selector, then run
`go test ./internal/voice -run '^TestLiveClientActivityModelAudio$' -v -count=1`.
The probe uses a fictional civilian radio lesson and checks generated audio
for briefing, help, review and continuation after deletion of unplayed
output. It drains PCM in software. For the actual Fallon lesson use the
[protected desktop driver](../../kiki-rio/README.md#measure-reply-pcm-arrival).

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
| Initial call | Complete calls using either accepted readiness phrase receive the complete lesson clearance. Independently missing/wrong recipient, callsign, position, runway/side, or intent is corrected; combined failures receive a useful correction under RT-03. |
| Departure ambiguity | Otherwise complete “request departure” needs clarification without an error or clearance. A complete readiness retry advances; request wording plus readiness also advances. |
| Complete readback | All five items, including reordered content and listed equivalents, complete the drill. Wind and controller wording are optional. |
| Correction and retry | Independently omit or change each required item. Correct missing/wrong content and require a full retry; a retry still missing another item cannot pass. Explicit within-turn corrections use the corrected value. |
| Uncertainty | Ambiguous/conflicting evidence and unsupported possibly equivalent wording receive clarification, never partial grading. Repeated uncertainty leads to a slow stage-appropriate repeat. The model can accept equivalent wording that conveys all required facts. |
| Acknowledgements and courtesy | Check acknowledgement alone, alongside full content, and after completion. Acknowledgement wording alone never blocks progress; required-content and uncertainty rules still apply. A clear “good morning” gets exactly one advisory on requested review, without blocking completion. |
| Help and review | No-attempt review is explicit. Later review describes only the latest attempt, including pending, unavailable or not-evaluated uncertainty. Help can repeat individual values or explain the expected call. A full replay follows RT-04 and earns credit only for verified playback of a pending instruction. Lesson information names the Fallon exercise and its training-only status. Unsupported requests remind the learner to continue or End. Help, review and lesson information do not grade, advance or consume pending prompts. |
| Synthesis failure | Fail initial synthesis and replay synthesis in each product mode. Require a visible failure and a fresh response on the next explicit request at the same stage. Reject late receipts and advance only once after full verified playback. Contrast interruption of playable speech. |
| Audible prompts | Text/tool-only completion or incomplete audio cannot enable grading. Without complete measured playback within 60 seconds of delivery authorization, fail visibly and allow retry; no learner error. |
| Interruptions | Interrupted brief/clearance must be repeated before grading. Review can precede that repeat. Interrupted corrections allow retries; completion requires the full validated response and measured playback before completing the scene. Retired output never resumes. |
| End and loss | End discards the drill. Reconnect after voice loss and repeat in the same lesson. Verify that a new Rio job starts empty. |
| Finalized input | Revise words, numbers or negation during PTT. Only the current finalized turn triggers a Training decision. Reject stale turns and late audio after interruption or End. |
| Clarification | Withhold the final decision. No provisional speech or credit is allowed. |
| Generated dialogue | Use a card with no scripted lines in both product modes. Accept different phrasings of the same facts. Withhold the final decision, use the wrong action for the stage or return blank speech. None earns credit. Verify that only completed playback of the current valid decision advances once. |
| Playback credit | Deliver a briefing through the common output path. Verify that a prefix, a missing terminal or a receipt for a retired reservation cannot advance the scene. |
| Private assessment | Omit or corrupt the assessment in an otherwise valid response and verify that tower dialogue still plays. Late results cannot overwrite a newer attempt or scene. |
| Activity change | End Training and select and Start another available activity on the same protected connection. Check continued voice when available and Start voice again after operation loss. After job End or Rio restart, verify a fresh drill with no restored progress. |
| Evidence failure | Duplicate/stale/unassociated evidence has no effect. Native response/media deadlines apply; an invalid action fails the response without progression, while invalid private assessment is unavailable and cannot veto valid tower output. |
| Authorized output | Unassociated decisions, illegal progression, retired output and premature progression are rejected. Streaming speech is model-authored and requires live semantic evaluation; fixed lesson data cannot be changed by tools. DCS proposals cannot dispatch an action. Inject DCS proposals with an authenticated Core reachable (or an equivalent dispatch spy); verify rejection before the Core path and zero Core connection/resource attempts. |
| Local operation | With Core, its token file, and DCS absent, valid provider credentials allow truthful Training readiness. Missing provider credentials fail visibly. General/DCS and peer-mismatch behavior remain intact. |

Use deterministic fixtures to inject valid and invalid stage actions with
conflicting private assessments in both directions. Include malformed and
missing assessment details. Verify that only a valid action with the required
playback can advance the lesson. Compare live decisions against independently
specified facts for equivalent wording, negation, incomplete numbers and each
field independently missing or wrong. Verify natural help/review,
current-turn isolation, cancellation during coaching, malformed decisions, and
late results through the actual Rio/native-client integration. Check the lesson
policy and current scene supplied on each Training request. Check review
after completion and a fresh start after End.
Confirm that private reasoning cannot leak and that missing or contradictory
assessment details cannot block tower output or change the scene. Reject
failed or stale synthesis without granting playback credit.

For assessment comparisons, request review immediately after each attempt
on both builds with the same recording, stage, lesson and model settings.
Include correct, missing, wrong, multiple-error and ambiguous attempts.
Compare valid status coverage separately from expected verdicts and spoken
feedback. Record accurate corrections, false accusations, omissions, pending
results, failures, recognition differences and incomparable cases. Retain
no private model output in qualification records.

Run live model
cases for semantic correctness, natural explanations, equivalent wording outside
the lesson examples, missing/wrong content, uncertainty and hostile learner
requests. Model quality results are observations, not deterministic guarantees.

### Merge acceptance

Review two independent results alongside required CI, repository checks
and automated lifecycle and integration coverage.

**Teaching quality.** Use the actual model with the fixed final transcripts
from the 16, 15 and 14 recorded turns. Preserve their order, lesson resets,
expected stages and facts. Pin the material and model settings. Use simulated
synthesis and playback receipts without CUDA or device output. Inspect the
public reply, original attempt and resulting stage together. A single error
needs the right correction. For combined errors, check for useful guidance
and a full retry under RT-03. Record missing necessary guidance, false
accusations, incorrect clearance or completion and undeserved progress as
defects. Distinguish an example from an accusation. Check review against
the saved attempt without regrading. Report internal finding order, wording
and exact set agreement as diagnostics. Differences alone do not block
merge. Retain failures, stage drift, interruptions and unrun turns in the
planned population. Never publish private assessment content.

Verify in both products that ordinary calls, retries, help and replay do
not read the prior attempt. Compare a call after review with the same call
after an error. Verify one lookup and one explanation on explicit review,
including no prior attempt. Exercise malformed proposals, cancellation,
End and replacement during explanation. Check that later model inputs
carry no review result.
Count tools and model requests separately for ordinary speech and review.
At a fixed stage and final transcript, compare the same turn with no prior
attempt, a correct one and one needing practice. Include review, replay,
an explicit retry and radio speech. A scripted decision verifies the input
and state transition but cannot establish semantic accuracy.
Record recognition, intent, tool calls,
assessments and verified transitions per turn. Define expected facts before
measurement. Check callsign, runway number and side, wind, takeoff permission,
heading, frequency and timing where applicable. Count omissions, substitutions,
unsupported additions and premature clearances separately. Distinguish
played transcript evidence from an independent check of the audio content.
Missing observations remain unknown. Report sample counts,
timeouts, failures and condition differences. Compare timing only for
equivalent correct responses, keeping other observations visible.

**Windows CUDA stability.** Use a separate, bounded synthesis run with no
model service, credentials or audio device. Exercise both voices repeatedly
and in alternation, multiple chunks, idle gaps and per-turn open, inference
and teardown. Include known problem inputs and identify substitutes for
unknown interrupted lines. Record phase boundaries, per-turn results and
the limits of reproduction. On the first access violation stop all testing,
preserve sanitized evidence, investigate and block merge. Never retry
automatically. If the planned run finishes without recurrence, link a
follow-up issue covering prior crashes and remaining uncertainty. This
does not prove resolution. An unknown cause alone then does not block merge.

Independent review checks both results, the follow-up link when applicable,
and playback, cancellation and handoff coverage in both products. Existing
physical timings remain evidence for their measured build and conditions.
No full physical audio rerun or fresh device timing is required for merge.
Keep model response time, CUDA synthesis time and physical route timings
separate. Compare only matching inputs, conditions and measurement endpoints.

### Route timing evidence

For standalone Rio v4 qualification, use the protected profile and a native
Frontend connected to Rio. Drive representative exchanges with prepared PCM over the real
CLI listener. On the client clock, measure from sending
`utterance_end` to receiving the first reply `output_audio` PCM. Report first PCM
receipt separately from desktop playback. Use the socket read that
completes the first accepted audio frame. Record decoding and playback
admission completion separately. Compare earlier admission measurements
only with the same endpoint.

For the Frontend v4 cutover, exercise representative exchanges through the
desktop release handler and the actual output path. A test input may trigger
release. Measure until the output callback first hands non-silent samples from
that reply to the device. Record the measurements and investigate slow responses.

Reserve the full RT-06 cohort for regression investigations or formal performance
qualification. Neither port requires the cohort as a routine merge gate.

### Release qualification

**Historical result:** The original hosted composition passed the physical Mac journey.
GitHub [physical qualification evidence](https://github.com/ryumiel/kiki/issues/351#issuecomment-6331023186)
records the configuration and accepted observations;
[implementation and automated/live evidence](https://github.com/ryumiel/kiki/pull/352)
cover the accompanying runtime requirements. The native-client UI follow-through
is tracked separately in [#353](https://github.com/ryumiel/kiki/issues/353) and does
not alter that historical result. The protected Rio composition
requires its own physical release qualification.

Before any release that offers Training, the release owner must qualify one
physical Mac journey with the authenticated Training model
and both MLX voices:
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
[Rio Training Activity](../../kiki-rio/internal/voice/training_activity.go)
provides role inputs to the common model and speech adapters. The
[lesson](../../kiki-rio/internal/training/lesson.go) owns scenario state.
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
