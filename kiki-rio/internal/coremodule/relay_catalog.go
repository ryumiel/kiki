package coremodule

import (
	"bytes"
	"encoding/json"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/voiceruntime"
)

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
	"JESTER.RADAR_RANGE_AUTO",
	"JESTER.RADAR_RANGE_25",
	"JESTER.RADAR_RANGE_50",
	"JESTER.RADAR_RANGE_100",
	"JESTER.RADAR_RANGE_200",
	"JESTER.RADAR_RANGE_400",
	"JESTER.RADAR_VSL_HIGH",
	"JESTER.RADAR_VSL_LOW",
	"JESTER.RADAR_STABILIZE_GROUND",
	"JESTER.RADAR_STABILIZE_AIRCRAFT",
	"JESTER.NAV_STEERPOINT_SP1",
	"JESTER.NAV_STEERPOINT_SP2",
	"JESTER.NAV_STEERPOINT_SP3",
	"JESTER.NAV_STEERPOINT_FP",
	"JESTER.NAV_STEERPOINT_IP",
	"JESTER.NAV_STEERPOINT_ST",
	"JESTER.NAV_STEERPOINT_HB",
	"JESTER.NAV_STEERPOINT_MAN",
	"JESTER.CREW_CHECK",
	"JESTER.CREW_LOUD_AND_CLEAR",
	"JESTER.RADAR_LOCK_AHEAD",
	"JESTER.RADAR_LOCK_AHEAD_ENEMY",
	"JESTER.RADAR_LOCK_AHEAD_FRIENDLY",
	"JESTER.RADAR_AZIMUTH_NEGATIVE_20_PERCENT",
	"JESTER.RADAR_AZIMUTH_CENTER",
	"JESTER.RADAR_AZIMUTH_POSITIVE_20_PERCENT",
	"JESTER.RADAR_ELEVATION_NEGATIVE_20_PERCENT",
	"JESTER.RADAR_ELEVATION_CENTER",
	"JESTER.RADAR_ELEVATION_POSITIVE_20_PERCENT",
	"JESTER.RADAR_ELEVATION_DEGREES",
	"JESTER.RADAR_AZIMUTH_DEGREES",
	"JESTER.RADAR_CLSN_TOGGLE",
	"JESTER.RWR_BIT",
}

var CorePublicationFlightTool = voiceruntime.FunctionDescriptor("query_flight_state", "Read current qualified Core flight instruments and tuned radios.", object{})

var ActionToolDescriptors = []object{
	voiceruntime.FunctionDescriptor("execute_comm", "Request one explicitly ordered radio action. Include the recipient only if the pilot named it. Omit it for an explicit request to use the current radio; Core validates that route. Ask for clarification when ambiguous.", object{
		"intent": enum(dcsComms...), "recipient": object{"type": "string", "maxLength": 128},
		"callsign": object{"type": "string", "maxLength": 128}, "position": object{"type": "string", "maxLength": 256},
		"fuel_state": object{"type": "string", "maxLength": 64},
	}, "intent"),
	voiceruntime.FunctionDescriptor("execute_checklist", "Request one explicit checklist action.", object{
		"intent": enum(dcsChecklists...), "action": enum("start", "advance", "abort"),
	}, "intent", "action"),
	voiceruntime.FunctionDescriptor("execute_jester", "Request an explicit Jester action. LANTIRN tracking requires index 1-100, ARC-182 tuning requires preset channel 1-30, and TACAN requires channel 1-126, band X/Y and mode TR/AA. Ask for missing parameters. RWS/TWS MAN: RADAR_ELEVATION_DEGREES absolute -74..54; RADAR_AZIMUTH_DEGREES takes degrees (right positive, RWS ±55, TWS MAN ±45) OR clock_hour (11,12,1 only). Never clamp or switch modes implicitly.", object{
		"clock_hour": object{"type": "integer", "enum": []int{11, 12, 1}},
		"degrees":    object{"type": "integer", "minimum": -74, "maximum": 55},
		"intent":     enum(dcsJester...), "index": object{"type": "integer", "minimum": 1, "maximum": 100},
		"channel": object{"type": "integer", "minimum": 1, "maximum": 126}, "band": enum("X", "Y"), "mode": enum("TR", "AA"),
	}, "intent"),
	voiceruntime.FunctionDescriptor("start_mission_timer", "Start a timer measured by mission time.", object{
		"duration_seconds": object{"type": "integer", "minimum": 1},
		"reminder":         object{"type": "string", "maxLength": 256},
	}, "duration_seconds"),
	voiceruntime.FunctionDescriptor("cancel_mission_timer", "Cancel a mission timer.", object{
		"timer_id": object{"type": "string", "minLength": 1, "maxLength": 128},
	}, "timer_id"),
}

func StructuredRelayDescriptor(value object) (object, bool) {
	if !voiceruntime.Fields(value, "id readOnly tool", "") {
		return nil, false
	}
	tool, ok := value["tool"].(object)
	if !ok || !voiceruntime.Fields(tool, "type name description parameters", "") || tool["type"] != "function" || tool["name"] != value["id"] {
		return nil, false
	}
	description, ok := tool["description"].(string)
	if !ok || description == "" || utf8.RuneCountInString(description) > 512 {
		return nil, false
	}
	known := ReadToolDescriptors
	expectedReadOnly := true
	if value["readOnly"] == false {
		known = ActionToolDescriptors
		expectedReadOnly = false
	}
	if value["readOnly"] != expectedReadOnly {
		return nil, false
	}
	for _, expected := range known {
		if expected["name"] != tool["name"] || tool["name"] == "query_flight_state" {
			continue
		}
		want, err := json.Marshal(expected["parameters"])
		got, marshalErr := json.Marshal(tool["parameters"])
		if err == nil && marshalErr == nil && bytes.Equal(want, got) {
			return value, true
		}
	}
	return nil, false
}
