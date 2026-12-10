package voice

import (
	"errors"
	"strings"
)

type trainingScene struct {
	stage           trainingStage
	pending         trainingAction
	current         trainingTurnID
	reservation     *trainingReservation
	attempt         *trainingAttempt
	recent          []string
	clearanceIssued bool
	owner           trainingTurnID
	lastTurn        uint64
}

func newTrainingScene() *trainingScene {
	return &trainingScene{stage: trainingInitial, pending: trainingBrief}
}
func (s *trainingScene) context() trainingSceneContext {
	c := trainingSceneContext{Stage: s.stage, Pending: s.pending, Recent: append([]string(nil), s.recent...)}
	if s.attempt != nil {
		a := *s.attempt
		a.Advisory = append([]trainingAdvisory(nil), a.Advisory...)
		c.Attempt = &a
	}
	return c
}

func (s *trainingScene) preview(id trainingTurnID, words string, d trainingDirection) bool {
	shadow := *s
	if shadow.begin(id, words, true) != nil {
		return false
	}
	_, err := shadow.direct(id, d, false)
	return err == nil
}

func (s *trainingScene) voiceOwner() trainingTurnID { return s.owner }

func (s *trainingScene) interruptCurrent() { s.interrupt(s.current) }

// begin fences prior turns; attempts are recorded only for actual graded transmissions.
func (s *trainingScene) begin(id trainingTurnID, words string, attempt bool) error {
	if strings.TrimSpace(words) == "" {
		return errors.New("invalid training turn")
	}
	if err := s.beginTurn(id); err != nil {
		return err
	}
	if attempt && s.pending == "" && s.stage != trainingComplete {
		s.attempt = &trainingAttempt{ID: id, Stage: s.stage, Transcript: words, State: trainingPending}
		if len([]rune(words)) > 1600 {
			s.attempt.Transcript = ""
			s.attempt.TranscriptOmitted = true
			s.attempt.State = trainingUnavailable
		}
	}
	return nil
}

func (s *trainingScene) beginTurn(id trainingTurnID) error {
	if !id.valid() || id.Turn <= s.lastTurn || (s.owner.valid() && (id.Operation != s.owner.Operation || id.Peer != s.owner.Peer || id.Epoch != s.owner.Epoch)) {
		return errors.New("invalid training turn")
	}
	if !s.owner.valid() {
		s.owner = id
	}
	s.lastTurn, s.current, s.reservation = id.Turn, id, nil
	return nil
}
func (s *trainingScene) assess(id trainingTurnID, state trainingEvidenceState, advisory []trainingAdvisory, courtesy bool) bool {
	if s.attempt == nil || s.attempt.ID != id || id.Epoch != s.owner.Epoch || s.attempt.State != trainingPending || (state != trainingUnavailable && state != trainingUnclear && state != trainingAssessed) {
		return false
	}
	if state != trainingAssessed && len(advisory) != 0 {
		return false
	}
	if len(advisory) > 5 {
		s.attempt.State = trainingUnavailable
		return true
	}
	a := make([]trainingAdvisory, len(advisory))
	for i, v := range advisory {
		if len([]rune(v.Item)) > 80 || len([]rune(v.Reference)) > 160 {
			s.attempt.State = trainingUnavailable
			return true
		}
		a[i] = v
	}
	s.attempt.State = state
	s.attempt.Advisory = a
	s.attempt.Courtesy = courtesy
	return true
}
func (s *trainingScene) direct(id trainingTurnID, d trainingDirection, unclear bool) (trainingReservation, error) {
	invalid := func() (trainingReservation, error) {
		return trainingReservation{}, errors.New("invalid training direction")
	}
	if !id.valid() || id != s.current || s.reservation != nil || len([]rune(d.Context)) > 400 || len([]rune(d.Dialogue)) > 1600 {
		return invalid()
	}
	switch d.Action {
	case trainingBrief, trainingCoach:
		if d.Speaker != trainingInstructor || d.Dialogue != "" {
			return invalid()
		}
	case trainingClearance, trainingClarify, trainingFinish:
		if d.Speaker != trainingTower || strings.TrimSpace(d.Dialogue) == "" {
			return invalid()
		}
	default:
		return invalid()
	}
	switch d.Action {
	case trainingBrief:
		if s.stage == trainingComplete || s.pending == trainingClearance {
			return invalid()
		}
		s.pending = trainingBrief
	case trainingClearance:
		if unclear || s.stage == trainingComplete || s.pending == trainingBrief || (s.pending != trainingClearance && !(s.stage == trainingReadback && s.clearanceIssued) && (s.attempt == nil || s.attempt.ID != id || s.attempt.Stage != trainingInitial)) || (s.stage == trainingReadback && !s.clearanceIssued) {
			return invalid()
		}
		s.pending = trainingClearance
		s.clearanceIssued = true
	case trainingFinish:
		if unclear || s.stage != trainingReadback || s.pending != "" || s.attempt == nil || s.attempt.ID != id || s.attempt.Stage != trainingReadback {
			return invalid()
		}
	}
	r := trainingReservation{ID: id, Action: d.Action}
	s.reservation = &r
	return r, nil
}

