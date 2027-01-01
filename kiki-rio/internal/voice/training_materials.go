package voice

import (
	"context"
	"encoding/json"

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

// Kiki selects one definition. Its full designation set stays reserved even
// when the pinned definition selects only some of the approved instructions.
func loadTrainingConversation(ctx context.Context, r *memory.Registry) (*conversationBundle, error) {
	return readActivityBundle(ctx, r, definitionBinding{
		scope: "training", source: "fallon", path: "activity.yaml", designations: fallonInstructions(),
	})
}

// The service loop owns the lesson. Pending consumers inherit its context,
// never the registry or another recipient's instructions.
type trainingMaterials struct {
	selectionRevision uint64
	exercise          training.Exercise
	session           trainingSession
	snapshot          training.Snapshot
	ctx               context.Context
	cancel            context.CancelCauseFunc
	guidance          activityInstructions
	references        []activityReference
	output            conversationOutput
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
	referenceData string
	instructions  string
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
	lesson := &trainingMaterials{references: bundle.references, output: bundle.output}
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
