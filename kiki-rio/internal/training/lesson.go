// Package training models one Rio job's lesson on its serialized event loop.
// It has no transport, timer, model or storage dependencies.
package training

import (
	"strings"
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
type Snapshot struct{ Revision string }

// Scope is issued by the live job. A new conversation or Activity selection
// gets a fresh generation, even when selecting the same lesson.
type Scope struct {
	Conversation string
	Generation   uint64
}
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
}
type lesson struct {
	id       LessonID
	material Snapshot
	stage    Stage
	turns    map[uint64]Response
	attempts []Attempt
	current  Response
	final    Decision
	pending  Decision
	original uint64
}

func (j *Job) Start(scope Scope, material Snapshot) (LessonID, bool) {
	if j.ended || scope.Conversation == "" || scope.Generation == 0 {
		return LessonID{}, false
	}
	if id, ok := j.starts[scope]; ok {
		return id, false
	}
	if j.active != nil || material.Revision == "" {
		return LessonID{}, false
	}
	if j.starts == nil {
		j.starts = make(map[Scope]LessonID)
	}
	id := LessonID{scope, new(byte)}
	j.starts[scope] = id
	j.active = &lesson{id: id, material: material, turns: make(map[uint64]Response)}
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

func (j *Job) Scene(id LessonID) (Stage, bool) {
	if j.active == nil || j.active.id != id {
		return 0, false
	}
	return j.active.stage, true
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
	if l.stage == Complete || strings.TrimSpace(text) == "" {
		return Response{}, false
	}
	response := Response{Request: r, Stage: l.stage}
	if l.pending.Action != 0 {
		response.Attempt = l.original
	} else if l.stage != Briefing {
		response.Attempt = uint64(len(l.attempts) + 1)
		l.attempts = append(l.attempts, Attempt{Response: response, Answer: text, Material: l.material})
	}
	l.current, l.final = response, Decision{}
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

const maxDecisionRunes = 1600

func (l *lesson) allows(d Decision) bool {
	if strings.TrimSpace(d.Line) == "" || strings.ContainsRune(d.Line, 0) || !utf8.ValidString(d.Line) || utf8.RuneCountInString(d.Line) > maxDecisionRunes {
		return false
	}
	switch d.Action {
	case Brief:
		return l.stage == Briefing
	case Clarify:
		return l.stage == InitialCall || l.stage == Readback
	case Clear:
		return l.stage == InitialCall
	case Finish:
		return l.stage == Readback
	}
	return false
}

// Pending reports whether the current lesson still needs full playback of
// an accepted instruction. Only Input and Repeat bind it to a new request.
func (j *Job) Pending(id LessonID) bool {
	l := j.active
	return l != nil && l.id == id && l.pending.Action != 0
}

// Repeat returns the instruction that was interrupted. Replaying it never
// creates another assessment, even when voice moves to another device.
func (j *Job) Repeat(r Response) (Decision, bool) {
	l := j.active
	if l == nil || r.Lesson != l.id || r != l.current || l.pending.Action == 0 {
		return Decision{}, false
	}
	return l.pending, true
}

// Final accepts one complete instruction for the current response. The
// common output path binds its completion callback to this exact response.
func (j *Job) Final(r Response, d Decision) bool {
	l := j.active
	if l == nil || r.Lesson != l.id || r != l.current || l.final.Action != 0 || !l.allows(d) ||
		(l.pending.Action != 0 && l.pending != d) {
		return false
	}
	// Transfer an interrupted decision to this response. Only an
	// interruption can put it back. Failed synthesis has no playback.
	l.final, l.pending, l.original = d, Decision{}, 0
	return true
}

// Interrupt discards the response while retaining any required instruction.
func (j *Job) Interrupt(r Response) bool {
	l := j.active
	if l == nil || r.Lesson != l.id || r != l.current {
		return false
	}
	if l.final.Action != 0 && l.final.Action != Clarify {
		l.pending, l.original = l.final, r.Attempt
	}
	l.current, l.final = Response{}, Decision{}
	return true
}

// Played receives only full playback verified by Rio for this response.
func (j *Job) Played(r Response) bool {
	l := j.active
	if l == nil || r.Lesson != l.id || r != l.current || l.final.Action == 0 {
		return false
	}
	switch l.final.Action {
	case Brief:
		l.stage = InitialCall
	case Clear:
		l.stage = Readback
	case Finish:
		l.stage = Complete
	}
	l.current, l.final, l.pending, l.original = Response{}, Decision{}, Decision{}, 0
	return true
}
