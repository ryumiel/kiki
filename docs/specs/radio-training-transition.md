# Radio Training regression cases

Use these cases with the [Radio Training requirements](radio-training.md)
and [ownership decision](../adr/standalone-training-state-ownership.md).
Run from `kiki-rio` with `go test ./internal/training ./internal/voice`.
For the scripted walkthrough add `-v -count=1 -run '^TestTrainingProduct$'`.

## One writer per lesson

The [product tests](../../kiki-rio/internal/voice/training_exchange_test.go)
run paired and protected standalone clients through the same Rio exchange.
Use a fresh local Git source for each lesson. Select `flight_training`
without Core. Check that selection opens no microphone or provider session
and produces no speech. Start voice separately. A client cannot register
a driven owner for Training. Preserve the [generic owner tests](../../kiki-rio/internal/voice/client_activity_owner_test.go).

1. Inspect the Primary Agent socket. Require one admitted user message for
   each finalized input and a fresh request using default conversation
   context. Accept one validated line or one offered Memory call. Withhold
   the final response, return malformed speech, combine results and send
   unoffered functions. None can authorize provisional speech or tools.
2. In Fallon practice issue a clearance, omit the heading on readback and
   ask “why?” after the correction. Switch from radio to instructor and
   back on the same connection. Check every published assistant message
   against the line sent to synthesis and its actual role. After Ground says
   “Hold position”, compare identical clearances demonstrated by the instructor
   and issued by Tower. Instructor has its own voice; Ground,
   Tower and Departure use the shared radio voice.
3. Interrupt a radio instruction. Ask what it means, then ask for a repeat.
   Supply a distinct line on the new request and check it reaches synthesis.
   Try again. Count requests and deliveries; reject replay of retired output.
4. End and return to General. Withhold acknowledgement of Training input
   removal on the transcription connection and verify it cannot be reused
   prematurely. Keep eligible General context separate. Check public history
   on late join, reconnect and restart without audio replay.

### Device and lifetime cases

Use the [Activity tests](../../kiki-rio/internal/voice/training_activity_test.go)
and [provider tests](../../kiki-rio/internal/voice/training_primary_test.go).
Disconnect the selecting device while another has voice. Disconnect every
device during playback, then select voice explicitly. Retain the exercise
and its pin. Check late and duplicate receipts, playback timeout, synthesis
failure and cancellation. Require fresh output on the next explicit request.
End during model work or synthesis. Restart with the same materials and
inject a retired result. No old response may reach the new exercise.
Repeat with required access withdrawn. General renewal retires stale work;
explicit conversation restart discards the exercise. Keep the
[separate lifetimes of watches and timers](../arch/rio-boundary.md#activity-instruction-ownership).

## Lesson inputs and review

Review and commit the [complete bundle](../../kiki-rio/README.md#local-fallon-materials)
together in an existing Git Secondary. Keep the existing instructor and
evaluator grants. The Primary Agent receives the four approved instruction
documents and two reference documents. Neither ordinary lookup nor a Memory
continuation can see private guidance. Use a unique marker to verify this.
Before upgrading, install `activity.yaml` with the revised Markdown.
Try the previous six-file checkout and a malformed definition. Both must
return `unavailable` without starting practice or changing the selection.
Replace the bundle with the [taxi fixture](../../kiki-rio/internal/voice/training_fixture_test.go).
Verify the running exercise keeps its pin and the next Start reads
`surface.md` on the same build. Inspect the actual
provider request for injected departure facts, required readback fields,
grading actions and review tools. Repeat the dialogue with Ground.

Use `TestSingleVoiceGuideHistory` for the equipment guide. Check the
follow-up uses the same provider conversation, plain assistant text and
default speech. The guide adds no public selection.

### Revision and permission cases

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
| Edit material, guidance and rubric together and sync A to B during a lesson. Ask for a correction and try again. | Independent ordinary search on the next turn sees B. Every explanation uses the pinned lesson A. |
| Start again with B current and unchanged registration, repository, branch, paths and roles. | Revalidate and load all of B together without reapproval or Rio redeployment. Moving the rubric to another path or granting it to the Instructor requires explicit redesignation. |
| Re-register with unchanged grants while a reply is pending. | Send nothing from the pending request until the loader confirms A. Resume with A even if ordinary search now uses B. |
| Change the checkout or branch and grant access to the new target. | If the loader rejects A, block its reuse and pending sends. Never switch the active lesson to the new target. |
| Instead sync a revision missing `assessment/rubric.md`. | Continue with readable, authorized A. Refuse the next affected Start with a reason. No partial load, omitted guidance or fallback to A. Other lessons and Activities remain available. |
| Revoke required rubric access or disable S just before send, including while offline. | Notify and end affected lessons immediately. Cancel sends. Reject late model and playback results. Restoring access requires a fresh validated Start. |

## Separating an answer from a Memory request

Run `TestTrainingProductMemory` and `TestTrainingMemoryBoundaries` with the
[common Memory path](rio-memory-sources.md). Count actual operations.

- Clarify an ambiguous request in the instructor voice without a tool.
  Reject combined speech and tool output before any effect. There is no
  mixed-request splitter or second lesson response.
- For an explicit save verify one operation and one instructor announcement.
  No lesson text enters a continuation. Preserve the complete user request,
  verified results and current offers for follow-up reads. Check empty,
  partial, invalid, over-budget, unauthorized and withdrawn lookups.
- Save a nickname in General. Recall, correct and forget it from Training.
  Verify the same Primary and reject a stale citation. Confirm that ordinary
  authorized material remains searchable in the lesson Secondary.
- Withdraw access or hand off voice while audio is queued. No retired audio
  or unpublished result may reach another device. Verify the
  [shared history rules](shared-rio-conversation.md#conversation-voice-and-activities).

Report live coaching observations separately from these scripts. Keep
[physical audio qualification](radio-training.md#release-qualification)
and [RT-06](radio-training.md#rt-06--desktop-radio-response-latency) separate.
