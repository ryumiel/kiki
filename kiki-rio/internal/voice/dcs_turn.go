package voice

import (
	"context"
	"encoding/json"
	"sync"
	"sync/atomic"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
)

type dcsTurn struct {
	missionVersion  uint64
	missionEpoch    uint64
	commonOnly      bool
	deferDirectBind bool
	relayTools      []object
	catalog         *publicationTurn
	actions         bool
	attachment      *integrationDCSConn
	manualAuthority context.Context
	route           coreRoute
	ctx             context.Context
	cancelCtx       context.CancelFunc
	dispatch        providerDispatch
	resultDispatch  providerDispatch
	prompts         object
	routing         object
	baseline        atomic.Pointer[coreContext]
	admitted        *coreContext
	observeContext  func(*coreContext)
	observed        atomic.Pointer[dcsObservation]
	reads           sync.Mutex
	readResults     map[string]ownedDCSRead
	coreTools       atomic.Pointer[ownedCoreCatalog]
}

const ownedDCSReadLimit = 3

type ownedDCSRead struct {
	result, delivered object
	deadline          time.Time
	name, arguments   string
	observation       *dcsObservation
}

type dcsToolCall struct {
	publicationTool *publishedTool
	coreDescriptor  object
	ItemID          string `json:"id"`
	Name            string `json:"name"`
	CallID          string `json:"call_id"`
	Arguments       string `json:"arguments"`
}

func (c dcsToolCall) readOnly() bool {
	if c.publicationTool != nil {
		return c.publicationTool.descriptor["readOnly"] == true
	}
	if c.coreDescriptor != nil {
		return c.coreDescriptor["readOnly"] == true
	}
	return false
}

var dcsComms = []string{
	"COMMS.TANKER_REQUEST_REFUEL", "COMMS.AWACS_DECLARE", "COMMS.AWACS_PICTURE",
	"COMMS.BALL_CALL", "COMMS.MARSHAL_CHECKIN", "COMMS.GROUND_POWER_ON", "COMMS.ATC_INBOUND",
}

var dcsChecklists = []string{"CHK.STARTUP", "CHK.TAKEOFF", "CHK.LANDING", "CHK.REFUEL"}

var dcsJester = []string{
	"JESTER.RADAR_TWS", "JESTER.RADAR_RWS", "JESTER.RADAR_PULSE_STT", "JESTER.RADAR_PD_STT",
	"JESTER.RADAR_SPOTLIGHT", "JESTER.RADAR_MODE_AUTO", "JESTER.RADAR_BREAK_LOCK",
	"JESTER.WEAPON_PHOENIX", "JESTER.WEAPON_SPARROW", "JESTER.WEAPON_SIDEWINDER", "JESTER.WEAPON_GUN",
	"JESTER.NAV_TACAN", "JESTER.NAV_WPT_NEXT", "JESTER.NAV_WPT_PREV", "JESTER.DATALINK_ON", "JESTER.DATALINK_OFF",
	"JESTER.CM_CHAFF", "JESTER.CM_FLARE", "JESTER.CM_ECM", "JESTER.SILENCE", "JESTER.UNSILENCE",
	"JESTER.CREW_EJECT_WARNING", "JESTER.LANTIRN_AUTO_DESIGNATE_ON", "JESTER.LANTIRN_AUTO_DESIGNATE_OFF",
	"JESTER.PAUSE", "JESTER.RESUME", "JESTER.LANTIRN_TRACK_UNIT", "JESTER.LANTIRN_TRACK_ZONE",
	"JESTER.LANTIRN_STOP_TRACKING", "JESTER.TUNE_ARC182_PRESET", "JESTER.TUNE_TACAN",
}

func enum(values ...string) object { return object{"type": "string", "enum": values} }

func dcsTool(name, description string, properties object, required ...string) object {
	if required == nil {
		required = []string{}
	}
	return object{"type": "function", "name": name, "description": description, "parameters": object{
		"type": "object", "properties": properties, "required": required, "additionalProperties": false,
	}}
}

