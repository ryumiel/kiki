// Package training models one Rio job's lesson on its serialized event loop.
// It has no transport, timer, model or storage dependencies.
package training

import (
	"strings"
	"time"
	"unicode/utf8"
)

type Stage uint8

const (
	Briefing Stage = iota
	InitialCall
	Readback
	Complete
)

// Snapshot stands for the already validated, pinned lesson inputs.
type Snapshot struct{ Revision, Clearance, Completion string }

// Scope is issued by the live job. A new conversation or Activity selection
// gets a fresh generation, even when selecting the same lesson.
type Scope struct{ Conversation, Generation uint64 }
type LessonID struct {
	scope Scope
	run   *byte
}

type Request struct {
	Lesson   LessonID
	Turn, ID uint64
}
type Response struct {
	Request
	Stage   Stage
	Attempt uint64 // zero for a briefing
}
type Attempt struct {
	Response
	Answer     string
	Material   Snapshot
	Assessment string // empty while pending, private to the lesson
}

type Job struct {
	ended  bool
	starts map[Scope]LessonID
	active *lesson
	voice  string
	epoch  uint64
}
type lesson struct {
	id               LessonID
	material         Snapshot
	stage            Stage
	turns            map[uint64]Response
	attempts         []Attempt
	current          Response
	pendingClearance uint64
	delivery         *delivery
	reservations     map[uint64]bool
}

func (j *Job) Start(scope Scope, material Snapshot) (LessonID, bool) {
	if j.ended || scope.Conversation == 0 || scope.Generation == 0 {
		return LessonID{}, false
	}
	if id, ok := j.starts[scope]; ok {
		return id, false
	}
	if j.active != nil || material.Revision == "" || material.Clearance == "" || material.Completion == "" {
		return LessonID{}, false
	}
	if j.starts == nil {
		j.starts = make(map[Scope]LessonID)
	}
	id := LessonID{scope, new(byte)}
	j.starts[scope] = id
	j.active = &lesson{id: id, material: material, turns: make(map[uint64]Response), reservations: make(map[uint64]bool)}
	return id, true
}

// End handles explicit End and required Instruction revocation. It
// invalidates all outstanding requests, including callbacks queued
// before cancellation. The caller owns cancellation of external work.
func (j *Job) End(id LessonID) bool {
	if j.active == nil || j.active.id != id {
		return false
	}
	j.active = nil
	return true
}
func (j *Job) RestartConversation() { j.active = nil }
func (j *Job) Close()               { *j = Job{ended: true} }

// FailRequest covers required service loss before a reservation exists.
// Once admitted, only a failure bound to that delivery can retire it.
func (j *Job) FailRequest(r Response) Outcome {
	if j.active == nil || j.active.delivery != nil || r.Lesson != j.active.id || r != j.active.current {
		return Ignored
	}
	j.End(r.Lesson)
	return Failed
}

// SelectVoice receives an explicit selection with a fresh media epoch.
// Merely joining the job supplies no selection event.
func (j *Job) SelectVoice(device string, epoch uint64) {
	if j.ended || device == "" || epoch <= j.epoch {
		return
	}
	j.Disconnect(j.voice, j.epoch)
	j.voice, j.epoch = device, epoch
}
func (j *Job) Disconnect(device string, epoch uint64) {
	if device == "" || device != j.voice || epoch != j.epoch {
		return
	}
	j.voice = ""
	if l := j.active; l != nil {
		l.delivery = nil
		l.current = Response{}
	}
}

// Input receives ordered, finalized, already separated ordinary turns.
// Help and review never enter this path. A pending prompt takes priority
// over grading, including on the first ordinary turn after interruption.
func (j *Job) Input(r Request, text string) (Response, bool) {
	l := j.active
	if l == nil || r.Lesson != l.id || r.ID == 0 || r.Turn == 0 {
		return Response{}, false
	}
	if old, ok := l.turns[r.Turn]; ok {
		if old.Request != r {
			return Response{}, false
		}
		return old, false
	}
	if j.voice == "" || l.delivery != nil || l.stage == Complete || strings.TrimSpace(text) == "" {
		return Response{}, false
	}
	response := Response{Request: r, Stage: l.stage}
	if l.pendingClearance != 0 {
		response.Attempt = l.pendingClearance
	} else if l.stage != Briefing {
		response.Attempt = uint64(len(l.attempts) + 1)
		l.attempts = append(l.attempts, Attempt{Response: response, Answer: text, Material: l.material})
	}
	l.current = response
	l.turns[r.Turn] = response
	return response, true
}

func (j *Job) Assess(r Response, result string) bool {
	l := j.active
	if l == nil || r.Attempt == 0 || r.Attempt > uint64(len(l.attempts)) || result == "" {
		return false
	}
	a := &l.attempts[r.Attempt-1]
	if a.Response != r || a.Assessment != "" {
		return false
	}
	a.Assessment = result
	return true
}