// bindOutput ties a validated action to one generated output before playback.
func (s *trainingScene) bindOutput(r trainingReservation, output string) (trainingReservation, bool) {
	if output == "" || s.reservation == nil || *s.reservation != r || r.ID != s.current || r.Output != "" {
		return trainingReservation{}, false
	}
	r.Output = output
	s.reservation = &r
	return r, true
}
func (s *trainingScene) delivered(r trainingReservation, d trainingDelivery) bool {
	if s.reservation == nil || *s.reservation != r || r.ID != s.current || r.Output == "" || d.ID != r.ID || d.Output != r.Output || !d.Complete || !d.Validated || d.Samples <= 0 || d.Samples != d.ExpectedSamples {
		return false
	}
	s.reservation = nil
	s.current = trainingTurnID{}
	switch r.Action {
	case trainingBrief:
		if s.pending == trainingBrief {
			s.pending = ""
		}
	case trainingClearance:
		if s.pending == trainingClearance {
			s.pending = ""
			s.stage = trainingReadback
		}
	case trainingFinish:
		s.stage = trainingComplete
	}
	if d.Text != "" {
		s.recent = append(s.recent, boundedTraining(d.Text, 400))
		if len(s.recent) > 2 {
			s.recent = s.recent[len(s.recent)-2:]
		}
	}
	return true
}
func (s *trainingScene) interrupt(id trainingTurnID) {
	if s.current == id {
		if s.attempt != nil && s.attempt.ID == id && s.attempt.State == trainingPending {
			s.attempt.State = trainingUnavailable
		}
		s.reservation = nil
		s.current = trainingTurnID{}
	}
}

// transferVoice keeps the lesson and its previous attempt while admitting
// future turns from the selected attachment. Epoch numbers are peer-local.
func (s *trainingScene) transferVoice(peer string, epoch uint64) {
	s.owner.Peer, s.owner.Epoch = peer, epoch
	s.current = trainingTurnID{}
	s.reservation = nil
}

// advanceEpoch is called only after the coordinator retires the previous writer.
func (s *trainingScene) advanceEpoch(operation, peer string, epoch uint64) bool {
	if !s.owner.valid() || operation != s.owner.Operation || peer != s.owner.Peer || epoch <= s.owner.Epoch {
		return false
	}
	s.owner.Epoch = epoch
	s.current = trainingTurnID{}
	s.reservation = nil
	if s.attempt != nil && s.attempt.State == trainingPending {
		s.attempt.State = trainingUnavailable
	}
	return true
}

func fixtureTrainingWriter() trainingWriter { return newTrainingScene() }
