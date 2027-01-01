package voice

import (
	"context"
	"encoding/json"
	"time"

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

type conversationLoader func(context.Context, *memory.Registry) (*conversationBundle, error)

// Kiki's six-file binding remains the product entry until the bundle cutover.
func loadTrainingConversation(ctx context.Context, r *memory.Registry) (*conversationBundle, error) {
	bundle, err := loadConfiguredConversation(ctx, r, "training", fallonInstructions(),
		[]string{"curriculum.md", "lessons/intro/material.md"},
		conversationOutput{Voices: map[string]string{"instructor": "instructor", "tower": "tower"}, Announcement: "instructor"})
	if err == nil {
		bundle.legacyLesson = true
	}
	return bundle, err
}

// The service loop owns the lesson. Pending consumers inherit its context,
// never the registry or another recipient's instructions.
type trainingMaterials struct {
	legacyLesson         bool
	selectionRevision    uint64
	exercise             training.Exercise
	session              trainingSession
	snapshot             training.Snapshot
	ctx                  context.Context
	cancel               context.CancelCauseFunc
	guidance             activityInstructions
	references           []activityReference
	output               conversationOutput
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
	referenceData        string
	curriculum, material string
	instructions         string
}

func loadConfiguredConversation(parent context.Context, r *memory.Registry, scope string, refs []instructionRef, paths []string, output conversationOutput) (*conversationBundle, error) {
	if !r.IsCurrent() || len(refs) == 0 || len(paths) == 0 || !output.valid() {
		return nil, errInstructionPermission
	}
	ctx, cancel := context.WithTimeout(parent, time.Duration(r.Limits.Millis)*time.Millisecond)
	defer cancel()
	for _, ref := range refs {
		if !r.Excluded(ref.Source, ref.Path) {
			return nil, errInstructionPermission
		}
	}
	set, err := loadInstructions(r, ctx, scope, refs)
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
	return readConversationReferences(ctx, r, pin, set, paths, output)
}

func (s *voiceService) startOwnedConversation(parent context.Context) (*trainingMaterials, error) {
	load := s.config.conversationLoader
	if load == nil {
		load = loadTrainingConversation
	}
	bundle, err := load(parent, s.memory)
	if err != nil {
		return nil, err
	}
	if parent.Err() != nil || bundle == nil || bundle.guidance == nil || !bundle.guidance.valid() ||
		bundle.revision == "" || len(bundle.references) == 0 || !bundle.output.valid() {
		return nil, errInstructionRead
	}
	lesson := &trainingMaterials{references: bundle.references, output: bundle.output, legacyLesson: bundle.legacyLesson}
	// Preserve the existing model input until configured references take over.
	if bundle.legacyLesson {
		lesson.curriculum, lesson.material = bundle.references[0].Text, bundle.references[1].Text
	}
	lesson.guidance.Store(bundle.guidance)
	lesson.snapshot = training.Snapshot{Revision: bundle.revision}
	lesson.ctx, lesson.cancel = context.WithCancelCause(parent)
	if old := s.lessonMaterials; old != nil {
		// Replacing an active lesson must commit the new Start before
		// releasing the existing conversation and pinned materials.
		if s.currentExercise(old) {
			if !s.bindOwnedConversation(lesson) {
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
	if !l.legacyLesson {
		data, err := json.Marshal(l.references)
		if err != nil {
			return trainingInput{}, err
		}
		var instructions string
		seen := make(map[string]bool)
		for _, ref := range set.refs {
			if !seen[ref.Role] {
				instructions = set.compose(ref.Role, instructions)
				seen[ref.Role] = true
			}
		}
		return trainingInput{instructions: instructions, referenceData: string(data)}, nil
	}
	return trainingInput{material: l.material, curriculum: l.curriculum,
		instructions: set.compose("evaluator", set.compose("instructor", ""))}, nil
}

func (s *voiceService) endOwnedConversation() {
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