// Review returns the latest attempt by value to the private review path.
func (j *Job) Review(id LessonID) (Attempt, bool) {
	l := j.active
	if l == nil || l.id != id || len(l.attempts) == 0 {
		return Attempt{}, false
	}
	return l.attempts[len(l.attempts)-1], true
}

type Action uint8

const (
	Brief Action = iota + 1
	Clarify
	Clear
	Finish
)

type Decision struct {
	Action Action
	Line   string
	Slow   bool
}
type Playback struct {
	Response
	Reservation, Operation, Epoch, Output uint64
}
type delivery struct {
	Playback
	decision               Decision
	deadline               time.Time
	preview, final, played bool
}

const maxDecisionRunes = 1600

func (l *lesson) allows(d Decision) bool {
	if strings.TrimSpace(d.Line) == "" || !utf8.ValidString(d.Line) || utf8.RuneCountInString(d.Line) > maxDecisionRunes {
		return false
	}
	switch d.Action {
	case Brief:
		return l.stage == Briefing
	case Clarify:
		return (l.stage == InitialCall || l.stage == Readback) && l.pendingClearance == 0
	case Clear:
		return l.stage == InitialCall && d.Line == l.material.Clearance
	case Finish:
		return l.stage == Readback && d.Line == l.material.Completion
	}
	return false
}

// Match the native director_preview boundary on already decoded speech.
// Punctuation following a digit may be part of a number.
func completePhrase(line string) bool {
	var previous rune
	count := 0
	for offset, r := range line {
		count++
		if count > maxDecisionRunes {
			return false
		}
		if count >= 12 && strings.ContainsRune(".!?,;:", r) && (previous < '0' || previous > '9') {
			return offset+1 == len(line) // all accepted delimiters are ASCII
		}
		previous = r
	}
	return false
}

// AdmitPreview is the only path that can reserve speech while the Director
// is still streaming. The terminal must subsequently confirm the prefix.
func (j *Job) AdmitPreview(p Playback, d Decision, now time.Time) bool {
	return d.Action == Clarify && completePhrase(d.Line) && j.admit(p, d, true, now)
}

// DirectorResult is the completed role request, before speech synthesis.
// The speech operation still needs its own terminal and measured playback.
type DirectorResult struct {
	Response
	Decision
	Success bool
}

func (j *Job) AdmitFinal(p Playback, result DirectorResult, now time.Time) bool {
	return result.Success && result.Response == p.Response && j.admit(p, result.Decision, false, now)
}
func (j *Job) admit(p Playback, d Decision, preview bool, now time.Time) bool {
	l := j.active
	if l == nil || j.voice == "" || p.Epoch != j.epoch || p.Response != l.current || p.Lesson != l.id ||
		p.Reservation == 0 || p.Operation == 0 || p.Output == 0 || l.delivery != nil || l.reservations[p.Reservation] || !l.allows(d) {
		return false
	}
	l.reservations[p.Reservation] = true
	if d.Action == Clear {
		l.pendingClearance = p.Attempt
	}
	l.delivery = &delivery{Playback: p, decision: d, preview: preview, deadline: now.Add(time.Minute)}
	return true
}

type Outcome uint8

const (
	Ignored Outcome = iota
	Waiting
	Heard
	Failed
)

type Fact uint8

const (
	Terminal        Fact = iota + 1 // speech succeeded and the Director confirmed the final decision
	FullPlayback                    // exact, measured, complete output only
	PartialPlayback                 // onset, partial audio or a complete preview phrase
	Interrupted
	ServiceFailed
	Deadline
)

// Apply joins two independent facts for the same reservation. The runtime
// supplies a clock and delivers deadline events even in the absence of audio.
func (j *Job) Apply(p Playback, f Fact, final Decision, now time.Time) Outcome {
	l := j.active
	if l == nil || l.delivery == nil || l.delivery.Playback != p {
		return Ignored
	}
	d := l.delivery
	if !now.Before(d.deadline) || f == ServiceFailed {
		j.End(l.id)
		return Failed
	}
	switch f {
	case Interrupted:
		l.delivery = nil
		l.current = Response{}
		return Ignored
	case Terminal:
		if d.final {
			return Ignored
		}
		if final.Action != d.decision.Action || final.Slow != d.decision.Slow ||
			(!d.preview && final.Line != d.decision.Line) || (d.preview && !strings.HasPrefix(final.Line, d.decision.Line)) || !l.allows(final) {
			j.End(l.id)
			return Failed
		}
		d.final = true
	case FullPlayback:
		d.played = true
	default:
		return Ignored
	}
	if !d.final || !d.played {
		return Waiting
	}
	l.delivery = nil
	l.current = Response{}
	l.pendingClearance = 0
	switch d.decision.Action {
	case Brief:
		l.stage = InitialCall
	case Clear:
		l.stage = Readback
	case Finish:
		l.stage = Complete
	}
	return Heard
}
