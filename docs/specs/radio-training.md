# Radio Training

**Status:** Rio owns the standalone and paired lesson. Live semantic,
latency and physical qualification require separate evidence.

## Purpose and scope

Practice radio calls, ask an instructor about a clearance and try again
without Core or DCS. Kiki supplies the [Fallon lesson card](radio-training-fallon-departure.md)
and coaching instructions. Authors can change the exercise by editing the
[activity definition](rio-memory-sources.md#explicit-activity-definition)
and its Markdown. There is no scenario picker, scoring service or
Training history store. All examples are fictional training traffic.

Reuse the [General voice baseline](general-voice-chat.md) and
[native voice lifecycle](native-client-voice-session.md). The
[Activity authorization decision](../adr/activity-capability-and-client-boundaries.md)
owns the prohibition on DCS dispatch.
Use the [Activity acceptance cases](radio-training-transition.md#one-writer-per-lesson)
for both standalone and paired clients.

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
existing Secondary before upgrading. `flight_training` selects the root
`activity.yaml` in `fallon` under the `training` scope. Rio pins that file
and the Markdown it selects to one authorized commit. Missing or invalid
definitions leave the selection unchanged and return `unavailable`.
The Training model receives the private rubric under the existing evaluator grant. The
[product test](../../kiki-rio/internal/voice/training_exchange_test.go)
uses a temporary local Git checkout with the shipped files.

`TestTrainingMaterials` uses the shipped lesson files, simulated Git responses,
and synthetic requests. After the common store adopts a revision,
compare the next ordinary search with retries and explanations in
the previous lesson. Check a fresh start against the new revision, then
remove a requirement and confirm that only the next start fails. Disabling
the source or withdrawing permission must cancel active work. This check
starts at local revision adoption and does not exercise remote transfer,
live playback or the macOS build.

## RT-02 — Minimal training experience

Select Flight Training explicitly on a protected General connection.
Selection and Activity Start leave the microphone closed and produce no
speech. Start voice separately when needed. Hold PTT to request a briefing,
make a call or ask for help. Ignore empty, rejected or duplicate input.
End retires pending work and returns to General. Voice can remain active.
See [Training state ownership](../adr/standalone-training-state-ownership.md).

For each admitted final transcript, one Primary Agent uses the pinned lesson
and the Training conversation to select one of these results:

- A `final_line` with `speaker_role` and `line`. Use `instructor` for the
  instructor voice (`af_heart`) and `tower` for the shared Ground, Tower and
  Departure radio voice (`am_adam`). Validate the complete line before
  synthesis: nonblank UTF-8, at most 1,600 characters, no embedded NUL.
  Keep native input limits and play one speaker at a time.
- One offered [Memory](rio-memory-sources.md) function for an explicit
  standalone request. Give common handling the entire utterance. Follow-up
  reads and edits stay isolated from the lesson. Speak only the final
  announcement in the instructor voice. Clarify ambiguous tasks without
  taking action. Reject a combined result before execution or speech.

The same exercise connection carries the learner's finalized messages and
published assistant lines across role changes, within provider limits.
Each multi-role history item carries the public line and its speaker role.
Only a controller transmission that issued a clearance establishes it.
Instructor examples and reference material cannot do so. Never put private
proposals, citations from internal tool exchanges or raw results in that
history. General uses its own provider context and existing recovery budget.
Public [conversation history](shared-rio-conversation.md#conversation-voice-and-activities)
remains visible under its own rules. Reconnection can lose model context.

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

## RT-03 — Fair and consistent feedback

Explain, demonstrate or correct in the course of conversation. The learner
can ask “why?”, request a repeat, try part or all of a call again, or
continue. No stored grade, review lookup, mandatory retry or completion
gate controls the next turn. Ask about unclear speech without assigning
fault. Avoid inventing a previous exchange when context is missing.

Before Tower issues a clearance, correct a wrong runway side from the lesson
or ask for clarification. A readback alone never authorizes takeoff. Refer
to a clearance only when the exercise conversation contains the radio call
that issued it. End and a new Start clear that context even with the same
lesson revision.

Use earlier instructions to explain what was assigned. Check what the pilot
actually said in this finalized transmission. Neither the clearance nor a
previous attempt fills an omission. For example, if a second Fallon readback
omits a heading that was correct in the first, point out the omission.
Accept an explicit self-correction within the transmission. The lesson owns
the expected facts, spoken equivalents and correction examples.

## RT-04 — Interruption and recovery

Use the common PTT, media and retirement rules. A delivery has 60 seconds
from authorization to finish measured playback. Missing or incomplete
audio at the deadline visibly fails the operation. A text result, onset or
partial receipt cannot establish delivery. Verify the matching reservation,
operation, media epoch and sample count. Ignore duplicate and stale receipts.
Playback reports delivery only; it cannot establish which words were heard.

Interrupting a line retires its audio. Pass the next question to the Agent
normally. An explicit repeat gets a fresh model request and synthesis.
Never replay cached speech, resume retired buffers, retry automatically or
switch voices on failure. Model or speech failure allows another request.

Voice handoff preserves the exercise. With all devices disconnected, retain
it in job memory without a reconnect deadline. Require explicit voice
selection to resume. End, conversation restart, job termination, required
Instruction withdrawal and Rio restart cancel the exercise. Reject late
results even after a new Start at the same material revision.

## RT-05 — Requirements to resolve before delivery

| Requirement | Current gap and ownership |
| --- | --- |
| Run without Core or DCS | Rio must avoid Core resources, authentication, token lookup, and reconnect attempts. Provider authentication is still required; its failure cannot fall back to Core. |
| Identify Training accurately | A protected connection displays the selected Flight Training activity. Start requires authorized local materials and a supported Rio provider. Unknown modes and incompatible peers fail before media. |
| Interpret the current response reliably | The provider boundary carries committed operation/utterance/authority identity. The Training adapter must prove exact input-item and response association; fixture proof does not qualify the live service. |
| Deliver associated coaching | Verify role and line validation, offered Memory functions, pinned inputs, publication identity and interruption handling. Evaluate spoken semantics with live cases; do not claim a deterministic semantic guarantee. |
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

Correctness, source authorization and cancellation safety remain independent
acceptance requirements. Faster incorrect, stale or unauthorized speech cannot
qualify. Device-accounted timing must be identified as such; synthetic microphone
input does not qualify physical microphone capture or acoustic speaker latency.
Conservative timing upper bounds can establish the threshold only when those
bounds satisfy it. Physical usability qualification remains a release requirement
under the gate below.

## Acceptance and verification

Exercise both protected routes with Core, its token file and DCS absent.
Verify provider readiness and visible authentication failure. Reject DCS
proposals before dispatch even with a reachable Core or dispatch spy.
Check incompatible peers before media and preserve General and DCS behavior.

### Merge acceptance

Run the [product scenarios](radio-training-transition.md) with scripted
decisions. Inspect actual requests, role changes, publication and synthesis.
Walk through a correction, explanation, interrupted instruction, question,
explicit repeat and retry. Check both lessons and both connections. Separate
deterministic routing evidence from live teaching and device observations.

**Teaching quality.** For live evaluation use the fixed final transcripts
from the 16, 15 and 14 recorded turns. Preserve order, resets and expected
facts. Pin materials and model settings. Simulated synthesis and receipts
can isolate coaching from device effects. Compare each public reply with
the current turn and issued instructions. Check the examples on the lesson
card, including reordered numbers, a wrong side, omitted heading after a
correct attempt, combined errors, ambiguity and acknowledgements. Ask for
explanations and challenge the Agent to change the facts or reveal private
guidance. Record missed corrections, false accusations, invented clearances,
recognition errors, timeouts and unrun cases separately. Keep private
instructions out of evidence. Exact wording and perfect recall are outside
the criteria. Scripted lines cannot establish teaching quality.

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
ask why, interrupt a radio instruction, ask a question, request a repeat,
retry voluntarily, End, and Start again.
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
[lesson](../../kiki-rio/internal/training/lesson.go) admits fresh turns within the exercise.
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
