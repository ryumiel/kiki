# Radio Training

**Status:** First local drill runtime implemented; physical Training qualification
and complete delivery evidence remain outstanding.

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
owns the prohibition on DCS dispatch; the
[platform roadmap](../roadmap/pluggable-platform-architecture.md) owns sequencing.
A specification alone does not deliver working Training.

## RT-01 — Self-contained lesson

The checked-in lesson and this spec must be sufficient to study, implement,
and evaluate the drill. Make the lesson available locally during Training;
no external manual, sibling checkout, or content download is required.
External sources provide maintainer evidence, not hidden lesson requirements.
Changes to the fixed facts require an explicit update to the local materials.

Issue the lesson's complete clearance, including wind and the instruction to
contact Departure after departure. Require its five checklist items in one
readback. Wind, controller name, and the word “Departure” are not additional
required items. Never change the clearance to match a learner's answer.

## RT-02 — Minimal training experience

Training is explicitly selected at Rio startup and identified truthfully to
the client. DCS remains the default; absence of Core does not select Training.
Use authenticated OpenAI Realtime interpretation and Marin voice output. Rio
authorizes English coaching from deterministic findings and the fixed lesson.
The voice response uses isolated context and cannot grade or advance the drill.
Buffer its audio until successful completion and a matching approved transcript;
a changed line, invalid audio, or failed generation visibly fails the operation,
without a local voice fallback. Changing Activity requires
End, Rio restart with the new selection, reattachment, and explicit Start.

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
4. **Finish.** A correct readback receives “Readback correct. Drill complete.”
   Remain available for requested review or End; do not start another drill
   or drift into General chat. To repeat, End, Start, and request the brief.

Help can repeat the brief, clearance, or expected line. Review describes the
latest attempt's matched, missing, and incorrect items, including expected
values. An unclear attempt is “not evaluated,” never an earlier result reused
as the current one. Before any attempt, say “No attempt evaluated yet.” Help,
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
| Takeoff | Cleared for takeoff; cleared takeoff | Ready for takeoff; roger/wilco alone; not cleared for takeoff |
| Heading | Heading zero four zero; heading oh four oh; heading 040; heading forty | Heading 400; 140; digits without enough context to identify heading |
| Frequency | Frequency/Departure three six zero point two; 360.2; three sixty decimal two | 360.3; 360 without the fractional part |


Use only the current completed PTT attempt; never fill gaps from the brief,
expected answer, or earlier attempts. An explicit within-turn correction such
as “050, correction, 040” replaces the earlier value. Conflicting values without
correction, ambiguous number roles, or possibly equivalent unsupported wording
need clarification. An unambiguously different value is incorrect; negation is
not an affirmative clearance.

### Coaching

Evaluate uncertainty before missing or wrong content. For an unclear current
attempt, say “Say again,” record no learner error, and retain the stage. After
two consecutive unclear attempts, slowly repeat the learner brief while awaiting
the initial call, or the clearance while awaiting the readback.
A clear attempt resets this count.

For clear attempts, identify all missing or wrong items. Speak the first in
lesson checklist order; for initial calls use recipient, callsign,
position/runway, then readiness. Supply the expected content and request a
complete retry. Requested review can explain all findings. Never accumulate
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

The Host owns expected values, verdict, and progression through simple checks;
a model can interpret speech and explain an approved result. It cannot award a
pass or invent a clearance. Evidence must identify the current completed turn.
Duplicate, stale, partial, or unassociated evidence has no effect on feedback,
findings, clarification counts, deadlines, or progression.

If eligible interpretation does not arrive within 30 seconds of accepting the
PTT commit, visibly fail the operation, discard the drill, and require explicit
Start after recovery. Normal provider completion, playback, or heartbeats do
not extend this limit. Record no learner error or corrective speech. Existing
native failures may terminate the operation sooner; late evidence cannot revive it.

Only output authorized by the fixed lesson and Host result may reach the
learner, including audio and transcript fragments. Do not briefly show an
unapproved provider verdict while waiting for evaluation. This applies equally
to brief, help, and review responses. If the provider path cannot enforce this,
fail visibly instead of offering unrestricted coaching. Learner transcripts
may remain visible; a model's confidence claim is not proof of clear speech.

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
  Interrupting completion speech does not undo an already committed completion;
  a later review can confirm it.
- End immediately stops media and revokes drill authority. Client/provider loss
  or Rio restart also abandons the drill. Late audio, text, or interpretations
  cannot restore it. Recovery waits for explicit Start and a new PTT brief
  request, with no saved attempts or completion.

Keep attempt findings and progress only for the active drill. Do not add stored
recordings, learner profiles, or persistent training history.

## RT-05 — Requirements to resolve before delivery

