package voice

import (
	"context"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/training"
)

// The first lesson uses one registered Secondary. These declarations select
// recipients only. The operator must separately approve each target.
func fallonInstructions() []instructionRef {
	return []instructionRef{
		{Source: "fallon", Path: "common.md", Role: "instructor"},
		{Source: "fallon", Path: "instructor.md", Role: "instructor"},
		{Source: "fallon", Path: "lessons/intro/guidance.md", Role: "instructor"},
		{Source: "fallon", Path: "common.md", Role: "evaluator"},
		{Source: "fallon", Path: "assessment/rubric.md", Role: "evaluator"},
	}
}

// The service loop owns the lesson. Pending consumers inherit its context,
// never the registry or another recipient's instructions.
type trainingMaterials struct {
	selectionRevision    uint64
	router               *trainingRouter
	primary              *trainingPrimary
	snapshot             training.Snapshot
	ctx                  context.Context
	cancel               context.CancelCauseFunc
	guidance             activityInstructions
	curriculum, material string
}

// Each Start allocates a distinct instance, even for the same pinned version.
// General renewal changes the request scope, never this selection.
func (s *voiceService) currentExercise(l *trainingMaterials) bool {
	selection := s.activities.selection
	return l != nil && l == s.lessonMaterials && l.selectionRevision != 0 &&
		selection.ID == ReservedTrainingActivity && selection.Revision == l.selectionRevision &&
		s.activities.client == nil && l.ctx.Err() == nil
}

type trainingInput struct {
	curriculum, material string
	instructions         string
}

func (s *voiceService) startFallon(parent context.Context) (*trainingMaterials, error) {
	r := s.memory
	if !r.IsCurrent() {
		return nil, errInstructionPermission
	}
	ctx, cancel := context.WithTimeout(parent, time.Duration(r.Limits.Millis)*time.Millisecond)
	defer cancel()
	refs := fallonInstructions()
	for _, ref := range refs {
		if !r.Excluded(ref.Source, ref.Path) {
			return nil, errInstructionPermission
		}
	}
	set, err := loadInstructions(r, ctx, "training", refs)
	if err != nil {
		return nil, err
	}
	// Use the loader's exact pin even if sync completes between reads.
	if len(set.pins) != 1 {
		return nil, errInstructionRead
	}
	var pin memory.Reference
	for _, p := range set.pins {
		pin = p
	}
	remaining := set.remaining
	read := func(path string) (string, error) {
		if r.Excluded(pin.Source().ID, path) {
			return "", errInstructionPermission
		}
		b, _, err := pin.Document(ctx, path, remaining)
		if err != nil || !utf8.Valid(b) || strings.TrimSpace(string(b)) == "" {
			return "", errInstructionRead
		}
		remaining -= len(b)
		return string(b), nil
	}
	curriculum, err := read("curriculum.md")
	if err != nil {
		return nil, err
	}
	material, err := read("lessons/intro/material.md")
	if err != nil {
		return nil, err
	}
	if ctx.Err() != nil || !set.valid() {
		return nil, errInstructionRead
	}
	lesson := &trainingMaterials{curriculum: curriculum, material: material}
	lesson.guidance.Store(set)
	lesson.snapshot = training.Snapshot{Revision: pin.Revision()}
	lesson.ctx, lesson.cancel = context.WithCancelCause(parent)
	if old := s.lessonMaterials; old != nil {
		// Replacing an active lesson must commit the new Start before
		// releasing the current attempt, review and pinned materials.
		if s.currentExercise(old) {
			if !s.bindFallonActivity(lesson) {
				s.closeLesson(lesson, errInstructionRead)
				return nil, errInstructionRead
			}
			s.retireActivityReply(&old.guidance)
		}
		s.closeLesson(old, context.Canceled)
	}
	s.lessonMaterials = lesson
	return lesson, nil
}

func (s *voiceService) closeLesson(l *trainingMaterials, reason error) {
	s.retireActivityModels(&l.guidance)
	if l.router != nil {
		l.router.job.Close()
		l.router = nil
	}
	l.guidance.held = nil
	l.guidance.Load().retire()
	l.cancel(reason)
}

// Registration targets remain separate grants. Only the lesson decision
// receives their combined instructions, never the Memory continuation.
func (l *trainingMaterials) input() (trainingInput, error) {
	if err := context.Cause(l.ctx); err != nil {
		return trainingInput{}, err
	}
	ctx, cancel := context.WithTimeout(l.ctx, generationTimeout)
	defer cancel()
	if err := l.guidance.Load().verifyRequired(ctx); err != nil {
		return trainingInput{}, err
	}
	set := l.guidance.Load()
	return trainingInput{material: l.material, curriculum: l.curriculum,
		instructions: set.compose("evaluator", set.compose("instructor", ""))}, nil
}

func (s *voiceService) endFallonActivity() {
	if l := s.lessonMaterials; l != nil && l.selectionRevision != 0 {
		s.closeLesson(l, context.Canceled)
		s.lessonMaterials = nil
	}
}

// Confirmed withdrawal goes through ordinary Activity End, including
// retirement of media whose generation finished before the final write.
func (s *voiceService) withdrawLesson(l *trainingMaterials, cause error) {
	if l != s.lessonMaterials {
		return
	}
	active := l.selectionRevision != 0
	s.closeLesson(l, cause)
	s.lessonMaterials = nil
	if active && s.activities.selection.ID == ReservedTrainingActivity && s.activities.client == nil {
		s.applyActivity(nil, object{"op": "end", "activity": ReservedTrainingActivity})
	}
}
