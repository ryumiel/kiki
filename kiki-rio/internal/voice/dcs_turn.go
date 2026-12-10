package voice

import (
	"context"

	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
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
	admitted        *coreContext
	observeContext  func(*coreContext)
	core            coremodule.Turn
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

type coreTurnInput struct {
	operation                    context.Context
	prompts, routing             object
	permit                       bool
	manualAuthority              context.Context
	attachment                   *integrationDCSConn
	deferBinding                 bool
	baseline, current            *coreContext
	missionVersion, missionEpoch uint64
	observe                      func(*coreContext)
}

// composeCoreTurn adapts the module turn to the service's existing output and
// provider correlation. Only the configured route can install a direct turn.
func composeCoreTurn(route coreRoute, input coreTurnInput) *dcsTurn {
	ctx, cancel := context.WithCancel(input.operation)
	turn := &dcsTurn{
		route: route, ctx: ctx, cancelCtx: cancel, routing: input.routing, prompts: input.prompts,
		actions: input.permit, attachment: input.attachment, deferDirectBind: input.deferBinding,
		manualAuthority: input.manualAuthority, observeContext: input.observe,
		missionVersion: input.missionVersion, missionEpoch: input.missionEpoch,
	}
	if turn.core.Admit(input.baseline, input.current) {
		turn.admitted = input.baseline
	}
	return turn
}

func (t *dcsTurn) retire() {
	t.dispatch.cancel()
	t.resultDispatch.cancel()
	t.cancelCtx()
}

func (t *dcsTurn) instructions() string {
	if t.relayTools == nil {
		return t.core.Instructions(t.prompts, t.routing, t.actions)
	}
	return kikiapp.DCSInstructions(kikiapp.DCSContext{
		Personal: !t.catalog.mission, Preferences: t.prompts, Actions: t.actions, Routing: t.routing,
		Publication: &t.catalog.instructions,
	})
}

func (t *dcsTurn) observationCurrent() bool {
	if t.route == nil {
		return true
	}
	return t.core.ObservationCurrent(t.ctx, t.route.readJSON)
}
