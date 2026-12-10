package voice

import (
	"context"
	"fmt"
	"regexp"
	"strconv"
	"strings"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
	"github.com/ryumiel/kiki/kiki-rio/internal/voiceruntime"
)

// A writer is chosen at activity admission and creates an empty scene for
// each Start. The application is its sole caller on the service dispatch loop.
type trainingWriter interface {
	context() trainingSceneContext
	begin(trainingTurnID, string, bool) error
	beginTurn(trainingTurnID) error
	preview(trainingTurnID, string, trainingDirection) bool
	direct(trainingTurnID, trainingDirection, bool) (trainingReservation, error)
	assess(trainingTurnID, trainingEvidenceState, []trainingAdvisory, bool) bool
	bindOutput(trainingReservation, string) (trainingReservation, bool)
	delivered(trainingReservation, trainingDelivery) bool
	interruptCurrent()
	voiceOwner() trainingTurnID
	transferVoice(string, uint64)
	advanceEpoch(string, string, uint64) bool
}

type trainingWriterFactory func() trainingWriter

type trainingApplication struct {
	activity trainingWriterFactory
	op       *voiceOperation
	state    *trainingOperationState
}

type trainingOperationState struct {
	scene             trainingWriter
	interrupted       object
	latestAssessment  *trainingAssessmentRecord
	assessmentFinal   *trainingInput
	assessmentPending *trainingAssessmentResult
	assessmentCtx     context.Context
	cancelAssessment  context.CancelFunc
}

func (a *trainingApplication) selectActivity(factory trainingWriterFactory) {
	if a.activity == nil {
		if factory == nil {
			factory = func() trainingWriter { return newTrainingScene() }
		}
		a.activity = factory
	}
}

func (a *trainingApplication) start(op *voiceOperation) {
	a.op = op
	a.state = &trainingOperationState{scene: a.activity()}
}

func (a *trainingApplication) retire(op *voiceOperation) {
	if state := a.current(op); state != nil {
		state.stopAssessment()
		a.op, a.state = nil, nil
	}
}

func (a *trainingApplication) current(op *voiceOperation) *trainingOperationState {
	if op == nil || op != a.op {
		return nil
	}
	return a.state
}

func (t *trainingOperationState) input(op *voiceOperation, p *voiceAttachment, epoch *deliveryEpoch, turn uint64, item, words string) trainingInput {
	return trainingInput{Operation: op, Peer: p, Epoch: epoch, Turn: turn, Item: item, Text: words,
		Scene: t.scene.context(), Interrupted: t.interrupted}
}

func (in trainingInput) trainingTurn() trainingTurnID {
	return trainingTurnID{Operation: in.Operation.state.id, Peer: fmt.Sprintf("%p", in.Peer), Epoch: in.Peer.epochID + 1, Turn: in.Turn}
}

func (t *trainingOperationState) preview(in trainingInput, d trainingDirection) bool {
	current := t.scene.context()
	return current.Stage == in.Scene.Stage && current.Pending == in.Scene.Pending &&
		t.scene.preview(in.trainingTurn(), in.Text, d)
}

func (t *trainingOperationState) direct(in trainingInput, d trainingDirection) (trainingReservation, bool) {
	current := t.scene.context()
	id := in.trainingTurn()
	if current.Stage != in.Scene.Stage || current.Pending != in.Scene.Pending ||
		t.scene.begin(id, in.Text, trainingDirectionIsAttempt(in.Scene, d)) != nil {
		return trainingReservation{}, false
	}
	r, err := t.scene.direct(id, d, false)
	if err != nil {
		return trainingReservation{}, false
	}
	if attempt := t.scene.context().Attempt; attempt != nil && attempt.ID == id && attempt.State == trainingPending {
		t.latestAssessment = nil
		if result := t.assessmentPending; result != nil && result.job.id == id {
			t.recordAssessment(id, result.summary, result.result)
			t.assessmentPending = nil
		}
	}
	return r, true
}

func trainingDirectionIsAttempt(scene trainingSceneContext, d trainingDirection) bool {
	return d.Speaker == trainingTower && !(d.Action == trainingClearance && (scene.Stage == trainingReadback || scene.Pending == trainingClearance))
}

