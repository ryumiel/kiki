package voice

import (
	"errors"
	"strings"
)

type trainingStage string
type trainingAction string
type trainingSpeaker string

const (
	trainingInitial    trainingStage   = "initial"
	trainingReadback   trainingStage   = "readback"
	trainingComplete   trainingStage   = "complete"
	trainingBrief      trainingAction  = "brief"
	trainingClearance  trainingAction  = "clearance"
	trainingClarify    trainingAction  = "clarify"
	trainingFinish     trainingAction  = "complete"
	trainingCoach      trainingAction  = "instructor"
	trainingTower      trainingSpeaker = "tower"
	trainingInstructor trainingSpeaker = "instructor"
)

// Fixed lesson content is derived from docs/specs/radio-training-fallon-departure.md.
const trainingLessonBrief = "You are Gunfighter One One, an F-14B at Fallon, holding short of Runway Three One Left, ready for departure. This is a training-only exercise. Call Navy Fallon Tower and report that you are ready for departure."
const trainingLessonInitial = "Navy Fallon Tower, Gunfighter One One, holding short of Runway Three One Left, ready for departure."
const trainingLessonClearance = "Gunfighter One One, Navy Fallon Tower. Wind three zero zero at eight knots. Runway Three One Left, cleared for takeoff. After departure, fly heading zero four zero. Contact Departure on three six zero point two after departure."
const trainingLessonReadback = "Gunfighter One One, Runway Three One Left, cleared for takeoff, heading zero four zero, Departure three six zero point two."
const trainingLessonComplete = "Readback correct. Drill complete."

type trainingTurnID struct {
	Operation, Peer string
	Epoch           uint64
	Turn            uint64
}

func (id trainingTurnID) valid() bool {
	return id.Operation != "" && id.Peer != "" && id.Epoch != 0 && id.Turn != 0
}

type trainingDirection struct {
	Action            trainingAction
	Speaker           trainingSpeaker
	Context, Dialogue string
	Slow              bool
}
type trainingReservation struct {
	ID     trainingTurnID
	Output string
	Action trainingAction
}
type trainingDelivery struct {
	ID                       trainingTurnID
	Output                   string
	Complete, Validated      bool
	Samples, ExpectedSamples int
	Text                     string
}
type trainingEvidenceState string

const (
	trainingNoAttempt   trainingEvidenceState = "no_attempt"
	trainingPending     trainingEvidenceState = "pending"
	trainingUnavailable trainingEvidenceState = "unavailable"
	trainingUnclear     trainingEvidenceState = "unclear"
	trainingAssessed    trainingEvidenceState = "assessed"
)

type trainingAdvisory struct {
	Item, Reference string
	Matched         bool
}
type trainingAttempt struct {
	ID                trainingTurnID
	Stage             trainingStage
	Transcript        string
	TranscriptOmitted bool
	State             trainingEvidenceState
	Advisory          []trainingAdvisory
	Courtesy          bool
}
type trainingSceneContext struct {
	Stage   trainingStage
	Pending trainingAction
	Attempt *trainingAttempt
	Recent  []string
}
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
func boundedTraining(s string, n int) string {
	r := []rune(s)
	if len(r) > n {
		return string(r[:n])
	}
	return s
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

func trainingLessonFacts() map[string]string {
	return map[string]string{"Callsign": "Gunfighter One One", "Runway": "31 Left", "Clearance": "Cleared for takeoff", "Heading": "040 degrees", "Frequency": "360.2"}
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

// trainingLessonPolicy supplies semantic guidance to the Director; observations are not verdicts.
const trainingLessonPolicy = `Require all initial call items (recipient, callsign, holding-short position and runway, readiness) or all readback items (callsign, runway, takeoff clearance, heading, frequency) in one current transmission. Navy Fallon Tower and Fallon Tower are equivalent. Ready for departure, ready for takeoff and ready to depart are equivalent. Cleared for takeoff and cleared to take off are equivalent. Equivalent spoken and written numbers preserve their value. Request departure without explicit readiness is unclear. Explicit correction replaces the earlier value; conflicting uncorrected values require clarification; negated content does not satisfy a required item. After an incorrect or incomplete attempt request the complete new transmission, never accumulate attempts. ROGER or WILCO may accompany a complete readback but cannot replace required items. Good morning is a nonblocking concision advisory only on requested review. Wind, controller name and the word Departure are optional. Help and review do not grade or advance.`
