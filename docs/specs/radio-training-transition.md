# Moving Radio Training into Rio

**Status:** Standalone and paired clients use the
[Rio ownership decision](../adr/standalone-training-state-ownership.md).
The following cases define transition and regression coverage.

## Who proves each change

| Owner | Direct inputs | Evidence required |
| --- | --- | --- |
| [12-A](https://github.com/ryumiel/kiki/issues/1256) | This specification | Drive lesson state with synthetic events. Count accepted attempts and stage changes across device handoff and retirement. |
| [12-B](https://github.com/ryumiel/kiki/issues/1286) | This specification and [the common loader](https://github.com/ryumiel/kiki/issues/1257) | Inspect the complete lesson snapshot, failed starts and revocation notifications. |
| [12-C](https://github.com/ryumiel/kiki/issues/1287) | A's state and B's snapshot | Supply already separated answers. Inspect role requests, private results and playback credit. |
| [12-D](https://github.com/ryumiel/kiki/issues/1279) | A's state and [shared Memory operations](https://github.com/ryumiel/kiki/issues/1278) | Use a fake assessment receiver. Count routed answers and Memory effects independently. |
| [12-E](https://github.com/ryumiel/kiki/issues/1288) | C's execution and D's routing | Join both paths, switch standalone and paired clients together and prove removal of native progression. |

A and B can proceed independently, as can C and D once their respective
inputs exist. A through D leave the live drill on its existing owner.

## One writer per lesson

Follow the [Rio execution boundary](../arch/rio-boundary.md#target-packages-and-ownership).
The common loop admits a finalized utterance once, orders responses, checks
authority at each send and cancels retired work. Voice supplies input,
interruption and measured output facts. Clients select, start and end
Training, display state, capture and play media and report results.
Only Rio's Training Activity interprets lesson events and changes the scene.
The following identities describe correlations inside Rio and introduce
no wire fields.

| Event | Required binding and result |
| --- | --- |
| Start accepted | Within the live Rio job, Conversation and selected Activity generation, allocate a fresh lesson identity with B's complete snapshot. Replaying that Start creates no second lesson. A new run of the same lesson has a distinct identity. |
| Final input | Bind the request and turn to the active lesson. Only an eligible answer creates an attempt. Keep its identity, original stage, answer and snapshot together. Duplicate delivery reuses that attempt. A learner retry on a fresh turn creates a new one even for identical words. |
| Role result | Match the originating request, lesson and stage, plus attempt when applicable. Training validates the Director's final action. A private result can annotate only its own retained attempt. Discard obsolete results. |
| Final instruction | Training checks the complete line against the stage and pinned lesson. Rio binds that response to its scheduled output. A briefing can precede any attempt. |
| Played or interrupted | Rio checks operation, epoch, output and sample counts. Only verified full playback of the accepted instruction advances the lesson, once. Interruption discards that response. Replay the pending instruction on a fresh turn with its original attempt. |
| End | Invalidate the lesson before accepting further completions. Cancel outstanding work and queued speech, discard pins and attempts and reject late results even after a new Start. |

### Device and lifetime cases for 12-A and 12-C

1. Start on device A, select voice on B and disconnect A or withdraw
   its publication. B continues. Changing window visibility has no effect.
   Keep pairing and control permissions. Require no user or speaker match.
2. Disconnect B during a clearance and let all clients leave. Retire the
   interrupted delivery without credit. Keep the lesson in job memory with
   no reconnect deadline. With no voice device, hold playback and progression.
   Reconnecting alone neither takes voice nor starts speech.
3. Explicitly select voice on C in the same job. Verify the same attempt,
   completed assessment, stage and materials. Request the pending prompt
   again. Rio applies the common playback deadline. Inject B's
   late receipt before and after C's valid receipt, then duplicate C's
   receipt. Expect one change in total, no repeat grading and zero credit
   toward the next stage.
4. Repeat separately with explicit End, Restart conversation, job end,
   Rio restart or required Instruction revocation while disconnected.
   Reconnect A and submit the old assessment and receipt. Expect zero
   restorations and zero advances, including from history or Memory.
   Activity end alone leaves the Rio job alive. Preserve the
   [separate lifetimes of watches and timers](../arch/rio-boundary.md#activity-instruction-ownership).

### Comparing the two execution paths

Keep [client-driven retirement tests](../../kiki-rio/internal/voice/client_activity_owner_test.go)
for generic driven Activities. For 12-C, supply separated answers and fake models
to Rio. Exercise the same delivery and playback handling as other Activities.
Training has no second reservation, timer, model worker or device selection.

1. Withhold the final instruction, then withhold full playback in a separate
   run. Reject malformed decisions and mismatched clearance or completion
   lines. Onset, partial playback and unrelated receipts earn zero credit.
   Deliver the matching pair twice and count one transition.
2. Cancel while the briefing is pending and start another turn. Supply
   the old result. Only the current response can produce an instruction.
   No early clarification exception is required.
3. Fail the model, fail synthesis and expire playback separately. Report
   the failure, keep the stage and retry successfully. A service failure
   contributes no learner error. Repeat an interrupted required instruction
   without regrading. End the Activity during replay and expect no revival.

## Lesson inputs and review

For 12-B, distribute the six lesson files as plain Markdown. The operator
reviews and commits them together in an existing Git Secondary S. Start
from the approved revision A. Installation never creates or updates a
repository, changes registration or grants access.
Apply the [Activity Instruction rules](rio-memory-sources.md#activity-instructions)
at lesson start. Training declares every designated Instruction required.
Use these explicit assignments for 12-C's request and output checks.

| Consumer | Inputs | Permitted result |
| --- | --- | --- |
| Training and Director | Curriculum and lesson facts from `curriculum.md` and `lessons/intro/material.md`, current scene, pending prompt and relevant finalized input | Proposed action, speaker and dialogue subject to Training validation. Text in material grants no authority and cannot advance a stage. |
| Instructor | Pinned lesson context, `instructor.md`, `lessons/intro/guidance.md`, `common.md` and releasable findings | Briefing, help or requested explanation of the learner's result. |
| Assessor | Original answer and stage, pinned lesson facts, `common.md` and `assessment/rubric.md` | Private advisory for that attempt. Expose only learner feedback allowed by [RT-03](radio-training.md#rt-03--fair-and-consistent-feedback). |

Give the rubric a unique marker with no other readable copy. On requested
review, explain a missed item or report pending or unavailable assessment.
Check instructor input, public speech, citations and live and restored shared
history for zero rubric markers or private reasoning. Delay the advisory
through a retry. It neither blocks public dialogue nor replaces the newer
result or changes progression. Accept only findings applicable to the
original stage. Exercise status alone, one or several items, duplicates,
unsupported and cross-stage items, and details contradicting the status.
Verify that a valid status survives and review offers only supported advice.
Test unavailable status and provider failure separately from uncertainty.

### Revision and permission cases for 12-B and 12-C

Stall remote discovery and start with local A. Discover B, then install B
by explicit sync. Check all roles against A after each event and start
the next lesson with B. Training never queries the remote itself.

Memory owns registration and revision identity. Training follows the
[common loader](rio-memory-sources.md#loading-and-replacing-instructions)
when deciding whether a lesson can still use its pin. While the decision
is pending, hold only work that needs those materials. A superseded
configuration alone does not end the lesson. Apply a confirmed withdrawal
immediately, even if a later configuration restores the grant. A required
source marked unavailable by the loader ends the lesson and cancels
pending sends. This includes a Git startup failure during branch validation.
Discard late results and require a fresh validated start after recovery.

| Input | Expected observation |
| --- | --- |
| Put the same search term in both role guides and the ordinary material in S. Search as the Instructor and as a learner. | Only authorized material appears in ordinary search, direct reads and citations. Both roles get the explicitly shared guide. Its exclusion remains while either designation exists. |
| Put an identically named instructor file in Primary and another Secondary. Also register the same file under a different ID. | Only the designated ID and path supply that Instruction. Exclusion covers that pair across versions. Fresh ordinary reads under other IDs follow their own grants, with no reuse of S's handle. |
| Edit material, guidance and rubric together and sync A to B during a lesson. Retry and finish a delayed assessment for the first answer. | Independent ordinary search on the next turn sees B. Every explanation, attempt and late evaluation in the lesson uses A throughout. Never mix revisions within an assessment. |
| Start again with B current and unchanged registration, repository, branch, paths and roles. | Revalidate and load all of B together without reapproval or Rio redeployment. Moving the rubric to another path or granting it to the Instructor requires explicit redesignation. |
| Re-register with unchanged grants while a retry or assessment is pending. | Send nothing from the pending request until the loader confirms A. Resume with A even if ordinary search now uses B. |
| Change the checkout or branch and grant access to the new target. | If the loader rejects A, block its reuse and pending sends. Never switch the active lesson to the new target. |
| Instead sync a revision missing `assessment/rubric.md`. | Continue with readable, authorized A. Refuse the next affected Start with a reason. No partial load, skipped assessment or fallback to A. Other lessons and Activities remain available. |
| Revoke required rubric access or disable S just before send, including while offline. | Notify and end affected lessons immediately. Cancel sends. Late assessment and playback cause zero advances. Restoring access requires a fresh validated Start. |

## Separating an answer from a Memory request

On both product paths count model requests and actual Memory operations.
The responding lesson role distinguishes explicit Memory intent while
deciding the response. Expect zero preliminary classification calls on
every turn. Briefing, help, review and ordinary answers use zero Memory
operations. Verify Instructor guidance and the private rubric remain
confined to their own roles. No assessment can trigger a tool. Route only the answer to Training and only the
requested operation to the common [Memory path](rio-memory-sources.md).
An internal assessment cannot authorize a write or transfer. Personal
preferences and user-requested Feedback belong in Primary. Attempts,
verdicts and playback credit stay in the lesson.

| Final input at an eligible stage | Assessment calls | Record requests | Expected outcome |
| --- | --- | --- | --- |
| “My answer is X.” | 1 | 0 | One attempt for X. |
| “Record that the explanation missed the units.” | 0 | 1 | Report the Memory result once. Zero new attempts or stage changes. |
| “My answer is X. Record that the explanation missed the units.” | 1 | 1 | Assess X alone. Report each outcome separately once, with one speaker at a time. |
| “Record that answer” with unclear answer and record boundaries | 0 | 0 | Ask for clarification before saving, grading or advancing. |

On both product paths, compare an authorized lookup with missing search
arguments, an over-budget query, an unregistered source and withdrawn
permission. Only the authorized lookup supplies data. A clearly separated
lesson answer still receives one attempt and assessment. Cancel the lesson
or withdraw its required materials during separation and verify no revival.
After End, verify acknowledged cleanup of the provider's lesson inputs
before a General request, preserving eligible General context and public
conversation history.

Run the mixed case with a successful save and a failed save. Compare the
same verdict and progression prerequisites. A receipt for the Memory
announcement alone advances nothing. Retry only the failed save and
expect zero additional assessments, attempts or transitions.

The [Rio turn](../../kiki-rio/internal/voice/training_turn.go)
accepts one initial role decision per generation. The answer and
request must be separate excerpts of the final input, in either order.
Rio associates the answer with a fresh lesson attempt. Only the Memory
tool receives the record proposal. A lookup continuation or save receipt
cannot submit another answer.

The [routing tests](../../kiki-rio/internal/voice/training_turn_test.go)
use controlled model proposals and a fake assessment receiver. They check
the next attempt after playback and inspect the local and remote Primary.
In 12-E repeat with live model routing and real role consumers, including
sequential speech for the lesson and the Memory announcement.

In both product configurations, save a nickname in General. Recall it
in Training, correct and forget it using verified citations, and confirm
a stale citation leaves the Primary unchanged. Check that selecting
`flight_training` permits ordinary lookup in the `training` Secondary
while private instructions and assessment evidence stay private.

Compare normal playback with withdrawal before delivery and a handoff
during queued audio. Verify the [common history rules](shared-rio-conversation.md#conversation-voice-and-activities)
on late join and reconnect, including after End and source withdrawal.
Check the original order and text, zero repeated audio or attempts and
a fresh history after restart. Independently trace the common Memory
and voice calls. Assert product outcomes across Training, General and DCS.

## Product cutover for 12-E

1. Verify the [ownership decision](../adr/standalone-training-state-ownership.md)
   against shared selection, voice handoff, review and End.
2. Exercise a clean install with the bundled Markdown files for the
   [first lesson](radio-training.md#rt-01--self-contained-lesson). Require
   no new checkout, content download, Core or DCS. Verify that reinstalling
   preserves the operator's commits and edits. After the operator incorporates
   the files into an existing Secondary and approves the required roles,
   start and finish the drill.
3. In both protected standalone and paired operation, route finalized
   input through Rio. Remove Training's native driven registration,
   turn-to-model and speech requests, scene and attempt state, and
   receipt-driven advancement from both clients.
   Update the [owner protocol examples](../ipc/rio-voice-v3.md#activity-owner-tasks-and-playback-facts).
   Retain generic registration, owner and observer negotiation, private
   tasks and playback facts for other consumers. Verify a synthetic driven
   Activity still controls its own response. Training no longer takes the
   [driven Memory bypass](../../kiki-rio/internal/voice/memory_turn.go).
4. Trace both live paths through retry, review, handoff and End. Require
   one Rio transition per eligible event and zero native decisions or
   fallback when Rio is unavailable. Save a preferred name in General,
   then retrieve, change and forget it in Training. Verify the change
   and subsequent absence against the same Primary from General.
   Check the old native path is absent from both builds before declaring
   the migration complete.