func (t *trainingOperationState) brief(op *voiceOperation, p *voiceAttachment, turn uint64, d trainingDirection) (trainingReservation, bool) {
	id := trainingInput{Operation: op, Peer: p, Turn: turn}.trainingTurn()
	if err := t.scene.beginTurn(id); err != nil {
		return trainingReservation{}, false
	}
	r, err := t.scene.direct(id, d, false)
	return r, err == nil
}

func (t *trainingOperationState) bind(r trainingReservation, p *voiceAttachment, epoch *deliveryEpoch) (trainingReservation, bool) {
	if !trainingDeliveryAuthority(r, p, epoch) {
		return trainingReservation{}, false
	}
	return t.scene.bindOutput(r, strconv.Itoa(p.output))
}

func trainingDeliveryAuthority(r trainingReservation, p *voiceAttachment, epoch *deliveryEpoch) bool {
	return p != nil && epoch != nil && p.epoch == epoch && !epoch.revoked.Load() &&
		r.ID.Peer == fmt.Sprintf("%p", p) && r.ID.Epoch == p.epochID+1
}

func (a *trainingApplication) played(op *voiceOperation, p *voiceAttachment, epoch *deliveryEpoch, r trainingReservation, evidence voiceruntime.Playback, words string) bool {
	t := a.current(op)
	return t != nil && r.ID.Operation == op.state.id && trainingDeliveryAuthority(r, p, epoch) &&
		evidence.FullyPlayed() && t.scene.delivered(r, trainingDelivery{ID: r.ID, Output: strconv.Itoa(p.output),
		Complete: evidence.Complete, Validated: evidence.Verified, Samples: evidence.Samples,
		ExpectedSamples: evidence.ExpectedSamples, Text: words})
}

func (t *trainingOperationState) startAssessment(provider *trainingProvider, in trainingInput) {
	t.assessmentFinal = &in
	t.assessmentPending = nil
	if t.assessmentCtx == nil {
		t.assessmentCtx, t.cancelAssessment = context.WithCancel(in.Operation.ctx)
	}
	job := trainingAssessmentJob{input: in, id: in.trainingTurn()}
	if !provider.enqueueAssessment(t.assessmentCtx, job) {
		t.assessmentPending = &trainingAssessmentResult{job: job, result: "unavailable"}
	}
}

func (t *trainingOperationState) receiveAssessment(op *voiceOperation, peer *voiceAttachment, result *trainingAssessmentResult) {
	if result == nil || peer == nil {
		return
	}
	in := result.job.input
	if in.Operation != op || in.Peer != peer || in.Epoch == nil || in.Epoch != peer.epoch ||
		in.Epoch.revoked.Load() || result.job.id != in.trainingTurn() {
		return
	}
	if t.recordAssessment(result.job.id, result.summary, result.result) {
		return
	}
	if final := t.assessmentFinal; final != nil && final.Turn == in.Turn && final.Item == in.Item && final.Epoch == in.Epoch {
		t.assessmentPending = result
	}
}

func (t *trainingOperationState) stopAssessment() {
	if t.cancelAssessment != nil {
		t.cancelAssessment()
		t.cancelAssessment, t.assessmentCtx = nil, nil
	}
	t.assessmentFinal, t.assessmentPending = nil, nil
}

func (t *trainingOperationState) retireEpoch() bool {
	t.stopAssessment()
	if !t.scene.voiceOwner().valid() {
		return false
	}
	// The last graded attempt may predate an intervening coaching turn.
	owner := t.scene.voiceOwner()
	if attempt := t.scene.context().Attempt; attempt != nil && attempt.ID.Operation == owner.Operation &&
		attempt.ID.Peer == owner.Peer && attempt.ID.Epoch == owner.Epoch {
		t.scene.assess(attempt.ID, trainingUnavailable, nil, false)
	}
	t.scene.interruptCurrent()
	return true
}

func (t *trainingOperationState) advanceEpoch(fence *trainingEpochFence) bool {
	return t.scene.advanceEpoch(fence.op.state.id, fmt.Sprintf("%p", fence.peer), fence.next)
}

func (t *trainingOperationState) transfer(next *voiceAttachment) {
	if t.retireEpoch() {
		t.scene.transferVoice(fmt.Sprintf("%p", next), next.epochID+1)
	}
}

