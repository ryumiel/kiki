package voice

import session "github.com/ryumiel/kiki/kiki-rio/internal/conversation"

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

func (b activityCoreBinding) Enrollment() <-chan struct{} { return b.enrollment }

// Candidates come from verified Core state. Ready requires current publication
// and simulator state, which may explicitly report that no mission is running.
type activityCoreCandidate struct {
	activity     string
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

type activitySelection = session.Selection[activityCoreBinding]

func coreAvailability(s activitySelection, candidates []activityCoreCandidate) activityCoreAvailability {
	if !s.HasCore() {
		return activityCoreAvailability{}
	}
	var availability activityCoreAvailability
	for _, candidate := range candidates {
		if candidate.binding != s.Core || !candidate.eligible() {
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
