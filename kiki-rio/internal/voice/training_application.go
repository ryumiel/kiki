package voice

import (
	"context"
	"fmt"
	"strconv"
	"unicode/utf8"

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
