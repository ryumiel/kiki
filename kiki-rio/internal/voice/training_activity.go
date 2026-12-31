package voice

func (s *voiceService) beginFallonActivity() bool {
	return s.bindFallonActivity(s.lessonMaterials)
}

func (s *voiceService) bindFallonActivity(l *trainingMaterials) bool {
	selection := s.activities.selection
	if l == nil || l.ctx.Err() != nil || l.selectionRevision != 0 || selection.ID != ReservedTrainingActivity ||
		selection.Revision == 0 || s.activities.client != nil || s.shared.ID() == "" || l.snapshot.Revision == "" {
		return false
	}
	l.selectionRevision = selection.Revision
	if s.config.trainingSession != nil {
		l.session = s.config.trainingSession(l)
	}
	return true
}
