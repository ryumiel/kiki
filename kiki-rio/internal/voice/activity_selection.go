package voice

type activityKind uint8

const (
	activityNone activityKind = iota
	activityDCS
	activityFlightTraining
	activityClient
)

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
	kind activityKind
	core activityCoreBinding
}

func (s *activitySelection) startDCS(target string, inputDevice [16]byte, candidates []activityCoreCandidate) activityStartResult {
	if s.kind != activityNone {
		return activityAlreadySelected
	}
	core, result := chooseActivityCore(target, inputDevice, candidates)
	if result == activityStarted {
		*s = activitySelection{kind: activityDCS, core: core}
	}
	return result
}

func (s *activitySelection) startFlightTraining() activityStartResult {
	if s.kind != activityNone {
		return activityAlreadySelected
	}
	*s = activitySelection{kind: activityFlightTraining}
	return activityStarted
}

func (s *activitySelection) end(kind activityKind) bool {
	if s.kind == activityNone || s.kind != kind {
		return false
	}
	*s = activitySelection{}
	return true
}

func (s *activitySelection) revokeEnrollment(enrollment <-chan struct{}) {
	if s.kind == activityDCS && s.core.enrollment == enrollment {
		*s = activitySelection{}
	}
}

func (s activitySelection) coreAvailability(candidates []activityCoreCandidate) activityCoreAvailability {
	if s.kind != activityDCS {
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