var corePublicationFlightTool = dcsTool("query_flight_state", "Read current qualified Core flight instruments and tuned radios.", object{})

var dcsActions = []object{
	dcsTool("execute_comm", "Request one explicitly ordered radio action. Include the recipient only if the pilot named it. Omit it for an explicit request to use the current radio; Core validates that route. Ask for clarification when ambiguous.", object{
		"intent": enum(dcsComms...), "recipient": object{"type": "string", "maxLength": 128},
		"callsign": object{"type": "string", "maxLength": 128}, "position": object{"type": "string", "maxLength": 256},
		"fuel_state": object{"type": "string", "maxLength": 64},
	}, "intent"),
	dcsTool("execute_checklist", "Request one explicit checklist action.", object{
		"intent": enum(dcsChecklists...), "action": enum("start", "advance", "abort"),
	}, "intent", "action"),
	dcsTool("execute_jester", "Request an explicit Jester action. Tracking requires index 1-100, ARC-182 tuning requires preset channel 1-30, and TACAN requires channel 1-126, band X/Y and mode TR/AA. Ask for missing parameters.", object{
		"intent": enum(dcsJester...), "index": object{"type": "integer", "minimum": 1, "maximum": 100},
		"channel": object{"type": "integer", "minimum": 1, "maximum": 126}, "band": enum("X", "Y"), "mode": enum("TR", "AA"),
	}, "intent"),
	dcsTool("start_mission_timer", "Start a timer measured by mission time.", object{
		"duration_seconds": object{"type": "integer", "minimum": 1},
		"reminder":         object{"type": "string", "maxLength": 256},
	}, "duration_seconds"),
	dcsTool("cancel_mission_timer", "Cancel a mission timer.", object{
		"timer_id": object{"type": "string", "minLength": 1, "maxLength": 128},
	}, "timer_id"),
}

// directCoreTurn captures the bound observation and peer authority at Commit.
func (s *voiceService) directCoreTurn(in *inputLease) *dcsTurn {
	ctx, cancel := context.WithCancel(s.operation.ctx)
	attachment, _ := in.origin.conn.(*integrationDCSConn)
	dcs := &dcsTurn{
		route: s.config.dcs, ctx: ctx, cancelCtx: cancel, routing: in.routing, prompts: s.state.prompts,
		actions: s.operation.dcsActions && in.origin.dcsActions, attachment: attachment,
		// Commit-driven direct turns settle unsupported proposals through the Core catalog handler.
		deferDirectBind: s.config.respondsOnCommit,
	}
	op := s.operation
	dcs.observeContext = func(current *coreContext) {
		s.post(op.ctx, dcsContextUpdate{operation: op, current: current})
	}
	if in.origin.manualAuthenticated && s.operation.origin == in.origin {
		dcs.manualAuthority = in.origin.manualAuthority
	}
	if current := s.operation.dcsCurrent; in.dcsStart != nil && current != nil && current.usable() && in.dcsStart.Binding.matches(current.Binding) {
		dcs.baseline.Store(in.dcsStart)
		dcs.admitted = in.dcsStart
	}
	dcs.missionVersion = s.operation.dcsMissionVersion
	dcs.missionEpoch = s.operation.dcsMissionEpoch
	return dcs
}

func (t *dcsTurn) retire() {
	t.dispatch.cancel()
	t.resultDispatch.cancel()
	t.cancelCtx()
}

func (t *dcsTurn) instructions() string {
	turn := kikiapp.DCSContext{
		Personal:    t.catalog != nil && !t.catalog.mission,
		Preferences: t.prompts, Actions: t.actions, Routing: t.routing,
	}
	if t.relayTools != nil {
		turn.Publication = &t.catalog.instructions
	} else if baseline := t.baseline.Load(); baseline != nil {
		turn.CockpitIdentity = object{"binding": baseline.Binding, "observation_id": baseline.Observation}
	}
	return kikiapp.DCSInstructions(turn)
}