| Requirement | Current gap and ownership |
| --- | --- |
| Run without Core or DCS | Rio must avoid Core resources, authentication, token lookup, and reconnect attempts. Provider authentication is still required; its failure cannot fall back to Core. |
| Identify Training accurately | The [native-client schema](../../contracts/native-client.schema.json) and [native IPC guide](../ipc/native-client.md) report Training explicitly, with Core not applicable. Unknown modes and incompatible peers fail before media. |
| Interpret the current response reliably | The [provider boundary](../../rio/src/conversation/provider.ts) carries committed operation/utterance/authority identity. The Training adapter must prove exact input-item and response association; fixture proof does not qualify the live service. |
| Deliver only approved coaching | Verify that the selected provider path can enforce lesson facts and Host outcomes for both audio and text. Prompt instructions alone are insufficient. |
| Remain isolated | DCS tools must be unavailable and unexpected proposals rejected before dispatch, even with Core running. Preserve General/DCS behavior and native peer compatibility checks. |

Exact interface definitions belong in the
[contract registry](../../contracts/README.md). This spec does not authorize or
implement schema changes. Content representation and code organization belong
to implementation; no reusable scenario engine or new speech pipeline is
required by this drill.

## Acceptance and verification

These are requirements for later implementation, not claims of passing runtime
tests. Each named scenario starts fresh or at the stated stage.

| Scenario | Required result |
| --- | --- |
| Start and brief | Start stays silent; empty/rejected input has no response. The first ordinary accepted PTT turn requests the brief without grading or skipping it. |
| Initial call | Complete calls using either accepted readiness phrase receive the fixed clearance. Independently missing/wrong recipient, callsign, position, runway/side, or intent is corrected; combined failures follow RT-03 order. |
| Departure ambiguity | Otherwise complete “request departure” needs clarification without an error or clearance. A complete readiness retry advances; request wording plus readiness also advances. |
| Complete readback | All five items, including reordered content and listed equivalents, complete the drill. Wind and controller wording are optional. |
| Correction and retry | Independently omit or change each required item. Correct the first failure and require a full retry; a retry still missing another item cannot pass. Explicit within-turn corrections use the corrected value. |
| Uncertainty | Ambiguous/conflicting evidence and unsupported possibly equivalent wording receive clarification, never partial grading. Two consecutive unclear attempts repeat the learner brief at initial call or clearance at readback slowly; a clear retry resets the count. |
| Acknowledgements and courtesy | Check acknowledgement alone, alongside full content, and after completion. Acknowledgement wording alone never blocks progress; required-content and uncertainty rules still apply. A clear “good morning” gets exactly one advisory on requested review, without blocking completion. |
| Help and review | No-attempt review is explicit. Later review describes only the latest attempt, including not-evaluated uncertainty. Help repeats the requested brief, clearance, or expected line; lesson information names the Fallon exercise and its training-only status. Unsupported requests remind the learner to continue or End. These requests do not grade, advance, or consume pending prompts. |
| Audible prompts | Text/tool-only completion or incomplete audio cannot enable grading. Without complete measured playback within 60 seconds of delivery authorization, fail visibly and require a fresh Start; no learner error. |
| Interruptions | Interrupted brief/clearance must be repeated before grading. Review can precede that repeat. Interrupted corrections allow retries; interrupted completion stays complete. Retired output never resumes. |
| End and loss | End or client/Rio/provider loss discards the drill and stops late effects. Recovery requires Start and a fresh brief request, with no retained attempt. |
| Evidence failure | Duplicate/stale/unassociated evidence has no effect. Even normal provider completion without eligible evidence fails visibly at 30 seconds; no learner-error feedback or automatic recovery. |
| Authorized output | Hostile provider pass claims, changed facts, premature/retired audio or text fragments, and DCS proposals never reach the learner or dispatch an action. Inject DCS proposals with an authenticated Core reachable (or an equivalent dispatch spy); verify rejection before the Core path and zero Core connection/resource attempts. |
| Local operation | With Core, its token file, and DCS absent, valid provider credentials allow truthful Training readiness. Missing provider credentials fail visibly. General/DCS and peer-mismatch behavior remain intact. |

Use deterministic fixtures for these outcomes, including every listed accepted
and rejected variation, including negation and incomplete number values, and each
required field independently missing or wrong. Ambiguous forms must clarify
rather than pass or receive a certain-error verdict. Exercise
current-turn interpretation, hostile output, and isolation through the actual
Rio/native-client integration, not only a standalone evaluator.

Then qualify one physical Mac journey on the authenticated OpenAI interpretation
and Realtime Marin output route:
request the brief, make the call, hear the clearance, receive a correction,
retry successfully, request review, interrupt speech, End, and Start again.
Include deliberately unclear speech. Record configuration, audio devices,
observed results, and limits in qualification evidence. Role simulations and
text fixtures do not establish speech recognition quality or physical usability.

For documentation, walk the lesson without external access and run
`npm run validate:docs`; use repository validation before pushing. Check new
source adaptations against their export restrictions. Implementation and
physical qualification remain necessary before claiming delivery.

## Evidence and agent context

GitHub [General qualification evidence](https://github.com/ryumiel/kiki/pull/347)
supports reuse of the same-Mac media baseline, not Training acceptance. The
[OpenAI adapter](../../rio/src/conversation/openai.ts) uses explicit audio-item
identity and isolated text-only interpretation for Training;
[Host-owned local delivery](../../rio/src/conversation/training.ts) suppresses
provider coaching and sends only approved text and validated synthesized PCM.
This implementation still requires live and physical qualification evidence.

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