func (p *trainingOperationState) recordAssessment(id trainingTurnID, summary, result string) bool {
	if p.scene == nil || !utf8.ValidString(summary) || utf8.RuneCountInString(summary) > 600 {
		return false
	}
	state := trainingAssessed
	switch result {
	case "correct", "needs_practice":
	case "unclear", "conversation":
		state = trainingUnclear
	case "unavailable":
		state = trainingUnavailable
	default:
		return false
	}
	var advisory []trainingAdvisory
	var courtesy bool
	attempt := p.scene.context().Attempt
	if state == trainingAssessed && attempt != nil && attempt.ID == id {
		advisory, courtesy = trainingAdvisories(attempt.Transcript, attempt.Stage)
	}
	if !p.scene.assess(id, state, advisory, courtesy) {
		return false
	}
	p.latestAssessment = &trainingAssessmentRecord{ID: id, Summary: summary, Result: result}
	return true
}

func (p *trainingOperationState) instructorReviewContext() object {
	snapshot := p.scene.context()
	out := instructorSceneContext(snapshot)
	if snapshot.Attempt != nil && p.latestAssessment != nil && p.latestAssessment.ID == snapshot.Attempt.ID {
		latest := out["latestAttempt"].(object)
		latest["summary"] = p.latestAssessment.Summary
		latest["result"] = p.latestAssessment.Result
	}
	if snapshot.Attempt != nil && !snapshot.Attempt.TranscriptOmitted {
		latest := out["latestAttempt"].(object)
		latest["reference"] = trainingReference(trainingInput{Text: snapshot.Attempt.Transcript, Scene: trainingSceneContext{Stage: snapshot.Attempt.Stage}})
	}
	return out
}

func trainingPromptFacts() object {
	return object{"brief": trainingLessonBrief, "initial": trainingLessonInitial,
		"clearance": trainingLessonClearance, "readback": trainingLessonReadback, "complete": trainingLessonComplete}
}

func trainingRoleInstructions() (string, string) {
	return kikiapp.TrainingRoleInstructions(trainingPromptFacts(), trainingLessonPolicy)
}

func trainingDirectorContext(input trainingInput) object {
	var pending any
	if input.Scene.Pending != "" {
		pending = input.Scene.Pending
	}
	context := object{"phase": "released", "turn": object{"turn": input.Turn, "inputItem": input.Item}, "scene": object{"stage": input.Scene.Stage, "pending": pending, "recentConversation": input.Scene.Recent}, "lesson": trainingPromptFacts(), "policy": trainingLessonPolicy, "finalTranscript": object{"text": input.Text, "unclear": false}}
	context["reference"] = trainingReference(input)
	context["sceneProtocol"] = trainingSceneProtocol(input.Scene)
	if input.Interrupted != nil {
		context["interruptedDelivery"] = input.Interrupted
	}
	if input.Draft {
		context["phase"] = "speculative"
		delete(context, "finalTranscript")
		context["provisionalTranscript"] = object{"text": input.Text, "unclear": false}
	}
	return context
}

func trainingSceneProtocol(scene trainingSceneContext) object {
	var current, pending, task any
	if scene.Pending == "" && scene.Stage != trainingComplete {
		if scene.Stage == trainingInitial {
			current = "initial_call"
		} else if scene.Stage == trainingReadback {
			current = "readback"
		}
	}
	if scene.Pending != "" {
		speaker := "tower"
		if scene.Pending == trainingBrief {
			speaker = "instructor"
		}
		pending = object{"prompt": scene.Pending, "action": scene.Pending, "speaker": speaker, "scope": "complete_prompt", "status": "not_fully_heard"}
	}
	eligible := scene.Stage != trainingComplete && scene.Pending != trainingClearance
	if eligible {
		if scene.Stage == trainingInitial {
			task = "initial_call"
		} else if scene.Stage == trainingReadback {
			task = "readback"
		}
	}
	protocol := object{"pendingDelivery": pending, "briefingDelivery": object{"eligible": eligible, "preservesStage": scene.Stage, "taskAfterFullBriefingPlayback": task}, "promptByAction": object{"brief": "brief", "instructor": nil, "clearance": "clearance", "clarify": nil, "complete": nil}, "currentTransmission": current, "transmissionScope": "one_current_turn", "retryUnit": current}
	if scene.Stage == trainingInitial && scene.Pending == "" {
		protocol["initialCallFacts"] = []string{"recipient", "callsign", "holding_short", "runway", "readiness"}
	}
	return protocol
}

