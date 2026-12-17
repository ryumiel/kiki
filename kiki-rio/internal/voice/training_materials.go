package voice

import (
	"context"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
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
	ctx                  context.Context
	cancel               context.CancelCauseFunc
	guidance             *instructionSet
	curriculum, material string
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
	if s.lessonMaterials != nil {
		s.lessonMaterials.end(context.Canceled)
	}
	lesson := &trainingMaterials{guidance: set, curriculum: curriculum, material: material}
	lesson.ctx, lesson.cancel = context.WithCancelCause(parent)
	s.lessonMaterials = lesson
	return lesson, nil
}

// A second registry write can invalidate the accepted registry during
// installation. Keep the old pin fenced until a live rebind, but honor
// any observed withdrawal or change of checkout immediately.
func (l *trainingMaterials) awaitReplacement(r *memory.Registry) bool {
	if r.IsCurrent() || !permitsVersion(r, l.guidance) {
		return false
	}
	// Fallon admits exactly one source.
	for _, pin := range l.guidance.pins {
		for _, src := range r.Sources {
			if _, ok := pin.Rebind(src); ok {
				return true
			}
		}
	}
	return false
}

func (l *trainingMaterials) end(reason error) {
	l.guidance.retire()
	l.cancel(reason)
}

// Build each request on the service loop, including retries and deferred
// evaluations. Only ordinary facts may enter shared context.
func (l *trainingMaterials) input(role string) (trainingInput, error) {
	if err := context.Cause(l.ctx); err != nil {
		return trainingInput{}, err
	}
	ctx, cancel := context.WithTimeout(l.ctx, generationTimeout)
	defer cancel()
	if !l.guidance.verify(ctx) {
		// A replaced registry fences all reads until the service loop
		// rebinds the same grants or observes a withdrawal.
		for _, pin := range l.guidance.pins {
			if !pin.Current() && !l.guidance.retired.Load() {
				return trainingInput{}, errInstructionPermission
			}
		}
		l.end(errInstructionRead)
		return trainingInput{}, context.Cause(l.ctx)
	}
	in := trainingInput{material: l.material}
	switch role {
	case "director":
		in.curriculum = l.curriculum
	case "instructor", "evaluator":
		in.instructions = l.guidance.compose(role, "")
	default:
		return trainingInput{}, errInstructionPermission
	}
	return in, nil
}
