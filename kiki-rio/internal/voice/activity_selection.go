package voice

type activityStartResult uint8

const (
	activityStarted activityStartResult = iota
	activityAlreadySelected
	activityCoreUnavailable
	activityCoreAmbiguous
)

// The enrollment's revocation signal identifies its lifetime across connections.
// The logical Core ID remains stable across replacements in that lifetime.
type activityCoreBinding struct {
	enrollment <-chan struct{}
	logicalID  string
}

// Candidates come from verified Core state. Ready requires current publication
// and simulator state, which may explicitly report that no mission is running.
type activityCoreCandidate struct {
	binding      activityCoreBinding
	device       [16]byte
	name         string
	host         string
	ready        bool
	missionReady bool
}

func (c activityCoreCandidate) eligible() bool {
	if !c.ready || c.binding.logicalID == "" || c.binding.enrollment == nil {
		return false
	}
	select {
	case <-c.binding.enrollment:
		return false
	default:
		return true
	}
}

type activityCoreAvailability struct {
	ready        bool
	missionReady bool
}

// The voice event loop must serialize mutations and provide the current Core
// snapshot. Media ownership is independent of this selection.
type activitySelection struct {
	id     string
	core   activityCoreBinding
	hosted bool
}

func (s *activitySelection) start(id string, core activityCoreBinding) activityStartResult {
	if s.id != "" {
		return activityAlreadySelected
	}
	*s = activitySelection{id: id, core: core}
	return activityStarted
}

func (s *activitySelection) end(id string) bool {
	if id == "" || s.id != id {
		return false
	}
	*s = activitySelection{}
	return true
}

func (s activitySelection) isHosted() bool { return s.hosted }

func (s activitySelection) hasCore() bool {
	return s.core.enrollment != nil
}

func (s *activitySelection) revokeEnrollment(enrollment <-chan struct{}) {
	if enrollment != nil && s.core.enrollment == enrollment {
		*s = activitySelection{}
	}
}

func (s activitySelection) coreAvailability(candidates []activityCoreCandidate) activityCoreAvailability {
	if !s.hasCore() {
		return activityCoreAvailability{}
	}
	var availability activityCoreAvailability
	for _, candidate := range candidates {
		if candidate.binding != s.core || !candidate.eligible() {
			continue
		}
		if availability.ready {
			return activityCoreAvailability{}
		}
		availability = activityCoreAvailability{ready: true, missionReady: candidate.missionReady}
	}
	return availability
}

func chooseActivityCore(target string, inputDevice [16]byte, candidates []activityCoreCandidate) (activityCoreBinding, activityStartResult) {
	var preferred, remote activityCoreBinding
	var preferredCount, remoteCount int
	for _, candidate := range candidates {
		if !candidate.eligible() {
			continue
		}
		if target != "" && candidate.name != target && candidate.host != target {
			continue
		}
		if target != "" || inputDevice != ([16]byte{}) && candidate.device == inputDevice {
			preferred = candidate.binding
			preferredCount++
			continue
		}
		remote = candidate.binding
		remoteCount++
	}
	if preferredCount == 0 {
		preferred, preferredCount = remote, remoteCount
	}
	switch preferredCount {
	case 0:
		return activityCoreBinding{}, activityCoreUnavailable
	case 1:
		return preferred, activityStarted
	default:
		return activityCoreBinding{}, activityCoreAmbiguous
	}
}
