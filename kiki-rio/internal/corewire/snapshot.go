package corewire

type Binding struct {
	Instance string  `json:"core_instance_id"`
	Mission  *string `json:"mission_id"`
	Revision uint64  `json:"player_revision"`
	Sequence uint64  `json:"generation"`
}

func (b Binding) Matches(current Binding) bool {
	return b.Instance != "" && b.Instance == current.Instance && b.Mission != nil && current.Mission != nil &&
		*b.Mission != "" && *b.Mission == *current.Mission && b.Revision == current.Revision && b.Sequence == current.Sequence
}

type Snapshot struct {
	PilotAlertObservation   *PilotAlertObservation `json:"pilot_alert_observation"`
	MissionTimerCompletions []string               `json:"mission_timer_completions"`
	Observation             string                 `json:"observation_id"`
	ObservationValidity     map[string]string      `json:"observation_validity"`
	ReferenceRevision       uint64                 `json:"reference_revision"`
	Binding                 Binding                `json:"binding"`
	Aircraft                *struct {
		ID      string `json:"id"`
		Profile string `json:"profile_revision"`
	} `json:"aircraft"`
	Lifecycle struct {
		Status string `json:"status"`
	} `json:"lifecycle"`
	Sources []struct {
		ID        string `json:"source_id"`
		Connected bool   `json:"connected"`
		Stale     bool   `json:"stale"`
	} `json:"sources"`
}

func (c Snapshot) Fresh(source string) bool {
	for _, candidate := range c.Sources {
		if candidate.ID == source {
			return candidate.Connected && !candidate.Stale
		}
	}
	return false
}

func (c Snapshot) Usable() bool {
	return c.Lifecycle.Status == "active" && c.Binding.Matches(c.Binding)
}

func (a Binding) SameMission(b Binding) bool {
	if a.Instance != b.Instance || a.Sequence != b.Sequence {
		return false
	}
	if a.Mission == nil || b.Mission == nil {
		return a.Mission == nil && b.Mission == nil
	}
	return *a.Mission == *b.Mission
}

func (c Snapshot) Valid() bool {
	return c.Binding.Instance != "" && c.Observation != "" && c.Lifecycle.Status != ""
}

// PilotAlertObservation is a Core-produced, mission-bound observation.
type PilotAlertObservation struct {
	NoteObservation      *NoteObservation `json:"note_observation"`
	CurrentDestinationID *string          `json:"current_destination_id"`
	OmittedCount         int              `json:"omitted_count"`
	Destinations         []struct {
		ID         string   `json:"id"`
		Label      string   `json:"label"`
		ETAMinutes *float64 `json:"eta_minutes"`
	} `json:"destinations"`
	FuelLB        *float64        `json:"fuel_lb"`
	WarningStates map[string]bool `json:"warning_states"`
}

type NoteObservation struct {
	SortieID       string   `json:"sortie_id"`
	ElapsedSeconds *float64 `json:"elapsed_seconds"`
	AltitudeFT     *float64 `json:"altitude_ft"`
	FuelLB         *float64 `json:"fuel_lb"`
	Airborne       *bool    `json:"airborne"`
	Landing        *struct {
		EventID                  string   `json:"event_id"`
		TimeBasis                string   `json:"time_basis"`
		ElapsedSeconds           *float64 `json:"elapsed_seconds"`
		FuelLB                   *float64 `json:"fuel_lb"`
		FuelSampleElapsedSeconds *float64 `json:"fuel_sample_elapsed_seconds"`
	} `json:"landing"`
}

const ManualAuthDomain = "kiki-rio/manual-core-auth/v1\x00"