func trainingReference(input trainingInput) object {
	stage := input.Scene.Stage
	if stage != trainingReadback {
		stage = trainingInitial
	}
	items, courtesy := trainingAdvisories(input.Text, stage)
	checks := make([]object, 0, len(items))
	for _, v := range items {
		checks = append(checks, object{"item": v.Item, "patternMatched": v.Matched, "referencePhrase": v.Reference})
	}
	return object{"advisory": true, "source": "lexical_patterns_not_semantic_verdict", "checks": checks, "courtesyPresent": courtesy}
}

// instructorSceneContext excludes internal operation and peer identities.
func instructorSceneContext(scene trainingSceneContext) object {
	var pending any
	if scene.Pending != "" {
		pending = scene.Pending
	}
	latest := object{"status": "none"}
	if attempt := scene.Attempt; attempt != nil {
		advisory := make([]object, 0, len(attempt.Advisory))
		for _, a := range attempt.Advisory {
			advisory = append(advisory, object{"item": a.Item, "reference": a.Reference, "matched": a.Matched})
		}
		latest = object{"status": attempt.State, "stage": attempt.Stage, "transcript": attempt.Transcript, "transcriptOmitted": attempt.TranscriptOmitted, "advisory": advisory, "courtesy": attempt.Courtesy}
	}
	return object{"stage": scene.Stage, "pending": pending, "latestAttempt": latest, "recentConversation": scene.Recent}
}

func trainingAssessmentContext(input trainingInput) object {
	var pending any
	if input.Scene.Pending != "" {
		pending = input.Scene.Pending
	}
	return object{"phase": "released", "scene": object{"stage": input.Scene.Stage, "pending": pending}, "finalTranscript": object{"text": input.Text, "unclear": false}, "lesson": object{"initial": trainingLessonInitial, "readback": trainingLessonReadback}, "policy": trainingLessonPolicy, "reference": trainingReference(input)}
}

var trainingDecimal = regexp.MustCompile(`([0-9])\.([0-9])`)
var trainingNonWord = regexp.MustCompile(`[^a-z0-9]+`)
var trainingPosition = regexp.MustCompile(`\bholding short( of)?( the)?( runway)? three one left\b`)
var trainingExtraHeading = regexp.MustCompile(`\bheading zero four zero (zero|one|two|three|four|five|six|seven|eight|nine|[0-9]+)\b`)
var trainingExtraFrequency = regexp.MustCompile(`\bpoint two (zero|one|two|three|four|five|six|seven|eight|nine|[0-9]+)\b`)
var trainingCorrection = regexp.MustCompile(`\b(heading|runway|frequency|departure)\s+((zero|one|two|three|four|five|six|seven|eight|nine|left|right|point|[0-9]+)\s+)+correction\s+(heading|runway|frequency|departure)?\s*`)

// trainingAdvisories are private lexical observations, never semantic verdicts.
func trainingAdvisories(text string, stage trainingStage) ([]trainingAdvisory, bool) {
	t := strings.ToLower(text)
	t = trainingDecimal.ReplaceAllString(t, `${1} point ${2}`)
	t = trainingNonWord.ReplaceAllString(t, " ")
	tokens := strings.Fields(t)
	digits := []string{"zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"}
	expanded := make([]string, 0, len(tokens))
	for _, token := range tokens {
		if len(token) == 1 && token[0] >= '0' && token[0] <= '9' {
			expanded = append(expanded, digits[token[0]-'0'])
			continue
		}
		switch token {
		case "11", "eleven":
			token = "one one"
		case "31l":
			token = "three one left"
		case "31r":
			token = "three one right"
		case "31":
			token = "three one"
		case "13":
			token = "one three"
		case "040", "40", "forty":
			token = "zero four zero"
		case "360":
			token = "three six zero"
		case "oh":
			token = "zero"
		case "decimal":
			token = "point"
		}
		expanded = append(expanded, token)
	}
	t = " " + strings.Join(expanded, " ") + " "
	t = strings.ReplaceAll(t, " take off ", " takeoff ")
	t = strings.ReplaceAll(t, " three sixty ", " three six zero ")
	t = strings.ReplaceAll(t, " thirty one ", " three one ")
	t = trainingCorrection.ReplaceAllString(t, `${1} `)
	has := func(phrase string) bool { return strings.Contains(t, " "+phrase+" ") }
	position := trainingPosition.MatchString(t)
	ready := (has("ready for departure") || has("ready for takeoff")) && !has("not ready")
	takeoff := (has("cleared takeoff") || has("cleared for takeoff")) && !(has("not") || has("never") || has("no") || has("aren t") || has("isn t"))
	initial := []trainingAdvisory{{Item: "Recipient", Reference: "Navy Fallon Tower", Matched: has("navy fallon tower") || has("fallon tower")}, {Item: "Callsign", Reference: "Gunfighter One One", Matched: has("gunfighter one one")}, {Item: "Position/runway", Reference: "Holding short of Runway Three One Left", Matched: position}, {Item: "Readiness", Reference: "Ready for departure or ready for takeoff", Matched: ready}}
	readback := []trainingAdvisory{{Item: "Callsign", Reference: "Gunfighter One One", Matched: has("gunfighter one one")}, {Item: "Runway", Reference: "Runway Three One Left", Matched: has("runway three one left")}, {Item: "Takeoff", Reference: "Cleared for takeoff", Matched: takeoff}, {Item: "Heading", Reference: "Heading zero four zero", Matched: has("heading zero four zero") && !trainingExtraHeading.MatchString(t)}, {Item: "Frequency", Reference: "Frequency three six zero point two", Matched: has("three six zero point two") && !trainingExtraFrequency.MatchString(t)}}
	if stage == trainingInitial {
		return initial, has("good morning")
	}
	if stage == trainingReadback {
		return readback, has("good morning")
	}
	return nil, false
}

