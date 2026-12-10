package coremodule

// PilotPolicy holds the observation-driven application state of a single
// conversation operation. Its caller serializes observations, tools and output.
type PilotPolicy struct {
	LastConditional    *ConditionalObservation
	ConditionalBinding Binding
	ConditionalAlerts  map[string]*ConditionalAlert

	LastNoteObservation *FlightNoteObservation
	NoteBinding         Binding
	NoteSortieID        string
	PendingLandingNote  *PendingLandingNote
	RememberedFlight    *NoteRecord
}

type Notice struct {
	Group string
	ID    string
	Text  string
}

// NoticeSink connects policy decisions to the operation-owned output queue.
// A discard with an empty ID retires all notices in that group.
type NoticeSink interface {
	QueueNotice(Notice)
	DiscardNotices(group, id string)
}

const (
	ConditionNotice    = "condition"
	NoteNotice         = "note"
	MissionTimerNotice = "mission"
)

func enum(values ...string) object { return object{"type": "string", "enum": values} }

func IsPilotTool(name string) bool {
	return IsConditionalTool(name) || IsFlightNoteTool(name)
}

func (p *PilotPolicy) HandleTool(name string, args object, newID func() string, store NoteStore, notices NoticeSink) object {
	if IsConditionalTool(name) {
		return p.HandleConditionalAlert(name, args, newID, notices)
	}
	if IsFlightNoteTool(name) {
		return p.HandleFlightNote(store, name, args, newID)
	}
	return object{"result": "invalid"}
}
