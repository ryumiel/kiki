package voice

type trainingStage string
type trainingAction string
type trainingSpeaker string

const (
	trainingInitial    trainingStage   = "initial"
	trainingReadback   trainingStage   = "readback"
	trainingComplete   trainingStage   = "complete"
	trainingBrief      trainingAction  = "brief"
	trainingClearance  trainingAction  = "clearance"
	trainingClarify    trainingAction  = "clarify"
	trainingFinish     trainingAction  = "complete"
	trainingCoach      trainingAction  = "instructor"
	trainingTower      trainingSpeaker = "tower"
	trainingInstructor trainingSpeaker = "instructor"
)

// Fixed lesson content is derived from docs/specs/radio-training-fallon-departure.md.
const trainingLessonBrief = "You are Gunfighter One One, an F-14B at Fallon, holding short of Runway Three One Left, ready for departure. This is a training-only exercise. Call Navy Fallon Tower and report that you are ready for departure."
const trainingLessonInitial = "Navy Fallon Tower, Gunfighter One One, holding short of Runway Three One Left, ready for departure."
const trainingLessonClearance = "Gunfighter One One, Navy Fallon Tower. Wind three zero zero at eight knots. Runway Three One Left, cleared for takeoff. After departure, fly heading zero four zero. Contact Departure on three six zero point two after departure."
const trainingLessonReadback = "Gunfighter One One, Runway Three One Left, cleared for takeoff, heading zero four zero, Departure three six zero point two."
const trainingLessonComplete = "Readback correct. Drill complete."

type trainingTurnID struct {
	Operation, Peer string
	Epoch           uint64
	Turn            uint64
}

func (id trainingTurnID) valid() bool {
	return id.Operation != "" && id.Peer != "" && id.Epoch != 0 && id.Turn != 0
}

type trainingDirection struct {
	Action            trainingAction
	Speaker           trainingSpeaker
	Context, Dialogue string
	Slow              bool
}
type trainingReservation struct {
	ID     trainingTurnID
	Output string
	Action trainingAction
}
type trainingDelivery struct {
	ID                       trainingTurnID
	Output                   string
	Complete, Validated      bool
	Samples, ExpectedSamples int
	Text                     string
}
type trainingEvidenceState string

const (
	trainingNoAttempt   trainingEvidenceState = "no_attempt"
	trainingPending     trainingEvidenceState = "pending"
	trainingUnavailable trainingEvidenceState = "unavailable"
	trainingUnclear     trainingEvidenceState = "unclear"
	trainingAssessed    trainingEvidenceState = "assessed"
)

type trainingAdvisory struct {
	Item, Reference string
	Matched         bool
}
type trainingAttempt struct {
	ID                trainingTurnID
	Stage             trainingStage
	Transcript        string
	TranscriptOmitted bool
	State             trainingEvidenceState
	Advisory          []trainingAdvisory
	Courtesy          bool
}
type trainingSceneContext struct {
	Stage   trainingStage
	Pending trainingAction
	Attempt *trainingAttempt
	Recent  []string
}

func trainingLessonFacts() map[string]string {
	return map[string]string{"Callsign": "Gunfighter One One", "Runway": "31 Left", "Clearance": "Cleared for takeoff", "Heading": "040 degrees", "Frequency": "360.2"}
}

// trainingLessonPolicy supplies semantic guidance to the Director; observations are not verdicts.
const trainingLessonPolicy = `Require all initial call items (recipient, callsign, holding-short position and runway, readiness) or all readback items (callsign, runway, takeoff clearance, heading, frequency) in one current transmission. Navy Fallon Tower and Fallon Tower are equivalent. Ready for departure, ready for takeoff and ready to depart are equivalent. Cleared for takeoff and cleared to take off are equivalent. Equivalent spoken and written numbers preserve their value. Request departure without explicit readiness is unclear. Explicit correction replaces the earlier value; conflicting uncorrected values require clarification; negated content does not satisfy a required item. After an incorrect or incomplete attempt request the complete new transmission, never accumulate attempts. ROGER or WILCO may accompany a complete readback but cannot replace required items. Good morning is a nonblocking concision advisory only on requested review. Wind, controller name and the word Departure are optional. Help and review do not grade or advance.`

func boundedTraining(s string, n int) string {
	r := []rune(s)
	if len(r) > n {
		return string(r[:n])
	}
	return s
}