func (t *dcsTurn) handle(settlement context.Context, call dcsToolCall) object {
	if !t.bindCoreDescriptor(&call) {
		return dcsOutcome("rejected", "unsupported_tool")
	}
	if !call.readOnly() {
		ctx, cancel := context.WithTimeout(t.ctx, providerIOTimeout)
		defer cancel()
		return t.handleUncached(ctx, settlement, call, nil)
	}
	t.reads.Lock()
	defer t.reads.Unlock()
	if read, ok := t.readResults[call.CallID]; ok {
		if !read.matches(call) {
			return dcsOutcome("rejected", "invalid_arguments")
		}
		return read.result
	}
	if len(t.readResults) >= ownedDCSReadLimit {
		return dcsOutcome("rejected", "read_budget_exceeded")
	}
	if t.readResults == nil {
		t.readResults = make(map[string]ownedDCSRead, ownedDCSReadLimit)
	}
	deadline := time.Now().Add(providerIOTimeout)
	ctx, cancel := context.WithDeadline(t.ctx, deadline)
	defer cancel()
	read := ownedDCSRead{deadline: deadline, name: call.Name, arguments: normalizedDCSArguments(call.Arguments)}
	read.result = t.handleUncached(ctx, settlement, call, &read.observation)
	t.readResults[call.CallID] = read
	return read.result
}

func (r ownedDCSRead) matches(call dcsToolCall) bool {
	return r.name == call.Name && r.arguments == normalizedDCSArguments(call.Arguments)
}

func normalizedDCSArguments(raw string) string {
	var arguments any
	if json.Unmarshal([]byte(raw), &arguments) == nil {
		if normalized, err := json.Marshal(arguments); err == nil {
			return string(normalized)
		}
	}
	return raw
}

func (t *dcsTurn) hasOwnedRead(call dcsToolCall) bool {
	t.bindCoreDescriptor(&call)
	if !call.readOnly() {
		return false
	}
	t.reads.Lock()
	defer t.reads.Unlock()
	_, known := t.readResults[call.CallID]
	return known
}

func (t *dcsTurn) canOfferMoreReads() bool {
	t.reads.Lock()
	defer t.reads.Unlock()
	return len(t.readResults) < ownedDCSReadLimit
}

func (t *dcsTurn) handleUncached(ctx, settlement context.Context, call dcsToolCall, observation **dcsObservation) object {
	var args object
	if json.Unmarshal([]byte(call.Arguments), &args) != nil || args == nil {
		return dcsOutcome("rejected", "invalid_arguments")
	}
	baseline := t.baseline.Load()
	if baseline == nil || !baseline.usable() {
		return dcsOutcome("unavailable", "core_context_unavailable")
	}
	if t.coreTools.Load() == nil {
		return dcsOutcome("unavailable", "core_catalog_unavailable")
	}
	return t.callCoreTool(ctx, settlement, call, args, *baseline, observation)
}

func (t *dcsTurn) currentResult(call dcsToolCall, result object) object {
	t.bindCoreDescriptor(&call)
	if !call.readOnly() {
		ctx, cancel := context.WithTimeout(t.ctx, providerIOTimeout)
		defer cancel()
		return t.qualifyResult(ctx, call, result, nil)
	}
	t.reads.Lock()
	defer t.reads.Unlock()
	read, counted := t.readResults[call.CallID]
	if !counted || !read.matches(call) {
		return result
	}
	if read.delivered != nil {
		return read.delivered
	}
	ctx, cancel := context.WithDeadline(t.ctx, read.deadline)
	defer cancel()
	read.delivered = t.qualifyResult(ctx, call, result, read.observation)
	t.readResults[call.CallID] = read
	return read.delivered
}