func validTrainingDirection(d trainingDirection) bool {
	switch d.Action {
	case trainingBrief, trainingCoach:
		if d.Speaker != trainingInstructor || d.Dialogue != "" {
			return false
		}
	case trainingClearance, trainingClarify, trainingFinish:
		if d.Speaker != trainingTower || strings.TrimSpace(d.Dialogue) == "" || d.Context != "" {
			return false
		}
	default:
		return false
	}
	return true
}

// fitTrainingContext preserves the current role input and removes older
// evidence in the application's priority order when the encoder runs out of room.
func fitTrainingContext(context object, encode func(object) ([]byte, bool)) ([]byte, bool) {
	if b, ok := encode(context); ok {
		return b, true
	}
	if scene, ok := context["scene"].(object); ok {
		delete(scene, "recentConversation")
		scene["historyOmitted"] = "context_capacity"
	}
	if b, ok := encode(context); ok {
		return b, true
	}
	if _, ok := context["reference"]; ok {
		delete(context, "reference")
		context["referenceOmitted"] = "context_capacity"
	}
	if b, ok := encode(context); ok {
		return b, true
	}
	if scene, ok := context["scene"].(object); ok {
		if latest, ok := scene["latestAttempt"].(object); ok {
			delete(latest, "reference")
			delete(latest, "advisory")
			latest["referenceOmitted"] = "context_capacity"
		}
	}
	if b, ok := encode(context); ok {
		return b, true
	}
	if scene, ok := context["scene"].(object); ok {
		if latest, ok := scene["latestAttempt"].(object); ok {
			scene["latestAttempt"] = object{"status": "unavailable", "stage": latest["stage"], "evidenceOmitted": "context_capacity"}
		}
	}
	if b, ok := encode(context); ok {
		return b, true
	}
	return nil, false
}

func trainingTranscriptionHints() (prompt string, keywords, languages []string) {
	return "A training-only naval aviation radio conversation at Fallon.",
		[]string{"Navy Fallon Tower", "Gunfighter"}, []string{"en"}
}

func trainingDirectorToolDefinition() object {
	return object{"type": "function", "name": "radio_scene", "description": "Choose the current released learner turn's scenario action and natural role dialogue.", "parameters": object{"type": "object", "properties": object{"action": object{"type": "string", "enum": []string{"brief", "clearance", "clarify", "complete", "instructor"}}, "speaker": object{"type": "string", "enum": []string{"tower", "instructor"}}, "slow": object{"type": "boolean"}, "context": object{"type": "string", "maxLength": 400}, "dialogue": object{"type": "string", "maxLength": 1600}}, "required": []string{"action", "speaker", "slow", "context", "dialogue"}}}
}

func trainingAssessorToolDefinition() object {
	return object{"type": "function", "name": "private_assessment", "description": "Privately assess current shared transcript by meaning, without changing the scenario.", "parameters": object{"type": "object", "properties": object{"summary": object{"type": "string", "maxLength": 600}, "result": object{"type": "string", "enum": []string{"correct", "needs_practice", "unclear", "conversation"}}}, "required": []string{"summary", "result"}}}
}