func (t *dcsTurn) qualifyResult(ctx context.Context, call dcsToolCall, result object, pending *dcsObservation) object {
	if !call.readOnly() || pending == nil {
		return result
	}
	if t.baseline.Load() == nil {
		return dcsOutcome("unavailable", "observation_withdrawn")
	}
	current, err := readCoreContext(ctx, t.route)
	if err != nil {
		if t.observed.Load() != nil {
			return dcsOutcome("unavailable", "observation_withdrawn")
		}
		return dcsOutcome("unavailable", "core_observation_unavailable")
	}
	if t.baseline.Load() == nil {
		return dcsOutcome("unavailable", "observation_withdrawn")
	}
	if !pending.proof.Binding.matches(current.Binding) || current.Lifecycle.Status != "active" {
		return dcsOutcome("unavailable", "context_changed")
	}
	if !pending.matches(current) || !t.matchesObservations(current) {
		return dcsOutcome("unavailable", "observation_withdrawn")
	}
	t.rememberObservation(pending)
	// Publish the proof before checking the turn again. A context update
	// racing with publication either sees the proof or clears the baseline.
	if t.baseline.Load() == nil {
		return dcsOutcome("unavailable", "observation_withdrawn")
	}
	return result
}

// observationProof is issued by Core together with a read. Each scope token
// remains valid until Core publishes a different token for that scope.
type observationProof struct {
	Binding coreBinding       `json:"binding"`
	Scopes  map[string]string `json:"scopes"`
}

func decodeObservationProof(value any) (observationProof, bool) {
	raw, err := json.Marshal(value)
	if err != nil {
		return observationProof{}, false
	}
	var wire struct {
		Binding map[string]json.RawMessage `json:"binding"`
		Scopes  map[string]string          `json:"scopes"`
	}
	if json.Unmarshal(raw, &wire) != nil || wire.Binding == nil || len(wire.Scopes) == 0 {
		return observationProof{}, false
	}
	for _, name := range []string{"core_instance_id", "mission_id", "generation", "player_revision"} {
		if field, ok := wire.Binding[name]; !ok || string(field) == "null" {
			return observationProof{}, false
		}
	}
	var proof observationProof
	if json.Unmarshal(raw, &proof) != nil || !proof.validFor(proof.Binding) {
		return observationProof{}, false
	}
	return proof, true
}

func (p observationProof) validFor(binding coreBinding) bool {
	if !p.Binding.matches(binding) || len(p.Scopes) == 0 {
		return false
	}
	for scope, token := range p.Scopes {
		if scope == "" || token == "" {
			return false
		}
	}
	return true
}

func (p observationProof) matches(binding coreBinding, validity map[string]string) bool {
	if !p.validFor(binding) || validity == nil {
		return false
	}
	for scope, token := range p.Scopes {
		if scope == "" || token == "" || validity[scope] != token {
			return false
		}
	}
	return true
}

type dcsObservation struct {
	proof    observationProof
	previous *dcsObservation
}

func (t *dcsTurn) rememberObservation(observation *dcsObservation) {
	// Reads are serialized by the owner, and this link is immutable after publication.
	observation.previous = t.observed.Load()
	t.observed.Store(observation)
}

func (t *dcsTurn) matchesObservations(fresh coreContext) bool {
	observation := t.observed.Load()
	return observation == nil || observation.matches(fresh)
}

func (t *dcsTurn) observationCurrent() bool {
	observation := t.observed.Load()
	if observation == nil {
		return true
	}
	ctx, cancel := context.WithTimeout(t.ctx, time.Second)
	defer cancel()
	fresh, err := readCoreContext(ctx, t.route)
	return err == nil && observation.matches(fresh)
}

func (o *dcsObservation) matches(fresh coreContext) bool {
	if o.previous != nil && !o.previous.matches(fresh) {
		return false
	}
	return fresh.Lifecycle.Status == "active" && o.proof.matches(fresh.Binding, fresh.ObservationValidity)
}
