package voice

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"maps"
	"net"
	"reflect"
	"slices"
	"strconv"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

func TestSavedProgramOriginRetirementAndWriterClaim(t *testing.T) {
	for _, trial := range []string{"epoch_first", "detach_first", "authority_first", "operation_first", "setting_first", "writer_first", "writer_first_unknown"} {
		t.Run(trial, func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			t.Cleanup(cancel)
			newPeer := func() *voiceAttachment {
				conn, remote := net.Pipe()
				t.Cleanup(func() { conn.Close(); remote.Close() })
				p := &voiceAttachment{
					attachment: &attachment{hello: true}, conn: conn, epoch: &deliveryEpoch{},
					out: make(chan deliveryItem, 4), capabilityNegotiated: true,
					capabilityProvider:   newConversationID(),
					capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})},
				}
				p.programAuthority.Store(true)
				return p
			}
			origin, provider := newPeer(), newPeer()
			opCtx, cancelOp := context.WithCancel(ctx)
			t.Cleanup(cancelOp)
			op := &voiceOperation{ctx: opCtx, cancel: cancelOp}
			s := &voiceService{
				ctx: ctx, events: make(chan any, 4), current: origin,
				peers:    map[*voiceAttachment]struct{}{origin: {}, provider: {}},
				retiring: make(map[*voiceAttachment]struct{}),
			}
			if trial == "operation_first" {
				s.operation = op
			}
			s.shared.Open()
			publication := &capabilityPublication{peer: provider, revision: newConversationID()}
			provider.publication = publication
			definition := object{
				"id": "test_program", "readOnly": false, "saved_program": object{"success": "started"},
				"tool": object{"parameters": object{"properties": object{}, "required": []any{}}},
			}
			settingsEntered, allowSettings := make(chan struct{}), make(chan struct{})
			var settingChanged atomic.Bool
			writeEntered, allowWrite := make(chan struct{}), make(chan struct{})
			wire := make(chan []byte, 4)
			provider.conn = &savedProgramWriterConn{Conn: provider.conn, write: func(data []byte) (int, error) {
				close(writeEntered)
				select {
				case <-allowWrite:
					wire <- slices.Clone(data)
					return len(data), nil
				case <-ctx.Done():
					return 0, ctx.Err()
				}
			}}
			authorization := &capabilityAuthorization{
				origin: origin, operation: op, epoch: origin.epoch, expires: time.Now().Add(time.Minute),
				claimWithPolicy: func(claim func() bool) bool {
					close(settingsEntered)
					select {
					case <-allowSettings:
						return !settingChanged.Load() && claim()
					case <-ctx.Done():
						return false
					}
				},
			}
			var outcomes []string
			if !s.invokeDeviceCapability(capabilitySelection{publication, definition}, s.shared.ID(), newConversationID(), object{},
				func(result, _ string, _ object) { outcomes = append(outcomes, result) }, authorization) {
				t.Fatal("could not queue the saved-program call")
			}
			call := s.capabilityCalls["1"]
			defer call.timer.Stop()
			done := make(chan error, 1)
			close(provider.out)
			go func() { done <- s.writeDelivery(provider) }()
			waitForFrontendSignal(t, settingsEntered, "writer did not reach settings read")

			retire := func() {
				t.Helper()
				retired := make(chan struct{})
				go func() {
					switch trial {
					case "detach_first":
						s.detach(origin)
					case "authority_first":
						origin.withdrawProgramAuthority()
					case "operation_first":
						s.end()
					default:
						s.retireEpoch(authorization.epoch)
					}
					close(retired)
				}()
				waitForFrontendSignal(t, retired, "origin retirement waited for settings or transport IO")
			}

			want, writes := "rejected", 0
			switch trial {
			case "epoch_first", "detach_first", "authority_first", "operation_first":
				retire()
				close(allowSettings)
			case "setting_first":
				settingChanged.Store(true)
				close(allowSettings)
			default:
				close(allowSettings)
				waitForFrontendSignal(t, writeEntered, "writer did not claim the queued call")
				settingChanged.Store(true)
				retire()
				want, writes = "executed", 1
			}
			close(allowWrite)
			select {
			case err := <-done:
				if err != nil {
					t.Fatal(err)
				}
			case <-time.After(time.Second):
				t.Fatal("writer did not stop")
			}
			if len(wire) != writes {
				t.Fatalf("invoke frames = %d, want %d", len(wire), writes)
			}
			result := command{data: object{
				"call_id": call.id, "conversation_id": s.shared.ID(), "provider_id": provider.capabilityProvider,
				"publication_id": publication.revision, "result": "executed", "output": object{"status": "started"},
			}}
			switch trial {
			case "epoch_first", "detach_first", "authority_first", "operation_first", "setting_first":
				select {
				case event := <-s.events:
					if event != (capabilityExpired{call.id}) {
						t.Fatalf("unexpected event: %v", event)
					}
					s.retireCapability(call, true)
				default:
					t.Fatal("no settlement queued for the skipped write")
				}
			case "writer_first":
				s.receiveCapabilityResult(origin, result)
				if len(outcomes) != 0 {
					t.Fatal("origin settled the provider's call")
				}
				s.receiveCapabilityResult(provider, result)
			case "writer_first_unknown":
				s.retireCapability(call, true)
				want = "unknown"
			}
			s.receiveCapabilityResult(provider, result)
			if !slices.Equal(outcomes, []string{want}) || len(s.capabilityCalls) != 0 || len(wire) != writes {
				t.Fatalf("outcomes=%v pending=%d invoke frames=%d", outcomes, len(s.capabilityCalls), len(wire))
			}
		})
	}
}

type savedProgramWriterConn struct {
	net.Conn
	write func([]byte) (int, error)
}

func (c *savedProgramWriterConn) Write(data []byte) (int, error) { return c.write(data) }

func TestSavedProgramVoiceDecision(t *testing.T) {
	for _, tc := range []struct {
		text string
		wire string
		want savedProgramDecision
	}{
		{"Confirm command.", `[{"bytes":[67,111,110,102,105,114,109],"logprob":-0.01},{"bytes":[32,99,111,109,109,97,110,100,46],"logprob":-0.02}]`, savedProgramApprove},
		{"Cancel command", `[{"bytes":[67,97,110,99,101,108,32,99,111,109,109,97,110,100],"logprob":-0.01}]`, savedProgramDeny},
		{"Confirm command", `null`, savedProgramUnclear},
		{"Confirm command", `[{"bytes":[67,111,110,102,105,114,109,32,99,111,109,109,97,110,100],"logprob":-0.5}]`, savedProgramUnclear},
		{"Confirm command", `[{"bytes":[67,111,110,102,105,114,109,32,99,111,109,109,97,110,100]}]`, savedProgramUnclear},
		{"Confirm command", `[{"bytes":[67,97,110,99,101,108,32,99,111,109,109,97,110,100],"logprob":-0.01}]`, savedProgramUnclear},
		{"Confirm command", `[{"bytes":[67,111,110,102,105,114,109],"logprob":-0.01}]`, savedProgramUnclear},
		{"Confirm command?", `[{"bytes":[67,111,110,102,105,114,109,32,99,111,109,109,97,110,100,63],"logprob":-0.01}]`, savedProgramUnclear},
		{"Confirm or cancel?", `[{"bytes":[67,111,110,102,105,114,109,32,111,114,32,99,97,110,99,101,108,63],"logprob":-0.01}]`, savedProgramUnclear},
	} {
		t.Run(tc.text+"/"+tc.wire, func(t *testing.T) {
			var tokens []savedProgramASRToken
			if err := json.Unmarshal([]byte(tc.wire), &tokens); err != nil {
				t.Fatal(err)
			}
			if got := classifySavedProgramReply(tc.text, reliableSavedProgramTranscript(tc.text, tokens), "flight_log"); got != tc.want {
				t.Fatalf("decision = %v, want %v", got, tc.want)
			}
		})
	}
}

func TestSavedProgramASROnlyUsesCompleteCoverageForItsItem(t *testing.T) {
	raw := func(text string, score float64) []byte {
		wire, err := json.Marshal(savedProgramFinal("ignored", text, score))
		if err != nil {
			t.Fatal(err)
		}
		return wire
	}
	const final = `{"type":"conversation.item.input_audio_transcription.completed","transcript":"Confirm command"}`
	asr := make(savedProgramASR)
	asr.add("old-item", "Confirm", raw("Confirm", -0.01))
	asr.add("new-item", " command", raw(" command", -0.01))
	if asr.finish("new-item", "Confirm command", []byte(final)) {
		t.Fatal("accepted scores from different items")
	}
	asr.add("current", "Confirm", raw("Confirm", -0.01))
	asr.add("current", " command", raw(" command", -0.02))
	if !asr.finish("current", "Confirm command", []byte(final)) ||
		asr.finish("current", "Confirm command", []byte(final)) {
		t.Fatal("delta evidence did not cover the final once")
	}
}

func TestSavedProgramClarificationDoesNotTreatApprovalAsAStringValue(t *testing.T) {
	target := savedProgramCancelTarget{command: "flight_log", device: "Office PC"}
	matchesClarifiedInput := func(text, field string, value any) bool {
		return assessSavedProgramAnswer(text, true, field, target).matchesValue(value)
	}
	for _, text := range []string{"Cancel, please?", "\"Cancel the command\"", "No, cancel it?"} {
		if kind, _ := savedProgramCancellation(text, target); kind == savedAnswerCancel {
			t.Fatalf("unexpected cancellation: %q", text)
		}
	}
	for _, text := range []string{"No, cancel the saved program.", "Please don't execute the saved program", "Cancel Flight Log", "Please abort the flight-log"} {
		if assessSavedProgramAnswer(text, true, "title", target).kind != savedAnswerCancel || classifySavedProgramReply(text, true, "flight_log") != savedProgramDeny {
			t.Fatalf("pending clarification and confirmation disagreed on cancellation: %q", text)
		}
	}
	for _, text := range []string{"Cancel?", "Cancel Flight Log?", "Cancel Flight Log if needed", "Cancel Mission Log"} {
		if assessSavedProgramAnswer(text, true, "title", target).kind != savedAnswerUnclearCancellation ||
			classifySavedProgramReply(text, true, "flight_log").kind != savedDecisionUnclear || matchesClarifiedInput(text, "title", text) {
			t.Fatalf("ambiguous cancellation did not remain unresolved: %q", text)
		}
	}
	for _, command := range []string{"my_flight_log", "flight_log_now"} {
		if classifySavedProgramReply("Cancel "+spokenProgramName(command), true, command) != savedProgramDeny {
			t.Fatalf("failed to match the exact registration %q", command)
		}
	}
	for _, text := range []string{"Cancel Flight Log on OFFICE-PC", "Cancel the saved command on Office PC"} {
		if assessSavedProgramAnswer(text, true, "title", target).kind != savedAnswerCancel {
			t.Fatalf("did not bind the full cancellation target %q", text)
		}
	}
	for _, text := range []string{"Cancel Flight Log on Hangar PC", "Cancel a different command on Office PC"} {
		if assessSavedProgramAnswer(text, true, "title", target).kind != savedAnswerUnclearCancellation || matchesClarifiedInput(text, "title", text) {
			t.Fatalf("treated the other target as the pending cancellation or as a value: %q", text)
		}
	}
	if matchesClarifiedInput("Yes", "title", "Yes") || matchesClarifiedInput("Yes?", "enabled", true) {
		t.Fatal("accepted an approval or question as a field value")
	}
	if !matchesClarifiedInput("Title is Yes", "title", "Yes") || !matchesClarifiedInput("Yes", "enabled", true) {
		t.Fatal("rejected an explicit field value")
	}
	for _, control := range []string{"Cancel", "Stop", "Abort", "Never mind"} {
		if matchesClarifiedInput(control, "title", control) {
			t.Fatalf("accepted cancellation as a field value: %q", control)
		}
	}
	if !matchesClarifiedInput("Title is Cancel", "title", "Cancel") || !matchesClarifiedInput("Title is Abort", "title", "Abort") ||
		!matchesClarifiedInput("Title is Cancel Flight Log", "title", "Cancel Flight Log") {
		t.Fatal("rejected an explicitly named cancellation word used as a field value")
	}
	if !matchesClarifiedInput("No", "enabled", false) ||
		!matchesClarifiedInput(`Title is "Test Flight so long as clearance holds"`, "title", "Test Flight so long as clearance holds") ||
		!matchesClarifiedInput(`Title is "Bus Stop"`, "title", "Bus Stop") {
		t.Fatal("rejected a boolean answer or explicitly bounded literal")
	}
	if matchesClarifiedInput("Test Flight so long as clearance holds", "title", "Test Flight so long as clearance holds") {
		t.Fatal("accepted a conditional reply as an unquoted field value")
	}
	for _, phrase := range []string{"Search and Rescue", "Before Sunrise", "Flight  Briefing", "Members Only", "Bus Stop Training"} {
		if !matchesClarifiedInput(phrase, "title", phrase) || !exactSpokenProgramValue(phrase, phrase, true) {
			t.Errorf("rejected the clear multiword literal %q", phrase)
		}
	}
	for _, phrase := range []string{"Test Flight once clearance arrives", "Test Flight and then run it", `"Test Flight" once cleared`, "Training only with clearance",
		"Test Flight do not run yet", "Do not run yet Test Flight", "After I say go"} {
		if matchesClarifiedInput(phrase, "title", phrase) || exactSpokenProgramValue(phrase, phrase, true) {
			t.Errorf("treated the possible condition %q as a value", phrase)
		}
	}
	if !matchesClarifiedInput("one hundred and one", "count", float64(101)) {
		t.Error("rejected a complete spoken number")
	}
	if !matchesClarifiedInput(`Title is "Test Flight do not run yet"`, "title", "Test Flight do not run yet") ||
		!matchesClarifiedInput(`Title is "Cancel Flight Log on Office PC"`, "title", "Cancel Flight Log on Office PC") {
		t.Fatal("rejected a quoted value containing control language")
	}
	for _, value := range []any{float64(101), true} {
		phrase := fmt.Sprint(value) + " do not run yet"
		canClarify, condition := canClarifySavedProgramValue(phrase, value)
		if !canClarify || !condition || exactSpokenProgramValue(phrase, value, true) || matchesClarifiedInput(phrase, "input", value) {
			t.Errorf("did not hold the recognized control alongside %T", value)
		}
	}
}

func TestSavedProgramDeviceChoicesKeepsCompatibleCandidates(t *testing.T) {
	choices := make([]capabilitySelection, 0, 3)
	for _, device := range []string{"Knight", "Night", "Nite"} {
		kind := "string"
		if device == "Nite" {
			kind = "integer"
		}
		definition := object{
			"id": "flight_log", "saved_program": object{"device": device},
			"tool": dcsTool("flight_log", "Save a title.", object{"title": object{"type": kind}}),
		}
		definition["tool"].(object)["parameters"].(object)["required"] = []any{}
		choices = append(choices, capabilitySelection{&capabilityPublication{}, definition})
	}
	proposal := &savedProgramProposal{command: "flight_log", device: "Knight", inputs: object{"title": "Practice"}}
	devices := savedProgramDeviceChoices(`Run flight log on Knight with title "Practice"`, proposal, choices)
	if len(devices) != 2 || devices[0].publication != choices[0].publication || devices[1].publication != choices[1].publication {
		t.Fatalf("expected both compatible provider choices, got %+v", devices)
	}
}

func TestSavedProgramSemanticReplyMustDistinguishEveryOtherMeaning(t *testing.T) {
	choices := []capabilitySelection{
		{definition: object{"id": "full", "tool": dcsTool("export_project", "Export the entire project.", object{})}},
		{definition: object{"id": "summary", "tool": dcsTool("export_summary", "Export the project summary.", object{})}},
		{definition: object{"id": "coordinates", "tool": dcsTool("export_coordinates", "Export the hole coordinates.", object{})}},
	}
	for _, choice := range choices {
		choice.definition["tool"].(object)["parameters"].(object)["required"] = []any{}
	}
	if savedProgramReplyDistinguishes("Either export is fine", "Export it", choices[0], choices) ||
		savedProgramReplyDistinguishes("The project", "Export it", choices[0], choices) ||
		savedProgramReplyDistinguishes("Hole coordinates, not the entire project", "Export it", choices[0], choices) {
		t.Fatal("a partial or negated description resolved competing meanings")
	}
	if !savedProgramReplyDistinguishes("The entire project", "Export it", choices[0], choices) ||
		!savedProgramReplyDistinguishes("Everything together", "Export it", choices[0], choices) ||
		!savedProgramReplyDistinguishes("Export the entire project including sketches and hole coordinates", "Export it", choices[0], choices) ||
		!savedProgramReplyDistinguishes("Hole coordinates, not the entire project", "Export it", choices[2], choices) {
		t.Fatal("a clear positive description did not resolve the selected action")
	}
}

func TestSavedProgramSemanticChoiceUsesToolMeaningAndFullDevice(t *testing.T) {
	whole := capabilitySelection{definition: object{
		"id": "export", "tool": dcsTool("export_project", "Export the entire project.", object{}),
		"saved_program": object{"device": "Hangar PC"},
	}}
	holes := capabilitySelection{definition: object{
		"id": "export", "tool": dcsTool("export_coordinates", "Export the hole coordinates.", object{}),
		"saved_program": object{"device": "Hangar"},
	}}
	choices := []capabilitySelection{whole, holes}
	for _, choice := range choices {
		choice.definition["tool"].(object)["parameters"].(object)["required"] = []any{}
	}
	const unresolved = "Export the entire project or the hole coordinates"
	if len(savedProgramExplicitActionChoices(unresolved, whole, choices)) != 1 ||
		savedProgramReplyDistinguishes(unresolved, "Export it", whole, choices) ||
		!savedProgramReplyDistinguishes("Everything together", "Export it", whole, choices) {
		t.Fatal("shared routing ID obscured different advertised meanings")
	}
	const request = "Export the entire project on Hangar PC"
	deviceProposal := func(device string) *savedProgramProposal {
		return &savedProgramProposal{command: "export", device: device}
	}
	if !savedProgramSemanticDevice(request, deviceProposal("Hangar PC"), choices) || savedProgramSemanticDevice(request, deviceProposal("Hangar"), choices) {
		t.Fatal("a registered device prefix obscured the full requested device")
	}
	for _, tt := range []struct {
		request, proposed string
		want              bool
	}{
		{"Export the entire project on ThinkPad", "", false},
		{"Export the entire project on ThinkPad", "Hangar PC", false},
		{"Export the entire project on Hangar Backup", "Hangar", false},
		{"Export the entire project using Hangar Backup", "Hangar", false},
		{"On Hangar Backup, export the entire project", "Hangar", false},
		{"On my Hangar PC export the entire project", "Hangar PC", true},
		{"Export the entire project", "", true},
		{"Export the hole coordinates from the drawing", "", true},
		{"Export the project based on the notes using the existing layout", "", true},
		{`Export the project named "Flight on ThinkPad"`, "", true},
	} {
		if got := savedProgramSemanticDevice(tt.request, deviceProposal(tt.proposed), choices); got != tt.want {
			t.Errorf("request %q with proposal %q: got %t, want %t", tt.request, tt.proposed, got, tt.want)
		}
	}
	backup := capabilitySelection{definition: object{
		"id": "backup", "tool": dcsTool("backup_files", "Back up files.", object{}),
		"saved_program": object{"device": "Hangar"},
	}}
	if savedProgramSemanticDevice("On Hangar Backup, export the entire project", deviceProposal("Hangar"), append(choices, backup)) {
		t.Fatal("an unrelated action shortened the unavailable fronted target to a registered alias")
	}
	backupProposal := &savedProgramProposal{command: "backup", device: "Hangar"}
	if savedProgramSemanticDevice("On Hangar Backup, please back up the flight log", backupProposal, append(choices, backup)) ||
		!savedProgramSemanticDevice("On Hangar, please back up the flight log", backupProposal, append(choices, backup)) {
		t.Fatal("the nominated action altered the complete device label before a comma")
	}
}

func TestSavedProgramSemanticNamedAndWithValuesBothBind(t *testing.T) {
	selection := capabilitySelection{definition: object{
		"tool": dcsTool("export_project", "Export the project.", object{
			"project": object{"type": "string"}, "destination": object{"type": "string"},
		}),
	}}
	text := "Export the project named Search and Rescue with destination Archive"
	proposal := savedProgramProposal{inputs: object{"project": "Search and Rescue", "destination": "Archive"}}
	if !semanticSavedProgramInputs(text, proposal, selection) {
		t.Fatal("two correctly bound values were not accepted")
	}
	proposal.inputs["project"] = "Different Project"
	if semanticSavedProgramInputs(text, proposal, selection) {
		t.Fatal("a matching destination hid an overwritten project name")
	}
	for _, trial := range []struct {
		text, value string
		valid, held bool
	}{
		{"Export project Test Flight or Training Flight", "Test Flight or Training Flight", true, true},
		{`Export project "Test Flight or Training Flight"`, "Test Flight or Training Flight", true, false},
		{"Export project Test Flight", "Test Flight", true, false},
		{`Export project "Test Flight"`, "Training Flight", false, false},
		{`Export project: "Test Flight"`, "Training Flight", false, false},
		{`Project "Test Flight", export it`, "Training Flight", false, false},
		{`Export project is "Test Flight"`, "Training Flight", false, false},
		{`Project "Test Flight", export it`, "Test Flight", true, false},
		{`Export project "Test Flight" destination named "Archive"`, "Training Flight", false, false},
	} {
		proposal.inputs = object{"project": trial.value, "destination": "Archive"}
		in, ok := semanticSavedProgramInputEvidence(trial.text, proposal, selection)
		if ok != trial.valid || trial.held && in != (savedProgramUnresolvedInput{field: "project", condition: true}) ||
			!trial.held && in.field != "" {
			t.Fatalf("%q: input evidence %+v, valid %t", trial.text, in, ok)
		}
	}
	proposal.inputs = object{"project": "Test Flight", "destination": "Archive if cleared"}
	quoted := `Export project "Test Flight" with destination "Archive if cleared"`
	if in, ok := semanticSavedProgramInputEvidence(quoted, proposal, selection); !ok || in.field != "" {
		t.Fatalf("another field's quoted text qualified the project value: %+v, valid %t", in, ok)
	}
	if in, ok := semanticSavedProgramInputEvidence(`Export project "Test Flight" if cleared`, proposal, selection); !ok ||
		in != (savedProgramUnresolvedInput{field: "project", condition: true}) {
		t.Fatalf("actual condition after the quoted project was lost: %+v, valid %t", in, ok)
	}
}

func TestSavedProgramModelToolKeepsAllIdentifiersWhenCompactCatalogOverflows(t *testing.T) {
	s := &voiceService{operation: &voiceOperation{programASR: true}, peers: make(map[*voiceAttachment]struct{})}
	for peerIndex := range MaxVoiceAttachments {
		p := &voiceAttachment{
			attachment: &attachment{hello: true}, capabilityNegotiated: true,
			capabilityEnrollment: capabilityEnrollment{device: [16]byte{byte(peerIndex)}, revoked: make(chan struct{})},
		}
		p.programAuthority.Store(true)
		p.publication = &capabilityPublication{peer: p}
		s.peers[p] = struct{}{}
		for entry := range 15 {
			id := fmt.Sprintf("archive_%038d_%d", peerIndex*15+entry, peerIndex)
			p.publication.descriptors = append(p.publication.descriptors, object{
				"id": id, "tool": dcsTool("export_"+id, strings.Repeat("a", 490)+strconv.Itoa(entry), object{"label": object{"type": "string"}}, "label"),
				"saved_program": object{"device": fmt.Sprintf("Desk %d", peerIndex)},
			})
		}
	}
	tool, choices := s.programTool(false)
	if tool == nil || len(choices) != MaxVoiceAttachments*15 {
		t.Fatalf("tool=%v, choice count=%d", tool != nil, len(choices))
	}
	properties := tool["parameters"].(object)["properties"].(object)
	catalog, _ := tool["parameters"].(object)["anyOf"].([]object)
	ids := properties["command"].(object)["enum"].([]string)
	devices := properties["device"].(object)["enum"].([]string)
	if len(catalog) != len(choices) || len(ids) != len(choices) || len(devices) != MaxVoiceAttachments || len(tool["description"].(string)) > 8192 {
		t.Fatalf("lost registered identifiers or exceeded description budget: %d/%d", len(ids), len(devices))
	}
	for _, choice := range choices {
		if !slices.Contains(ids, choice.definition["id"].(string)) || !slices.Contains(devices, choice.definition["saved_program"].(object)["device"].(string)) {
			t.Fatal("an authenticated choice was unavailable to the model", choice.definition["id"])
		}
		advertised := choice.definition["tool"].(object)
		if !slices.ContainsFunc(catalog, func(option object) bool {
			fields := option["properties"].(object)
			return fields["command"].(object)["enum"].([]string)[0] == choice.definition["id"] &&
				fields["device"].(object)["enum"].([]string)[0] == choice.definition["saved_program"].(object)["device"] &&
				option["title"] == advertised["name"] && option["description"] == advertised["description"] &&
				reflect.DeepEqual(fields["inputs"].(object)["anyOf"].([]object)[0], advertised["parameters"])
		}) {
			t.Fatal("the model lost exact tool metadata", choice.definition["id"])
		}
	}
}

func TestSavedProgramProtectedVoiceConfirmation(t *testing.T) {
	for _, trial := range []string{
		"approve_after_unclear", "deny", "confirmation_disabled", "inherited_off", "lost_result",
		"shortcut_dispatched", "shortcut_partial", "shortcut_lost_result",
		"registration_changed", "registration_rejects_inputs", "registration_adds_competitor", "direct_input_mismatch", "direct_weak_asr", "direct_missing_asr",
		"direct_command_prefix", "direct_competing_command_period", "direct_unquoted_condition", "direct_single_word", "direct_no_inputs",
		"readback_case_changed", "readback_spaces_changed", "readback_command_collision", "readback_input_collision",
		"readback_target_collision",
		"registration_during_nomination", "invalid_registration_during_nomination",
		"optional_prefix_conflict", "competitor_withdrawn_during_nomination", "readback_homophone",
		"clarify_input", "clarify_input_extra", "clarify_input_republished", "clarify_input_unrelated", "clarify_input_wrong_item", "clarify_input_multiple",
		"clarify_command_homophone", "clarify_device", "clarify_device_competitor_withdrawn",
		"clarify_device_competing_command", "cross_provider_homophones_direct", "cross_provider_homophones_readback",
		"clarify_input_cancellation", "clarify_input_abort", "clarify_input_ungrounded", "clarify_input_numeric", "cross_provider_one_won", "unrelated_registration_readback",
		"clarify_input_same_provider_homophones", "clarify_replacement_forced_approval",
		"clarify_named_device_competing_command", "clarify_device_with_unresolved_value", "clarify_input_decimal",
		"clarify_device_mixed_types", "clarify_prefix_with_unresolved_value",
		"clarify_input_slot", "cross_provider_distinct_devices", "clarify_input_then_republish", "clarify_input_then_republish_invalid",
		"deny_abort", "deny_cancel", "deny_stop",
		"deny_saved_program", "clarify_input_cancel_saved_program", "exact_homophone_fields_never", "exact_homophone_fields_always",
		"deny_named_program", "clarify_input_cancel_named_program", "clarify_input_cancel_named_literal",
		"ate_homophone_never", "eight_homophone_always", "model_homophone_always", "model_uncertain_title",
		"clear_multiword_never", "clear_multiword_always", "clarify_input_spoken_hundred",
		"clarify_device_cancel_named", "direct_only_with_condition",
		"deny_named_target", "clarify_input_cancel_named_target", "direct_control_suffix", "direct_control_prefix",
		"semantic_project_never", "semantic_project_always", "semantic_ambiguous_exports", "semantic_explicit_alternatives", "semantic_conditional_echo",
		"semantic_overridden_project", "semantic_overridden_mixed_fields", "semantic_omitted_device", "semantic_named_device", "semantic_unavailable_device", "semantic_device_in_title",
		"semantic_same_id_remote", "semantic_same_id_equivalent", "semantic_same_id_ambiguous", "semantic_same_id_disjunction", "semantic_equivalent_remotes", "semantic_shared_device_alias",
		"semantic_republished", "semantic_input_choices", "semantic_destination_choices", "semantic_quoted_choice", "semantic_quoted_override", "semantic_possessive_device", "semantic_contrast",
		"semantic_ambiguous_value_followup",
		"semantic_unknown_device_alias", "semantic_target_omitted", "semantic_device_adjuncts", "semantic_logger_particle",
		"cross_provider_same_device", "cross_provider_same_device_after_command", "clarify_input_slot_required", "clarify_input_slot_then_missing",
		"exact_homophone_never", "exact_homophone_always", "exact_homophone_after_republish", "clarify_input_compound_cancel", "clarify_input_cancel_command", "clarify_input_cancel_please", "clarify_input_cancel_punctuation", "clarify_input_multiword", "clarify_input_named_multiword", "clarify_input_large_catalog",
	} {
		t.Run(trial, func(t *testing.T) {
			f := newRealtimeFixture(t, func(ln net.Listener) net.Listener {
				return savedProgramSettingsListener{&capabilityFixtureListener{Listener: ln}, trial != "inherited_off" && trial != "deny"}
			})
			shortcut := strings.HasPrefix(trial, "shortcut_")
			var commandFeatures []string
			if shortcut {
				commandFeatures = []string{savedShortcutsFeature}
			}
			requester, initial := savedProgramPeer(t, f.ln, true, commandFeatures...)
			executor, _ := savedProgramPeer(t, f.ln, true, commandFeatures...)
			legacy, _ := savedProgramPeer(t, f.ln, false)
			policy := "always"
			switch trial {
			case "confirmation_disabled", "direct_input_mismatch", "direct_weak_asr", "direct_missing_asr",
				"clarify_input", "clarify_input_extra", "clarify_input_republished", "clarify_input_unrelated", "clarify_input_wrong_item", "clarify_input_multiple",
				"clarify_command_homophone", "clarify_device", "clarify_device_competitor_withdrawn",
				"clarify_device_competing_command", "cross_provider_homophones_direct", "clarify_input_cancellation", "clarify_input_abort", "clarify_input_ungrounded", "clarify_input_numeric", "cross_provider_one_won", "clarify_input_same_provider_homophones",
				"clarify_named_device_competing_command", "clarify_device_with_unresolved_value", "clarify_input_decimal",
				"clarify_device_mixed_types", "clarify_prefix_with_unresolved_value",
				"direct_command_prefix", "direct_competing_command_period", "direct_unquoted_condition", "direct_single_word", "direct_no_inputs",
				"optional_prefix_conflict", "competitor_withdrawn_during_nomination", "clarify_input_slot", "cross_provider_distinct_devices",
				"cross_provider_same_device", "cross_provider_same_device_after_command", "clarify_input_slot_required", "clarify_input_slot_then_missing",
				"exact_homophone_never", "exact_homophone_fields_never", "clarify_input_compound_cancel", "clarify_input_cancel_command", "clarify_input_cancel_please", "clarify_input_cancel_punctuation", "clarify_input_cancel_saved_program", "clarify_input_multiword", "clarify_input_large_catalog":
				policy = "never"
			case "approve_after_unclear", "inherited_off":
				policy = "inherit"
			case "clarify_input_cancel_named_program", "clarify_input_cancel_named_literal", "ate_homophone_never", "clear_multiword_never", "model_uncertain_title", "clarify_input_spoken_hundred", "clarify_device_cancel_named", "direct_only_with_condition", "clarify_input_cancel_named_target", "direct_control_suffix", "direct_control_prefix":
				policy = "never"
			case "semantic_same_id_remote", "semantic_same_id_equivalent", "semantic_same_id_ambiguous", "semantic_same_id_disjunction", "semantic_equivalent_remotes", "semantic_shared_device_alias", "semantic_republished", "semantic_input_choices", "semantic_destination_choices", "semantic_quoted_choice", "semantic_quoted_override", "semantic_possessive_device", "semantic_contrast", "semantic_ambiguous_value_followup":
				policy = "never"
			case "semantic_unknown_device_alias", "semantic_target_omitted", "semantic_device_adjuncts", "semantic_logger_particle":
				policy = "never"
			case "semantic_project_never", "semantic_ambiguous_exports", "semantic_explicit_alternatives", "semantic_conditional_echo", "semantic_overridden_project", "semantic_overridden_mixed_fields", "semantic_omitted_device", "semantic_named_device", "semantic_unavailable_device", "semantic_device_in_title":
				policy = "never"
			}
			publication := object{"type": capabilityPublish, "context": map[string]any{}, "request_id": 2, "capabilities": []object{{
				"id": "flight_log", "readOnly": false,
				"saved_program": object{"device": "Office PC", "confirmation": policy, "success": "completed", "feedback": "quiet"},
				"tool":          dcsTool("flight_log", "Write a flight label.", object{"title": object{"type": "string"}}),
			}}}
			descriptor := publication["capabilities"].([]object)[0]
			proof := "completed"
			if shortcut {
				proof = "dispatched"
				descriptor["saved_program"].(object)["success"] = proof
				if trial == "shortcut_dispatched" {
					descriptor["saved_program"].(object)["feedback"] = "spoken"
				}
				descriptor["tool"] = dcsTool("flight_log", "Send the flight log shortcut.", object{})
			}
			if trial == "semantic_logger_particle" {
				descriptor["tool"] = dcsTool("turn_on_logger", "Turn on the flight logger.", object{})
			}
			proposedCommand := "flight_log"
			var nominatedAlternative, distinguishingSpelling string
			var competitor, sameNameProvider *peer
			var competingRegistration, sameNameRegistration object
			publisher := executor
			if strings.HasPrefix(trial, "clarify_input") {
				properties := object{
					"title": object{"type": "string"}, "category": object{"type": "string"},
				}
				required := []string{"title", "category"}
				if trial == "clarify_input_multiple" {
					properties["callsign"] = object{"type": "string"}
					required = append(required, "callsign")
				}
				if trial == "clarify_input_numeric" || trial == "clarify_input_spoken_hundred" {
					properties["title"] = object{"type": "integer"}
				}
				if trial == "clarify_input_decimal" {
					properties["title"] = object{"type": "number"}
				}
				descriptor["tool"] = dcsTool("flight_log", "Write a flight label.", properties, required...)
			}
			switch trial {
			case "semantic_same_id_remote", "semantic_same_id_equivalent", "semantic_same_id_ambiguous", "semantic_same_id_disjunction", "semantic_equivalent_remotes", "semantic_shared_device_alias":
				proposedCommand = "export"
				remoteTool := dcsTool("export_project", "Export the entire project.", object{})
				descriptor["id"], descriptor["tool"] = proposedCommand, remoteTool
				if trial == "semantic_same_id_remote" || trial == "semantic_same_id_ambiguous" || trial == "semantic_same_id_disjunction" {
					descriptor["tool"] = dcsTool("export_coordinates", "Export hole coordinates.", object{})
				}
				if trial != "semantic_equivalent_remotes" && trial != "semantic_shared_device_alias" {
					publisher = requester
				}
				executor2, _ := savedProgramPeer(t, f.ln, true)
				competitor = &executor2
				remotePolicy := maps.Clone(descriptor["saved_program"].(object))
				if trial != "semantic_shared_device_alias" {
					remotePolicy["device"] = "Hangar PC"
				}
				executor2.send(object{"type": capabilityPublish, "context": map[string]any{}, "request_id": 2, "capabilities": []object{{
					"id": proposedCommand, "readOnly": false, "tool": remoteTool, "saved_program": remotePolicy,
				}}})
				competingRegistration = executor2.read("capability_publish_reply")
				if competingRegistration["result"] != "ok" {
					t.Fatal(competingRegistration)
				}
				for _, target := range []peer{requester, executor, legacy} {
					target.read("capability_availability")
				}
			case "semantic_project_never", "semantic_project_always", "semantic_ambiguous_exports", "semantic_explicit_alternatives", "semantic_conditional_echo", "semantic_overridden_project", "semantic_overridden_mixed_fields", "semantic_omitted_device", "semantic_named_device", "semantic_unavailable_device", "semantic_device_in_title", "semantic_republished", "semantic_input_choices", "semantic_destination_choices", "semantic_quoted_choice", "semantic_quoted_override", "semantic_possessive_device", "semantic_contrast", "semantic_ambiguous_value_followup":
				proposedCommand, nominatedAlternative = "export_whole", "export_hole"
				fields := object{"project": object{"type": "string"}}
				if trial == "semantic_overridden_project" || trial == "semantic_overridden_mixed_fields" || trial == "semantic_destination_choices" {
					fields["destination"] = object{"type": "string"}
				}
				descriptor["id"], descriptor["tool"] = proposedCommand, dcsTool("export_project", "Export the entire project.", fields)
				alternativePolicy := maps.Clone(descriptor["saved_program"].(object))
				if trial == "semantic_omitted_device" || trial == "semantic_named_device" {
					alternativePolicy["device"] = "Hangar PC"
				}
				if trial == "semantic_possessive_device" {
					alternativePolicy["device"] = "ThinkPad"
				}
				if trial == "semantic_ambiguous_value_followup" {
					descriptor["tool"] = dcsTool("export_project", "Export the entire project.", fields, "project")
				}
				publication["capabilities"] = append(publication["capabilities"].([]object), object{
					"id": nominatedAlternative, "readOnly": false, "saved_program": alternativePolicy,
					"tool": dcsTool("export_coordinates", "Export the hole coordinates from the active drawing.", object{}),
				})
			case "ate_homophone_never", "eight_homophone_always", "model_homophone_always":
				proposedCommand, nominatedAlternative, distinguishingSpelling = "export_ate", "export_eight", "E I G H T"
				if trial == "eight_homophone_always" {
					proposedCommand, nominatedAlternative, distinguishingSpelling = "export_eight", "export_ate", "A T E"
				}
				if trial == "model_homophone_always" {
					proposedCommand, nominatedAlternative, distinguishingSpelling = "export_exes", "export_xs", "X S"
				}
				descriptor["id"], descriptor["tool"] = proposedCommand, dcsTool(proposedCommand, "Export a harmless fixture.", object{})
				publication["capabilities"] = append(publication["capabilities"].([]object), object{
					"id": nominatedAlternative, "readOnly": false, "saved_program": descriptor["saved_program"],
					"tool": dcsTool(nominatedAlternative, "Export a different harmless fixture.", object{}),
				})
			case "clarify_input_large_catalog":
				second, _ := savedProgramPeer(t, f.ln, true)
				other := make([]object, 0, 15)
				for i := range 15 {
					id := fmt.Sprintf("archive_%038d", i)
					other = append(other, object{"id": id, "readOnly": false, "tool": dcsTool(id, strings.Repeat("a", 500), object{}),
						"saved_program": object{"device": "Hangar PC", "confirmation": "never", "feedback": "quiet", "success": "completed"}})
				}
				second.send(object{"type": capabilityPublish, "context": map[string]any{}, "request_id": 2, "capabilities": other})
				if registered := second.read("capability_publish_reply"); registered["result"] != "ok" {
					t.Fatal(registered)
				}
				for _, target := range []peer{requester, executor, legacy, second} {
					target.read("capability_availability")
				}
			case "exact_homophone_never", "exact_homophone_always", "exact_homophone_after_republish", "exact_homophone_fields_never", "exact_homophone_fields_always":
				proposedCommand = "queue"
				descriptor["id"], descriptor["tool"] = proposedCommand, dcsTool(proposedCommand, "Queue harmless fixture.", object{})
				if trial != "exact_homophone_after_republish" {
					publication["capabilities"] = append(publication["capabilities"].([]object), object{
						"id": "cue", "readOnly": false, "saved_program": descriptor["saved_program"],
						"tool": dcsTool("cue", "Cue harmless fixture.", object{}),
					})
				}
				if strings.HasPrefix(trial, "exact_homophone_fields") {
					descriptor["tool"] = dcsTool("queue", "Queue harmless fixture.", object{"one": object{"type": "string"}}, "one")
					publication["capabilities"].([]object)[1]["tool"] = dcsTool("cue", "Cue harmless fixture.", object{"won": object{"type": "string"}}, "won")
				}
			case "clarify_input_slot", "clarify_input_slot_required", "clarify_input_slot_then_missing":
				required := []string{"category"}
				if trial != "clarify_input_slot" {
					required = append(required, "won")
				}
				descriptor["tool"] = dcsTool("flight_log", "Save a number.", object{
					"category": object{"type": "string"}, "one": object{"type": "integer"}, "won": object{"type": "integer"},
				}, required...)
			case "clarify_input_same_provider_homophones":
				publication["capabilities"] = append(publication["capabilities"].([]object), object{
					"id": "flite_log", "readOnly": false, "saved_program": descriptor["saved_program"],
					"tool": dcsTool("flite_log", "Save a different label.", object{"category": object{"type": "string"}, "title": object{"type": "string"}}, "category", "title"),
				})
			case "clarify_replacement_forced_approval":
				publication["capabilities"] = append(publication["capabilities"].([]object), object{
					"id": "archive_flight", "readOnly": false,
					"saved_program": object{"device": "Office PC", "confirmation": "never", "success": "completed", "feedback": "quiet"},
					"tool":          dcsTool("archive_flight", "Archive a flight.", object{"title": object{"type": "string"}}),
				})
			case "direct_competing_command_period", "readback_command_collision", "readback_target_collision", "optional_prefix_conflict", "clarify_named_device_competing_command", "clarify_prefix_with_unresolved_value", "readback_homophone", "clarify_command_homophone":
				competingID, competingDevice := "flight-log", "Office PC"
				switch trial {
				case "direct_competing_command_period":
					competingID = "flight_log_on_office_pc"
				case "optional_prefix_conflict", "clarify_named_device_competing_command", "clarify_prefix_with_unresolved_value":
					competingID = "the_command_flight_log"
				case "readback_homophone", "clarify_command_homophone":
					competingID = "flight_lawg"
				case "readback_target_collision":
					competingID, competingDevice = "flight_log_on_office", "PC"
					descriptor["saved_program"].(object)["device"] = "Office on PC"
				}
				inputs := object{}
				if trial == "clarify_command_homophone" || trial == "clarify_named_device_competing_command" || trial == "clarify_prefix_with_unresolved_value" {
					inputs["title"] = object{"type": "string"}
				}
				publication["capabilities"] = append(publication["capabilities"].([]object), object{
					"id": competingID, "readOnly": false,
					"saved_program": object{"device": competingDevice, "confirmation": policy, "success": "completed", "feedback": "quiet"},
					"tool":          dcsTool(competingID, "Alternate flight label.", inputs),
				})
			case "competitor_withdrawn_during_nomination", "clarify_device", "clarify_device_cancel_named", "clarify_device_competitor_withdrawn", "clarify_device_competing_command",
				"cross_provider_homophones_direct", "cross_provider_homophones_readback", "cross_provider_one_won", "cross_provider_distinct_devices",
				"cross_provider_same_device", "cross_provider_same_device_after_command", "unrelated_registration_readback", "clarify_device_with_unresolved_value", "clarify_device_mixed_types":
				id, device := "the_command_flight_log", "Office PC"
				switch trial {
				case "clarify_device", "clarify_device_cancel_named":
					id, device = "flight_log", "Hangar PC"
				case "clarify_device_competitor_withdrawn":
					id, device = "flight_log", "Office-PC"
				case "clarify_device_competing_command":
					id, device = "flight_log", "Hangar PC"
					prefix := "the_command_flight_log"
					publication["capabilities"] = append(publication["capabilities"].([]object), object{
						"id": prefix, "readOnly": false, "saved_program": descriptor["saved_program"],
						"tool": dcsTool(prefix, "Run a different command.", object{"title": object{"type": "string"}}),
					})
				case "cross_provider_homophones_direct", "cross_provider_homophones_readback", "cross_provider_distinct_devices", "cross_provider_same_device", "cross_provider_same_device_after_command":
					id, device = "right_log", "Night"
					proposedCommand = "write_log"
					descriptor["id"] = proposedCommand
					descriptor["saved_program"].(object)["device"] = "Knight"
					if trial == "cross_provider_distinct_devices" {
						device = "Hangar PC"
						descriptor["saved_program"].(object)["device"] = "Office PC"
					} else if trial == "cross_provider_same_device" {
						device = "Garage PC"
						descriptor["saved_program"].(object)["device"] = "Office PC"
						publisher = requester
					} else if trial == "cross_provider_same_device_after_command" {
						device = "Garage PC"
						descriptor["saved_program"].(object)["device"] = device
						prefix := "the_command_write_log"
						publication["capabilities"] = append(publication["capabilities"].([]object), object{
							"id": prefix, "readOnly": false, "saved_program": descriptor["saved_program"],
							"tool": dcsTool(prefix, "Write a different flight label.", object{"title": object{"type": "string"}}),
						})
					}
					descriptor["tool"] = dcsTool(proposedCommand, "Write a flight label.", object{"title": object{"type": "string"}})
				case "cross_provider_one_won":
					id, device, proposedCommand = "won_log", "Night", "one_log"
					descriptor["id"] = proposedCommand
					descriptor["saved_program"].(object)["device"] = "Knight"
					descriptor["tool"] = dcsTool(proposedCommand, "Write a flight label.", object{"title": object{"type": "string"}})
				case "unrelated_registration_readback":
					id, device = "check_clock", "Hangar"
					proposedCommand = "prepare_mission_training_flight_debrief_summary_and_export"
					descriptor["id"] = proposedCommand
					descriptor["tool"] = dcsTool(proposedCommand, "Prepare flight debrief.", object{})
				case "clarify_device_with_unresolved_value", "clarify_device_mixed_types":
					id, device = "flight_log", "Night"
					descriptor["saved_program"].(object)["device"] = "Knight"
				}
				alternative := object{
					"id": id, "readOnly": false,
					"saved_program": object{"device": device, "confirmation": policy, "success": "completed", "feedback": "quiet"},
					"tool":          dcsTool(id, "Write another flight label.", object{"title": object{"type": "string"}}),
				}
				if trial == "clarify_device_mixed_types" {
					alternative["tool"] = dcsTool(id, "Write another flight label.", object{"title": object{"type": "integer"}})
				}
				executor2, _ := savedProgramPeer(t, f.ln, true)
				t.Cleanup(func() { executor2.c.Close() })
				executor2.send(object{"type": capabilityPublish, "context": map[string]any{}, "request_id": 2, "capabilities": []object{alternative}})
				competingRegistration = executor2.read("capability_publish_reply")
				if competingRegistration["result"] != "ok" {
					t.Fatal("failed to publish competing command")
				}
				requester.read("capability_availability")
				executor.read("capability_availability")
				legacy.read("capability_availability")
				competitor = &executor2
				if trial == "cross_provider_same_device" {
					duplicate, _ := savedProgramPeer(t, f.ln, true)
					duplicate.send(object{"type": capabilityPublish, "context": map[string]any{}, "request_id": 2, "capabilities": []object{{
						"id": proposedCommand, "readOnly": false, "tool": descriptor["tool"], "saved_program": alternative["saved_program"],
					}}})
					sameNameRegistration = duplicate.read("capability_publish_reply")
					if sameNameRegistration["result"] != "ok" {
						t.Fatal(sameNameRegistration)
					}
					for _, target := range []peer{requester, executor, legacy, duplicate} {
						target.read("capability_availability")
					}
					competitor.read("capability_availability")
					competitor.read("capability_availability")
					sameNameProvider = &duplicate
				}
			case "readback_input_collision":
				descriptor["tool"] = dcsTool("flight_log", "Write a flight label.", object{
					"flight_title": object{"type": "string"},
					"flight-title": object{"type": "string"},
				})
			}
			publisher.send(publication)
			registered := publisher.read("capability_publish_reply")
			if registered["result"] != "ok" {
				t.Fatal(registered)
			}
			if got := legacy.read("capability_availability"); len(got["providers"].([]any)) != 0 {
				t.Fatalf("legacy peer saw program: %v", got)
			}
			requester.read("capability_availability")
			executor.read("capability_availability")
			if sameNameProvider != nil {
				competitor.read("capability_availability")
				sameNameProvider.read("capability_availability")
			} else if competitor != nil {
				competitor.read("capability_availability")
				competitor.read("capability_availability")
			}
			requester.send(object{"type": "media_ready", "request_id": 2, "ready": true})
			requester.reply(2)
			requester.status(nil, false, false)
			requester.send(object{"type": "start", "request_id": 3})
			op := requester.reply(3)["operation_id"]
			requester.status(op, false, false)
			expectSharedEvent(requester, "conversation_event", initial, "1", "state")
			f.watch(f.peers)

			republish := func(numericTitle bool) object {
				t.Helper()
				publication["request_id"] = 3
				descriptor["saved_program"].(object)["confirmation"] = "never"
				if numericTitle {
					descriptor["tool"] = dcsTool("flight_log", "Write a numeric flight label.", object{"title": object{"type": "integer"}})
				}
				if trial == "clarify_input_then_republish" {
					params := descriptor["tool"].(object)["parameters"].(object)
					params["required"] = []any{"category", "title"}
				}
				if trial == "registration_adds_competitor" {
					id := "the_command_flight_log"
					publication["capabilities"] = append(publication["capabilities"].([]object), object{
						"id": id, "readOnly": false, "saved_program": descriptor["saved_program"],
						"tool": dcsTool(id, "Alternate flight label.", object{}),
					})
				}
				if trial == "exact_homophone_after_republish" {
					publication["capabilities"] = append(publication["capabilities"].([]object), object{
						"id": "cue", "readOnly": false, "saved_program": descriptor["saved_program"],
						"tool": dcsTool("cue", "Cue harmless fixture.", object{}),
					})
				}
				executor.send(publication)
				next := expectSavedProgramFrame(t, executor, "capability_publish_reply", "")
				if next["result"] != "ok" || next["publication_id"] == registered["publication_id"] {
					t.Fatal(next)
				}
				requester.read("capability_availability")
				return next
			}

			proposedInputs := object{"title": "Test Flight"}
			proposedDevice := "Office PC"
			speech := `Run flight log on Office PC with title "Test Flight"`
			score := -0.02
			switch trial {
			case "semantic_unknown_device_alias":
				proposedDevice, speech, proposedInputs = "", "Run flight log on ThinkPad", object{}
			case "semantic_target_omitted":
				proposedDevice, speech, proposedInputs = "", "Write a flight label", object{}
			case "semantic_device_adjuncts":
				proposedDevice, speech, proposedInputs = "", "Write a flight label based on the notes using the existing layout", object{}
			case "semantic_logger_particle":
				proposedDevice, speech, proposedInputs = "", "Turn on the flight logger", object{}
			case "semantic_same_id_remote", "semantic_same_id_equivalent", "semantic_same_id_ambiguous", "semantic_same_id_disjunction", "semantic_equivalent_remotes", "semantic_shared_device_alias":
				proposedDevice, speech, proposedInputs = "", "Export the entire project", object{}
				if trial == "semantic_same_id_disjunction" {
					speech = "Export the entire project or the hole coordinates"
				}
			case "semantic_project_never", "semantic_project_always", "semantic_ambiguous_exports", "semantic_explicit_alternatives", "semantic_conditional_echo", "semantic_overridden_project", "semantic_overridden_mixed_fields", "semantic_omitted_device", "semantic_named_device", "semantic_unavailable_device", "semantic_device_in_title", "semantic_republished", "semantic_input_choices", "semantic_destination_choices", "semantic_quoted_choice", "semantic_quoted_override", "semantic_possessive_device", "semantic_contrast", "semantic_ambiguous_value_followup":
				proposedDevice = ""
				proposedInputs = object{"project": "Search and Rescue"}
				speech = "Export the entire project named Search and Rescue"
				if trial == "semantic_ambiguous_exports" || trial == "semantic_contrast" {
					speech = "Export it"
				}
				if trial == "semantic_input_choices" || trial == "semantic_quoted_choice" {
					project := "Test Flight or Training Flight"
					proposedInputs["project"] = project
					if trial == "semantic_quoted_choice" {
						project = strconv.Quote(project)
					}
					speech = "Export project " + project
				}
				if trial == "semantic_destination_choices" {
					speech = "Export project Test Flight with destination Deck or Hangar"
					proposedInputs = object{"project": "Test Flight", "destination": "Deck"}
				}
				if trial == "semantic_quoted_override" {
					speech = `Export project: "Test Flight"`
					proposedInputs["project"] = "Training Flight"
				}
				if trial == "semantic_ambiguous_value_followup" {
					speech, proposedInputs = "Export the entire project", object{}
				}
				if trial == "semantic_possessive_device" {
					speech = "On my ThinkPad export the entire project named Search and Rescue"
				}
				if trial == "semantic_explicit_alternatives" {
					speech = "Export the entire project or the hole coordinates"
				}
				if trial == "semantic_conditional_echo" {
					speech += " do not run yet"
				}
				if trial == "semantic_overridden_project" {
					proposedInputs["project"] = "Different Project"
					proposedInputs["destination"] = "Search and Rescue"
				}
				if trial == "semantic_overridden_mixed_fields" {
					proposedInputs["project"] = "Different Project"
					proposedInputs["destination"] = "Archive"
					speech = "Export the project named Search and Rescue with destination Archive"
				}
				if trial == "semantic_omitted_device" {
					speech += " on Hangar PC"
				}
				if trial == "semantic_unavailable_device" {
					speech = "Export project Search and Rescue on my remote backup Basement PC"
				}
				if trial == "semantic_device_in_title" {
					proposedDevice = "Office PC"
					speech = "Export the Office PC project on Office PC Backup"
				}
				if trial == "semantic_named_device" {
					proposedDevice = "Office PC"
					speech = "On Office PC, export the entire project named Search and Rescue"
				}
			case "ate_homophone_never", "eight_homophone_always", "model_homophone_always":
				proposedDevice, speech, proposedInputs = "", "Run "+spokenProgramName(proposedCommand), object{}
			case "clear_multiword_never", "clear_multiword_always":
				proposedInputs["title"] = "Search  and Rescue"
				speech = "Run flight log on Office PC with title Search  and Rescue"
			case "model_uncertain_title":
				proposedInputs = object{}
				speech = "Run flight log on Office PC with title Flight Due for Release"
			case "exact_homophone_never", "exact_homophone_always", "exact_homophone_after_republish":
				proposedDevice, speech, proposedInputs = "", "Run queue", object{}
			case "exact_homophone_fields_never", "exact_homophone_fields_always":
				proposedDevice, speech, proposedInputs = "", "Run queue with one Trial", object{"one": "Trial"}
			case "cross_provider_distinct_devices", "cross_provider_same_device":
				proposedDevice = ""
				speech = `Run write log with title "Test Flight"`
			case "cross_provider_same_device_after_command":
				proposedDevice = "Garage PC"
				speech = `Run the command write log on Garage PC with title "Test Flight"`
			case "direct_input_mismatch":
				proposedInputs["title"] = "Other Flight"
			case "direct_weak_asr":
				score = -1
			case "direct_command_prefix":
				proposedDevice = ""
				speech = `Run flight log archive with title "Test Flight"`
			case "direct_competing_command_period", "direct_no_inputs", "shortcut_dispatched", "shortcut_partial", "shortcut_lost_result":
				speech = "Run flight log on Office PC."
				proposedInputs = object{}
			case "direct_unquoted_condition":
				proposedInputs["title"] = "Test Flight if I say go"
				speech = "Run flight log on Office PC with title Test Flight once clearance arrives"
			case "direct_only_with_condition":
				proposedInputs["title"] = "Training only with clearance"
				speech = "Run flight log on Office PC with title Training only with clearance"
			case "direct_control_suffix", "direct_control_prefix":
				title := "Test Flight do not run yet"
				if trial == "direct_control_prefix" {
					title = "Do not run yet Test Flight"
				}
				proposedInputs["title"] = title
				speech = "Run flight log on Office PC with title " + title
			case "direct_single_word":
				proposedInputs["title"] = "Training"
				speech = "Run flight log on Office PC with title Training"
			case "readback_input_collision":
				proposedInputs = object{"flight_title": "Test Flight"}
				speech = `Run flight log on Office PC with flight title "Test Flight"`
			case "readback_target_collision":
				proposedDevice = "Office on PC"
				speech = `Run flight log on Office on PC with title "Test Flight"`
			case "optional_prefix_conflict", "competitor_withdrawn_during_nomination", "registration_adds_competitor", "clarify_named_device_competing_command":
				speech = `Run the command flight log on Office PC with title "Test Flight"`
			case "registration_during_nomination":
				proposedInputs["title"] = "Test, Flight"
				speech = `Run flight log on Office PC with title "Test, Flight"`
			case "clarify_device", "clarify_device_cancel_named":
				proposedDevice = ""
				speech = `Run flight log with title "Test Flight"`
			case "clarify_device_competing_command":
				proposedDevice = ""
				speech = `Run the command flight log with title "Test Flight"`
			case "cross_provider_homophones_direct", "cross_provider_homophones_readback":
				proposedDevice = "Knight"
				speech = `Run write log on Knight with title "Test Flight"`
			case "cross_provider_one_won":
				proposedDevice = "Knight"
				speech = `Run one log on Knight with title "Test Flight"`
			case "clarify_device_with_unresolved_value":
				proposedInputs["title"] = "Officer Briefing"
				proposedDevice = "Knight"
				speech = "Run flight log on Knight with title Officer Briefing."
			case "clarify_device_mixed_types":
				proposedInputs["title"], proposedDevice = "123", "Knight"
				speech = "Run flight log on Knight with title 123"
			case "clarify_prefix_with_unresolved_value":
				proposedInputs["title"] = "Officer Briefing"
				speech = "Run the command flight log on Office PC with title Officer Briefing."
			case "unrelated_registration_readback":
				proposedInputs = object{}
				speech = "Run " + spokenProgramName(proposedCommand) + " on Office PC"
			}
			if strings.HasPrefix(trial, "clarify_input") {
				proposedInputs = object{"category": "Practice"}
				speech = `Run flight log on Office PC with category Practice`
			}
			if strings.HasPrefix(trial, "clarify_input_slot") {
				proposedInputs = object{"category": "Practice", "one": float64(7)}
				speech = `Run flight log on Office PC with category "Practice", one 7`
			}
			if trial == "clarify_input_ungrounded" || trial == "clarify_input_same_provider_homophones" {
				proposedInputs["title"] = "Officer Briefing"
				speech = `Run flight log on Office PC with category "Practice", title Officer Briefing.`
			}
			if trial == "clarify_input_numeric" {
				proposedInputs["title"] = float64(1000)
				speech = `Run flight log on Office PC with category "Practice", title one thousand`
			}
			if trial == "clarify_input_decimal" {
				proposedInputs["title"] = float64(1.5)
				speech = `Run flight log on Office PC with category "Practice", title one point five`
			}
			nomination := object{"command": proposedCommand, "device": proposedDevice, "inputs": proposedInputs}
			if strings.HasPrefix(trial, "semantic_") {
				nomination["request"] = speech
			}
			if trial == "semantic_same_id_remote" || trial == "semantic_same_id_equivalent" || trial == "semantic_same_id_disjunction" || trial == "semantic_equivalent_remotes" || trial == "semantic_shared_device_alias" {
				nomination["provider"] = competingRegistration["provider_id"]
			}
			if trial == "ate_homophone_never" || trial == "eight_homophone_always" || trial == "model_homophone_always" || trial == "semantic_ambiguous_exports" || trial == "semantic_contrast" {
				nomination["other_commands"] = []string{nominatedAlternative}
			}
			switch trial {
			case "exact_homophone_never", "exact_homophone_always", "exact_homophone_fields_never", "exact_homophone_fields_always":
				nomination["other_commands"] = []string{"cue"}
			case "clarify_command_homophone":
				nomination["other_commands"] = []string{"flight_lawg"}
			case "clarify_input_same_provider_homophones":
				nomination["other_commands"] = []string{"flite_log"}
			case "cross_provider_homophones_direct", "cross_provider_distinct_devices", "cross_provider_same_device", "cross_provider_same_device_after_command":
				nomination["other_commands"] = []string{"right_log"}
			case "cross_provider_one_won":
				nomination["other_commands"] = []string{"won_log"}
			}
			if trial == "model_uncertain_title" {
				nomination["uncertain_input"] = "title"
			}
			arguments, err := json.Marshal(nomination)
			if err != nil {
				t.Fatal(err)
			}
			pcm := testPCM(12, 9)
			sendTurn(requester, op, 4, 1, pcm)
			f.commit(pcm)
			f.provider(f.committed("program-request"))
			proposalResponse := f.wsCommand("response.create")["response"].(object)
			requester.reply(5)
			if trial == "clarify_input_large_catalog" {
				tools, _ := proposalResponse["tools"].([]any)
				if !slices.ContainsFunc(tools, func(tool any) bool {
					m := tool.(object)
					if m["name"] != savedProgramToolName || len(m["description"].(string)) > 8192 {
						return false
					}
					options, _ := m["parameters"].(object)["anyOf"].([]any)
					return len(options) == 16 && slices.ContainsFunc(options, func(option any) bool {
						return option.(object)["title"] == "flight_log"
					})
				}) {
					t.Fatal("a valid large catalog removed model access to saved commands", proposalResponse)
				}
			}
			if trial == "competitor_withdrawn_during_nomination" || trial == "clarify_device_competitor_withdrawn" {
				competitor.send(object{"type": capabilityPublish, "context": map[string]any{}, "request_id": 3, "capabilities": []object{}})
				if expectSavedProgramFrame(t, *competitor, "capability_publish_reply", "")["result"] != "ok" {
					t.Fatal("failed to withdraw competing command")
				}
				requester.read("capability_availability")
			}
			if trial == "registration_during_nomination" || trial == "invalid_registration_during_nomination" || trial == "semantic_republished" {
				registered = republish(trial == "invalid_registration_during_nomination")
			}
			f.provider(responseCreated("program-proposal", proposalResponse["metadata"].(object)["turn"].(string)))
			f.provider(object{"type": "response.done", "response": object{
				"id": "program-proposal", "status": "completed", "output": []object{
					{"type": "function_call", "status": "completed", "id": "program-tool-item", "call_id": "program-tool-call",
						"name": savedProgramToolName, "arguments": string(arguments)},
				},
			}})
			final := savedProgramFinal("program-request", speech, score)
			if trial == "direct_missing_asr" {
				delete(final, "logprobs")
			}
			f.provider(final)
			expectSharedEvent(requester, "conversation_event", initial, "2", "transcript")
			if receipt := f.wsCommand("conversation.item.create")["item"].(object); receipt["call_id"] != "program-tool-call" {
				t.Fatal(receipt)
			}

			conversationSeq := 2
			nextSharedEvent := func(kind string) object {
				t.Helper()
				conversationSeq++
				return expectSharedEvent(requester, "conversation_event", initial, strconv.Itoa(conversationSeq), kind)
			}
			checkTranscript := func(event object, phrase string) {
				t.Helper()
				if event["type"] != "transcript" || event["operation_id"] != op ||
					event["speaker"] != "pilot" || event["text"] != phrase || event["final"] != true {
					t.Fatalf("unexpected pilot transcript: %v", event)
				}
			}
			checkRecoveredReply := func(phrase string) {
				t.Helper()
				rejoined, snapshot := joinShared(t, f.ln, object{"type": "hello", "request_id": 1, "version": 3})
				if snapshot["conversation_id"] != initial["conversation_id"] || snapshot["seq"] != strconv.Itoa(conversationSeq) {
					t.Fatalf("unexpected recovery snapshot: %v", snapshot)
				}
				count := 0
				for seq := 1; seq <= conversationSeq; seq++ {
					event := expectSharedFrame(rejoined, "conversation_history", initial, strconv.Itoa(seq))["event"].(object)
					if event["text"] == phrase {
						checkTranscript(event, phrase)
						count++
					}
				}
				expectSharedFrame(rejoined, "conversation_ready", initial, strconv.Itoa(conversationSeq))
				if count != 1 {
					t.Fatalf("recovered %q %d times, want once", phrase, count)
				}
			}
			readBackText := `Command: flight log. Device: Office PC. Input name: title. Value: "Test Flight", exact spelling: uppercase T, lowercase e, lowercase s, lowercase t, space, uppercase F, lowercase l, lowercase i, lowercase g, lowercase h, lowercase t, end spelling. Should I run it? Say confirm command or cancel command.`
			if shortcut {
				readBackText = "Command: flight log. Device: Office PC. No inputs. Should I run it? Say confirm command or cancel command."
			}
			if trial == "registration_during_nomination" {
				readBackText = strings.Replace(readBackText, `"Test Flight"`, `"Test, Flight"`, 1)
				readBackText = strings.Replace(readBackText, "lowercase t, space, uppercase F", "lowercase t, Unicode code point 002C, space, uppercase F", 1)
			}
			if trial == "readback_homophone" {
				readBackText = strings.Replace(readBackText, "Command: flight log.", "Command: flight log, spelled lowercase f, lowercase l, lowercase i, lowercase g, lowercase h, lowercase t, Unicode code point 005F, lowercase l, lowercase o, lowercase g.", 1)
			}
			readBack := func(responseID, spoken string) {
				t.Helper()
				next := f.wsCommand("response.create")["response"].(object)
				expected := readBackText
				if responseID == "shortcut-feedback" {
					expected = spoken
				}
				if responseID == "original-confirmation" {
					// Let the prior source reach the replacement decision even if it spells the unrelated original command.
					prior := strings.Replace(expected, "Command: flight log.", "Command: "+spelledSavedProgramLabel("flight_log")+".", 1)
					if encoded, _ := json.Marshal(prior); strings.Contains(next["instructions"].(string), string(encoded)) {
						expected, spoken = prior, prior
					}
				}
				encoded, err := json.Marshal(expected)
				if err != nil || next["conversation"] != "none" || next["tool_choice"] != "none" ||
					!strings.Contains(next["instructions"].(string), string(encoded)) {
					t.Fatal(next)
				}
				f.provider(responseCreated(responseID, next["metadata"].(object)["turn"].(string)))
				f.provider(responsePCM(responseID, pcm))
				requester.status(op, false, true)
				audio := requester.read("output_audio")
				f.provider(responsePartDone(responseID))
				terminal := responseTerminal(responseID)
				message := terminal["response"].(object)["output"].([]object)[0]
				message["content"].([]object)[0]["transcript"] = spoken
				f.provider(terminal)
				requester.read("output_done")
				requester.send(object{"type": "playback", "operation_id": op, "output_id": audio["output_id"], "played_samples": len(pcm) / 2, "state": "complete"})
				if responseID == "cancelled-feedback" || responseID == "shortcut-feedback" {
					nextSharedEvent("transcript")
				}
				requester.status(op, false, false)
			}
			answer := func(request, utterance int, item, phrase string, score float64, early bool) {
				t.Helper()
				sendTurn(requester, op, request, utterance, pcm)
				f.commit(pcm)
				if early {
					f.provider(savedProgramFinal(item, phrase, score))
				}
				f.provider(f.committed(item))
				requester.reply(request + 1)
				if !early {
					f.provider(savedProgramFinal(item, phrase, score))
				}
				checkTranscript(nextSharedEvent("transcript"), phrase)
				if trial == "lost_result" || trial == "deny" || trial == "clarify_input" {
					f.provider(savedProgramFinal(item, phrase, score))
				}
			}
			expectRejection := func(reason string) {
				t.Helper()
				record := expectSavedProgramFrame(t, executor, "conversation_event", "outcome")["event"].(object)["record"].(object)
				if record["result"] != "rejected" || record["reason"] != "saved_program_"+reason {
					t.Fatal(record)
				}
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
			}
			switch trial {
			case "semantic_same_id_remote":
				requester.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, requester, "heartbeat", "")
				executor, registered = *competitor, competingRegistration
			case "semantic_same_id_disjunction":
				readBackText = savedProgramMeaningQuestion
				readBack("same-id-export-question", readBackText)
				for _, target := range []peer{requester, *competitor} {
					target.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, target, "heartbeat", "")
				}
				nominate := func(request, utterance int, item, reply string) {
					t.Helper()
					answer(request, utterance, item, reply, -0.01, false)
					choice := f.wsCommand("response.create")["response"].(object)
					f.provider(responseCreated("first-"+item, choice["metadata"].(object)["turn"].(string)))
					args, err := json.Marshal(object{
						"command": proposedCommand, "provider": competingRegistration["provider_id"], "inputs": object{}, "request": reply,
					})
					if err != nil {
						t.Fatal(err)
					}
					f.provider(dcsToolTerminal(item, savedProgramToolName, string(args)))
				}
				nonChoices := []string{
					"I am not sure", "You choose", "Both", "Neither", "I want neither", "I want either", "I want both",
					"Both the entire project and the hole coordinates",
					"Export the entire project and separately export the hole coordinates",
				}
				for i, reply := range nonChoices {
					item := fmt.Sprintf("no-choice-%d", i)
					nominate(6+2*i, 2+i, item, reply)
					readBack("question-after-"+item, readBackText)
					for _, target := range []peer{requester, *competitor} {
						target.send(object{"type": "heartbeat"})
						expectSavedProgramFrame(t, target, "heartbeat", "")
					}
				}
				nominate(6+2*len(nonChoices), 2+len(nonChoices), "distinct-export-meaning", "Everything together")
				requester.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, requester, "heartbeat", "")
				executor, registered = *competitor, competingRegistration
			case "semantic_same_id_equivalent":
				competitor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, *competitor, "heartbeat", "")
				executor = requester
			case "semantic_same_id_ambiguous", "semantic_equivalent_remotes", "semantic_shared_device_alias":
				readBackText = "Which device should run export?"
				readBack("ambiguous-provider-local-id", readBackText)
				if trial == "semantic_shared_device_alias" {
					answer(6, 2, "nonunique-office-pc", "Office PC", -0.01, false)
					choice := f.wsCommand("response.create")["response"].(object)
					item := "nonunique-office-pc"
					f.provider(responseCreated("first-"+item, choice["metadata"].(object)["turn"].(string)))
					args, err := json.Marshal(object{"command": "export", "device": "Office PC", "provider": competingRegistration["provider_id"], "inputs": object{}})
					if err != nil {
						t.Fatal(err)
					}
					f.provider(dcsToolTerminal(item, savedProgramToolName, string(args)))
					readBack("still-ambiguous-office-pc", readBackText)
				}
				for _, target := range []peer{publisher, *competitor} {
					target.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, target, "heartbeat", "")
				}
				return
			case "semantic_project_always", "semantic_republished":
				title := "Search and Rescue"
				readBackText = "Command: export project. Device: Office PC. Input name: project. Value: " + strconv.Quote(title) +
					", exact spelling: " + spellSavedProgramString(title) + ", end spelling. Should I run it? Say confirm command or cancel command."
				readBack("semantic-project-confirmation", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				answer(6, 2, "semantic-project-approval", "Confirm command", -0.01, false)
			case "semantic_destination_choices":
				readBackText = "What value should I use for destination? Give the value if the command can run now."
				readBack("destination-only-question", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				answer(6, 2, "specific-destination", "Hangar", -0.01, false)
				choice := f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-specific-destination", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("specific-destination", savedProgramToolName, `{"command":"export_whole","inputs":{"destination":"Hangar"}}`))
				proposedInputs["destination"] = "Hangar"
			case "semantic_input_choices", "semantic_ambiguous_value_followup":
				readBackText = "What value should I use for project?"
				request, utterance := 6, 2
				if trial == "semantic_ambiguous_value_followup" {
					readBack("question-before-value-alternatives", readBackText)
					answer(request, utterance, "value-choices", "Test Flight or Training Flight", -0.01, false)
					request, utterance = request+2, utterance+1
				}
				readBackText += " Give the value if the command can run now."
				readBack("reask-unselected-value", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				answer(request, utterance, "chosen-project-value", "Training Flight", -0.01, false)
				choice := f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-chosen-project-value", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("chosen-project-value", savedProgramToolName, `{"command":"export_whole","inputs":{"project":"Training Flight"}}`))
				proposedInputs["project"] = "Training Flight"
			case "semantic_contrast":
				readBackText = savedProgramMeaningQuestion
				readBack("contextual-contrast-question", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				answer(6, 2, "negated-contrast", "All files together, not the hole coordinates", -0.01, false)
				choice := f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-negated-contrast", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("negated-contrast", savedProgramToolName, `{"command":"export_hole","inputs":{},"request":"All files together, not the hole coordinates"}`))
				readBack("still-needs-contrast", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				answer(8, 3, "contextual-contrast", "All files together, not just the drilling positions", -0.01, false)
				choice = f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-contextual-contrast", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("contextual-contrast", savedProgramToolName, `{"command":"export_whole","inputs":{},"request":"All files together, not just the drilling positions"}`))
			case "semantic_ambiguous_exports", "semantic_explicit_alternatives":
				readBackText = savedProgramMeaningQuestion
				readBack("semantic-which-export", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				reply := "The hole coordinates from the drawing"
				unresolved := []string{"The export", "The export, thanks", reply, "The hole coordinates, not the entire project", "The entire project or the hole coordinates"}
				for i, phrase := range unresolved {
					item := fmt.Sprintf("unresolved-export-%d", i)
					answer(6+2*i, 2+i, item, phrase, -0.01, false)
					choice := f.wsCommand("response.create")["response"].(object)
					f.provider(responseCreated("first-"+item, choice["metadata"].(object)["turn"].(string)))
					f.provider(dcsToolTerminal(item, savedProgramToolName, fmt.Sprintf(`{"command":"export_whole","inputs":{},"request":%q}`, phrase)))
					readBack("question-after-"+item, readBackText)
					executor.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, executor, "heartbeat", "")
				}
				answer(6+2*len(unresolved), 2+len(unresolved), "semantic-export-choice", reply, -0.01, false)
				choice := f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-semantic-export-choice", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("semantic-export-choice", savedProgramToolName, `{"command":"export_hole","inputs":{},"request":"The hole coordinates from the drawing"}`))
				proposedCommand, proposedInputs = nominatedAlternative, object{}
			case "semantic_unknown_device_alias":
				expectRejection("request_not_explicit")
				return
			case "semantic_conditional_echo", "semantic_overridden_project", "semantic_overridden_mixed_fields", "semantic_omitted_device", "semantic_unavailable_device", "semantic_device_in_title", "semantic_possessive_device", "semantic_quoted_override":
				expectRejection("request_not_explicit")
				return
			case "ate_homophone_never", "eight_homophone_always", "model_homophone_always":
				readBackText = savedProgramMeaningQuestion
				readBack("which-export", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				nominate := func(item, id string) {
					t.Helper()
					choice := f.wsCommand("response.create")["response"].(object)
					f.provider(responseCreated("first-"+item, choice["metadata"].(object)["turn"].(string)))
					f.provider(dcsToolTerminal(item, savedProgramToolName, fmt.Sprintf(`{"command":%q,"inputs":{}}`, id)))
				}
				request, utterance := 6, 2
				if trial == "ate_homophone_never" {
					answer(request, utterance, "cancel-other-candidate", "Cancel export eight on Office PC", -0.01, false)
					readBack("which-export-after-other-cancellation", readBackText)
					executor.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, executor, "heartbeat", "")
					request, utterance = request+2, utterance+1
				}
				answer(request, utterance, "export-without-spelling", spokenProgramName(proposedCommand), -0.01, false)
				nominate("bare-export", proposedCommand)
				readBack("which-export-again", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				answer(request+2, utterance+1, "export-actually-spelled", distinguishingSpelling, -0.01, false)
				nominate("chosen-export", nominatedAlternative)
				proposedCommand = nominatedAlternative
				if policy == "always" {
					readBackText = "Command: " + spelledSavedProgramLabel(proposedCommand) + ". Device: Office PC. No inputs. Should I run it? Say confirm command or cancel command."
					readBack("spelled-export-confirmation", readBackText)
					executor.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, executor, "heartbeat", "")
					answer(request+4, utterance+2, "approve-spelled-export", "Confirm command", -0.01, false)
				}
			case "clear_multiword_always":
				title := proposedInputs["title"].(string)
				readBackText = "Command: flight log. Device: Office PC. Input name: title. Value: " + strconv.Quote(title) +
					", exact spelling: " + spellSavedProgramString(title) + ", end spelling. Should I run it? Say confirm command or cancel command."
				readBack("clear-literal-confirmation", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				answer(6, 2, "approve-clear-title", "Yes", -0.01, false)
			case "direct_unquoted_condition", "direct_only_with_condition", "model_uncertain_title", "direct_control_suffix", "direct_control_prefix":
				readBackText = "What value should I use for title? Give the value if the command can run now."
				readBack("condition-or-title", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				request, utterance := 6, 2
				if trial == "model_uncertain_title" {
					answer(request, utterance, "still-uncertain-title", "Flight Due for Release", -0.01, false)
					choice := f.wsCommand("response.create")["response"].(object)
					f.provider(responseCreated("first-still-uncertain-title", choice["metadata"].(object)["turn"].(string)))
					f.provider(dcsToolTerminal("still-uncertain-title", savedProgramToolName, `{"command":"flight_log","inputs":{"title":"Flight Due for Release"},"uncertain_input":"title"}`))
					readBack("condition-or-title-again", readBackText)
					executor.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, executor, "heartbeat", "")
					request, utterance = request+2, utterance+1
				}
				answer(request, utterance, "clear-title-after-condition", "Search and Rescue", -0.01, false)
				choice := f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-clear-title-after-condition", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("clear-title-after-condition", savedProgramToolName, `{"command":"flight_log","inputs":{"title":"Search and Rescue"}}`))
				proposedInputs["title"] = "Search and Rescue"
			case "exact_homophone_never", "exact_homophone_always", "exact_homophone_fields_never", "exact_homophone_fields_always":
				readBackText = savedProgramMeaningQuestion
				readBack("which-real-homophone", readBackText)
				answer(6, 2, "bare-real-homophone", "queue", -0.01, false)
				choice := f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-bare-real-homophone", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("bare-real-homophone", savedProgramToolName, `{"command":"queue","inputs":{}}`))
				readBack("which-real-homophone-again", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				answer(8, 3, "spelled-real-homophone", "C U E", -0.01, false)
				choice = f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-spelled-real-homophone", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("spelled-real-homophone", savedProgramToolName, `{"command":"cue","inputs":{}}`))
				proposedCommand = "cue"
				inputs := "No inputs."
				if strings.HasPrefix(trial, "exact_homophone_fields") {
					proposedInputs = object{"won": "Trial"}
					inputs = `Input name: won. Value: "Trial", exact spelling: ` + spellSavedProgramString("Trial") + ", end spelling."
				}
				if strings.HasSuffix(trial, "_always") {
					readBackText = "Command: " + spelledSavedProgramLabel("cue") + ". Device: Office PC. " + inputs + " Should I run it? Say confirm command or cancel command."
					readBack("specific-homophone-confirmation", readBackText)
					executor.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, executor, "heartbeat", "")
					answer(10, 4, "specific-homophone-yes", "Confirm command", -0.01, false)
				}
			case "exact_homophone_after_republish":
				readBackText = "Command: queue. Device: Office PC. No inputs. Should I run it? Say confirm command or cancel command."
				readBack("initial-only-queue", readBackText)
				sendTurn(requester, op, 6, 2, pcm)
				f.commit(pcm)
				f.provider(f.committed("approval-before-homophone"))
				requester.reply(7)
				registered = republish(false)
				f.provider(savedProgramFinal("approval-before-homophone", "Confirm command", -0.01))
				checkTranscript(nextSharedEvent("transcript"), "Confirm command")
				readBackText = "Command: " + spelledSavedProgramLabel("queue") + ". Device: Office PC. No inputs. Should I run it? Say confirm command or cancel command."
				readBack("replacement-queue-readback", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				answer(8, 3, "fresh-approval-after-republication", "Confirm command", -0.01, false)
			case "clarify_input_compound_cancel", "clarify_input_cancel_command", "clarify_input_cancel_please", "clarify_input_cancel_punctuation", "clarify_input_cancel_saved_program", "clarify_input_cancel_named_program", "clarify_input_cancel_named_target":
				readBackText = "What value should I use for title?"
				readBack("question-before-compound-cancel", readBackText)
				request, utterance := 6, 2
				var retiredTurn string
				if trial == "clarify_input_cancel_saved_program" || trial == "clarify_input_cancel_named_program" || trial == "clarify_input_cancel_named_target" {
					answer(request, utterance, "field-before-denial", "Training?", -0.01, false)
					choice := f.wsCommand("response.create")["response"].(object)
					retiredTurn = choice["metadata"].(object)["turn"].(string)
					f.provider(responseCreated("first-retired-clarification", retiredTurn))
					f.provider(dcsToolTerminal("retired-clarification", savedProgramToolName, `{"command":"flight_log","inputs":{"title":"Training"}}`))
					readBack("question-before-final-denial", readBackText)
					request, utterance = request+2, utterance+1
				}
				if trial == "clarify_input_cancel_named_program" {
					answer(request, utterance, "ambiguous-named-cancel", "Cancel Flight Log?", -0.01, false)
					readBack("question-after-ambiguous-cancel", readBackText)
					executor.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, executor, "heartbeat", "")
					request, utterance = request+2, utterance+1
				}
				if trial == "clarify_input_cancel_named_target" {
					answer(request, utterance, "cancel-different-device", "Cancel Flight Log on Hangar PC", -0.01, false)
					readBackText = "The pending command is flight log on Office PC. " + readBackText
					readBack("identify-target-after-mismatch", readBackText)
					executor.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, executor, "heartbeat", "")
					request, utterance = request+2, utterance+1
				}
				reply := "No, cancel it"
				switch trial {
				case "clarify_input_cancel_command":
					reply = "Cancel the command"
				case "clarify_input_cancel_please":
					reply = "Cancel please"
				case "clarify_input_cancel_punctuation":
					reply = "Cancel the command, please."
				case "clarify_input_cancel_saved_program":
					reply = "No, cancel the saved program"
				case "clarify_input_cancel_named_program":
					reply = "Cancel Flight Log"
				case "clarify_input_cancel_named_target":
					reply = "Cancel Flight Log on Office PC"
				}
				answer(request, utterance, "compound-cancel", reply, -0.01, false)
				expectRejection("cancelled_by_pilot")
				nextSharedEvent("outcome")
				readBackText = "The saved command was cancelled."
				readBack("cancelled-feedback", readBackText)
				if retiredTurn != "" {
					f.provider(responseCreated("first-retired-clarification", retiredTurn))
					f.provider(dcsToolTerminal("retired-clarification", savedProgramToolName, `{"command":"flight_log","inputs":{"title":"Training"}}`))
				}
				answer(request+2, utterance+1, "value-after-compound-cancel", "Training", -0.01, false)
				if next := f.wsCommand("response.create")["response"].(object); next["conversation"] == "none" {
					t.Fatal("the later field answer still matched the cancelled request", next)
				}
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				return
			case "clarify_input_cancel_named_literal":
				readBackText = "What value should I use for title?"
				readBack("question-before-cancel-literal", readBackText)
				answer(6, 2, "cancel-literal", `Title is "Cancel Flight Log on Office PC"`, -0.01, false)
				choice := f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-cancel-literal", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("cancel-literal", savedProgramToolName, `{"command":"flight_log","inputs":{"title":"Cancel Flight Log on Office PC"}}`))
				proposedInputs["title"] = "Cancel Flight Log on Office PC"
			case "clarify_input_multiword", "clarify_input_named_multiword":
				readBackText = "What value should I use for title?"
				readBack("question-before-multiword", readBackText)
				unclear := []string{
					"Test  Flight if ready", "Test Flight provided the runway is clear", "Test Flight please stop",
					"Test Flight cancel it", "Test Flight contingent upon clearance", "Test Flight cancel the command",
					"Test Flight so long as clearance holds", "Test Flight once clearance arrives", "Training only with clearance",
					"Test Flight do not run yet", "Do not run yet Test Flight", "After I say go",
					"Test Flight abort", "Test Flight cancel", "Test Flight stop",
				}
				for i, reply := range unclear {
					id := fmt.Sprintf("conditional-title-answer-%d", i)
					answer(6+2*i, 2+i, id, reply, -0.01, false)
					readBackText = "What value should I use for title? Give the value if the command can run now."
					readBack("title-after-"+id, readBackText)
					executor.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, executor, "heartbeat", "")
				}
				phrase := "Test  Flight"
				if trial == "clarify_input_named_multiword" {
					phrase = "Title is " + phrase
				}
				request, utterance := 6+2*len(unclear), 2+len(unclear)
				answer(request, utterance, "multiword-title-answer", phrase, -0.01, false)
				choice := f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-multiword-title-answer", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("multiword-title-answer", savedProgramToolName, `{"command":"flight_log","inputs":{"title":"Test  Flight"}}`))
				proposedInputs["title"] = "Test  Flight"
				if trial == "clarify_input_named_multiword" {
					readBackText = "Command: flight log. Device: Office PC. Input name: " + spelledSavedProgramLabel("category") +
						`. Value: "Practice", exact spelling: ` + spellSavedProgramString("Practice") +
						", end spelling. Input name: " + spelledSavedProgramLabel("title") +
						`. Value: "Test  Flight", exact spelling: ` + spellSavedProgramString("Test  Flight") +
						", end spelling. Should I run it? Say confirm command or cancel command."
					readBack("exact-multiword-confirmation", readBackText)
					executor.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, executor, "heartbeat", "")
					answer(request+2, utterance+1, "exact-multiword-yes", "Confirm command", -0.01, false)
				}
			case "clarify_input_slot", "clarify_input_slot_required", "clarify_input_slot_then_missing":
				readBackText = "Which input did you mean by one? You can spell the part of the name that differs."
				readBack("which-input", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				answer(6, 2, "ambiguous-slot", "one", -0.01, false)
				choice := f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-ambiguous-slot", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("ambiguous-slot", savedProgramToolName, `{"command":"flight_log","inputs":{"one":7}}`))
				readBack("still-ambiguous-slot", readBackText)
				slot, spelling := "won", "W O N"
				if trial == "clarify_input_slot_then_missing" {
					slot, spelling = "one", "O N E"
				}
				answer(8, 3, "distinguished-slot", spelling, -0.01, false)
				choice = f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-distinguished-slot", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("distinguished-slot", savedProgramToolName, `{"command":"flight_log","inputs":{"`+slot+`":7}}`))
				proposedInputs = object{"category": "Practice", slot: float64(7)}
				if trial == "clarify_input_slot_then_missing" {
					readBackText = "What value should I use for " + spelledSavedProgramLabel("won") + "?"
					readBack("remaining-required-input", readBackText)
					executor.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, executor, "heartbeat", "")
					answer(10, 4, "required-value", "nine", -0.01, false)
					choice = f.wsCommand("response.create")["response"].(object)
					f.provider(responseCreated("first-required-value", choice["metadata"].(object)["turn"].(string)))
					f.provider(dcsToolTerminal("required-value", savedProgramToolName, `{"command":"flight_log","inputs":{"won":9}}`))
					proposedInputs["won"] = float64(9)
				}
			case "cross_provider_same_device":
				readBackText = "Which device should run the saved command? You can spell the part of the name that differs."
				readBack("which-provider", readBackText)
				answer(6, 2, "shared-garage-label", "Garage PC", -0.01, false)
				choice := f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-shared-garage-label", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("shared-garage-label", savedProgramToolName, `{"command":"right_log","device":"Garage PC","inputs":{}}`))
				readBackText = "Which saved command should I run? You can spell the part of the name that differs."
				readBack("which-command-at-garage", readBackText)
				for _, target := range []peer{requester, *competitor, *sameNameProvider} {
					target.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, target, "heartbeat", "")
				}
				answer(8, 3, "homophonic-garage-command", "right log", -0.01, false)
				choice = f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-homophonic-garage-command", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("homophonic-garage-command", savedProgramToolName, `{"command":"right_log","inputs":{}}`))
				readBack("which-command-at-garage-again", readBackText)
				for _, target := range []peer{requester, *competitor, *sameNameProvider} {
					target.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, target, "heartbeat", "")
				}
				answer(10, 4, "distinguished-garage-command", "W R I T E", -0.01, false)
				choice = f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-distinguished-garage-command", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("distinguished-garage-command", savedProgramToolName, `{"command":"write_log","inputs":{}}`))
				executor, registered = *sameNameProvider, sameNameRegistration
			case "cross_provider_same_device_after_command":
				readBackText = "Which saved command should I run? You can spell the part of the name that differs."
				readBack("which-prefix-command", readBackText)
				answer(6, 2, "bare-prefix-answer", "write log", -0.01, false)
				choice := f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-bare-prefix-answer", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("bare-prefix-answer", savedProgramToolName, `{"command":"write_log","inputs":{}}`))
				readBack("which-garage-command-after-prefix", readBackText)
				for _, target := range []peer{executor, *competitor} {
					target.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, target, "heartbeat", "")
				}
				answer(8, 3, "spelled-prefix-answer", "W R I T E", -0.01, false)
				choice = f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-spelled-prefix-answer", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("spelled-prefix-answer", savedProgramToolName, `{"command":"write_log","inputs":{}}`))
			case "cross_provider_distinct_devices":
				readBackText = "Which device should run the saved command? You can spell the part of the name that differs."
				readBack("which-provider", readBackText)
				for _, target := range []peer{executor, *competitor} {
					target.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, target, "heartbeat", "")
				}
				answer(6, 2, "hangar-answer", "Hangar PC", -0.01, false)
				choice := f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-hangar-answer", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("hangar-answer", savedProgramToolName, `{"command":"right_log","device":"Hangar PC","inputs":{}}`))
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				executor, registered, proposedCommand = *competitor, competingRegistration, "right_log"
			case "clarify_input_then_republish", "clarify_input_then_republish_invalid":
				readBackText = "What value should I use for title?"
				readBack("which-title", readBackText)
				answer(6, 2, "title-answer", "Training", -0.01, false)
				choice := f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-title-answer", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("title-answer", savedProgramToolName, `{"command":"flight_log","inputs":{"title":"Training"}}`))
				proposedInputs["title"] = "Training"
				readBackText = `Command: flight log. Device: Office PC. Input name: category, spelled ` + spellSavedProgramString("category") +
					`. Value: "Practice", exact spelling: ` + spellSavedProgramString("Practice") + `, end spelling. Input name: title, spelled ` +
					spellSavedProgramString("title") + `. Value: "Training", exact spelling: ` + spellSavedProgramString("Training") +
					", end spelling. Should I run it? Say confirm command or cancel command."
				readBack("first-clarified-confirmation", readBackText)
				sendTurn(requester, op, 8, 3, pcm)
				f.commit(pcm)
				f.provider(f.committed("stale-clarified-approval"))
				requester.reply(9)
				registered = republish(trial == "clarify_input_then_republish_invalid")
				f.provider(savedProgramFinal("stale-clarified-approval", "Confirm command", -0.01))
				checkTranscript(nextSharedEvent("transcript"), "Confirm command")
				if trial == "clarify_input_then_republish_invalid" {
					expectRejection("invalid_inputs")
					return
				}
				readBack("replacement-clarified-confirmation", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				answer(10, 4, "fresh-clarified-approval", "Confirm command", -0.01, false)
			case "clarify_input_same_provider_homophones":
				readBackText = savedProgramMeaningQuestion
				readBack("same-provider-conflict", readBackText)
				answer(6, 2, "which-flight-log", "flight log", -0.01, false)
				choice := f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-ambiguous-label", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("ambiguous-label", savedProgramToolName, `{"command":"flight_log","inputs":{}}`))
				readBack("still-ambiguous", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				return
			case "clarify_replacement_forced_approval":
				readBack("original-confirmation", readBackText)
				answer(6, 2, "replacement-request", "Run archive flight on Office PC with title Officer Briefing.", -0.01, false)
				choice := f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-replacement-nomination", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("replacement-nomination", savedProgramToolName, `{"command":"archive_flight","device":"Office PC","inputs":{"title":"Officer Briefing"}}`))
				f.wsCommand("conversation.item.create")
				readBackText = "What value should I use for title?"
				readBack("replacement-field-question", readBackText)
				answer(8, 3, "replacement-title", "Training", -0.01, false)
				choice = f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-replacement-value", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("replacement-value", savedProgramToolName, `{"command":"archive_flight","inputs":{"title":"Training"}}`))
				readBackText = `Command: archive flight. Device: Office PC. Input name: title. Value: "Training", exact spelling: ` + spellSavedProgramString("Training") + ", end spelling. Should I run it? Say confirm command or cancel command."
				readBack("replacement-fresh-confirmation", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				answer(10, 4, "replacement-approval", "Confirm command", -0.01, false)
				proposedCommand, proposedInputs = "archive_flight", object{"title": "Training"}
			case "cross_provider_homophones_direct", "cross_provider_one_won":
				readBackText = "Which device should run the saved command? You can spell the part of the name that differs."
				readBack("which-provider-with-overlap", readBackText)
				for _, target := range []peer{executor, *competitor} {
					target.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, target, "heartbeat", "")
				}
				return
			case "clarify_device_competing_command", "clarify_named_device_competing_command", "clarify_prefix_with_unresolved_value":
				readBackText = "Which saved command should I run? You can spell the part of the name that differs."
				readBack("which-command-after-ambiguous-target", readBackText)
				answer(6, 2, "only-device", "Office PC", -0.01, false)
				choice := f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-wrong-scope", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("wrong-scope", savedProgramToolName, `{"command":"flight_log","device":"Office PC","inputs":{}}`))
				readBack("still-needs-the-command", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				answer(8, 3, "scope-command", "the command flight log", -0.01, false)
				choice = f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-command-scope", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("command-scope", savedProgramToolName, `{"command":"the_command_flight_log","inputs":{}}`))
				proposedCommand = "the_command_flight_log"
				if trial == "clarify_prefix_with_unresolved_value" {
					readBackText = "What value should I use for title?"
					readBack("prefix-value-question", readBackText)
					executor.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, executor, "heartbeat", "")
					answer(10, 4, "prefix-title-answer", "Training", -0.01, false)
					choice = f.wsCommand("response.create")["response"].(object)
					f.provider(responseCreated("first-prefix-title", choice["metadata"].(object)["turn"].(string)))
					f.provider(dcsToolTerminal("prefix-title", savedProgramToolName, `{"command":"the_command_flight_log","inputs":{"title":"Training"}}`))
					proposedInputs["title"] = "Training"
				}
			case "clarify_device_with_unresolved_value", "clarify_device_mixed_types":
				readBackText = "Which device should run flight log? You can spell the part of the name that differs."
				readBack("unresolved-device", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				answer(6, 2, "device-letter-answer", "spelled K N I G H T", -0.01, false)
				choice := f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-target-with-field", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("target-with-field", savedProgramToolName, `{"command":"flight_log","device":"Knight","inputs":{}}`))
				if trial == "clarify_device_mixed_types" {
					break
				}
				readBackText = "What value should I use for title?"
				readBack("unresolved-title", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				answer(8, 3, "target-title-answer", "Training", -0.01, false)
				choice = f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-typed-value-for-target", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("typed-value-for-target", savedProgramToolName, `{"command":"flight_log","inputs":{"title":"Training"}}`))
				proposedInputs["title"] = "Training"
			case "unrelated_registration_readback":
				readBackText = "Command: " + spokenProgramName(proposedCommand) + ". Device: Office PC. No inputs. Should I run it? Say confirm command or cancel command."
				readBack("long-command-unchanged", readBackText)
				answer(6, 2, "long-command-confirm", "Confirm command", -0.01, false)
			case "cross_provider_homophones_readback":
				readBackText = strings.Replace(readBackText, "Command: flight log.", "Command: "+spelledSavedProgramLabel("write_log")+".", 1)
				readBackText = strings.Replace(readBackText, "Device: Office PC.", "Device: "+spelledSavedProgramLabel("Knight")+".", 1)
				readBack("distinct-cross-provider-identity", readBackText)
				answer(6, 2, "cross-provider-confirm", "Confirm command", -0.01, false)
			case "clarify_input_cancellation", "clarify_input_abort":
				readBackText = "What value should I use for title?"
				readBack("missing-title-before-cancellation", readBackText)
				control := "Cancel"
				if trial == "clarify_input_abort" {
					control = "Abort"
				}
				answer(6, 2, "cancel-clarification", control, -0.01, false)
				feedback := f.wsCommand("response.create")["response"].(object)
				if feedback["tool_choice"] == "auto" && trial == "clarify_input_abort" {
					f.provider(responseCreated("first-abort-as-value", feedback["metadata"].(object)["turn"].(string)))
					f.provider(dcsToolTerminal("abort-as-value", savedProgramToolName, `{"command":"flight_log","inputs":{"title":"Abort"}}`))
				}
				expectRejection("cancelled_by_pilot")
				if feedback["tool_choice"] != "none" || !strings.Contains(feedback["instructions"].(string), "was cancelled") {
					t.Fatal(feedback)
				}
				return
			case "clarify_device_competitor_withdrawn":
				expectRejection("definition_changed")
				return
			case "clarify_device", "clarify_device_cancel_named":
				readBackText = "Which device should run flight log?"
				readBack("missing-device-question", readBackText)
				if trial == "clarify_device_cancel_named" {
					answer(6, 2, "cancel-before-device", "Cancel Flight Log", -0.01, false)
					expectRejection("cancelled_by_pilot")
					nextSharedEvent("outcome")
					readBackText = "The saved command was cancelled."
					readBack("cancelled-feedback", readBackText)
					answer(8, 3, "name-after-cancelled-device", "Office PC", -0.01, false)
					if next := f.wsCommand("response.create")["response"].(object); next["conversation"] == "none" {
						t.Fatal("the late device answer still matched the cancelled request", next)
					}
					executor.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, executor, "heartbeat", "")
					return
				}
				answer(6, 2, "name-only", "Office PC", -0.01, true)
				choice := f.wsCommand("response.create")["response"].(object)
				if choice["conversation"] != "none" || !strings.Contains(choice["instructions"].(string), "Office PC") {
					t.Fatal(choice)
				}
				f.provider(responseCreated("first-device-name", choice["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("device-name", savedProgramToolName, `{"command":"flight_log","device":"Office PC","inputs":{}}`))
				competitor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, *competitor, "heartbeat", "")
			case "clarify_command_homophone":
				readBackText = savedProgramMeaningQuestion
				readBack("which-command-question", readBackText)
				for i, phrase := range []string{"flight log", "spelled L O G"} {
					id := []string{"still-homophonic", "spelled-answer"}[i]
					answer(6+2*i, 2+i, id, phrase, -0.01, false)
					choice := f.wsCommand("response.create")["response"].(object)
					if choice["conversation"] != "none" || !strings.Contains(choice["instructions"].(string), phrase) {
						t.Fatal(choice)
					}
					f.provider(responseCreated("first-"+id, choice["metadata"].(object)["turn"].(string)))
					f.provider(dcsToolTerminal(id, savedProgramToolName, `{"command":"flight_log","inputs":{}}`))
					if i == 0 {
						readBack("repeat-which-command", readBackText)
						executor.send(object{"type": "heartbeat"})
						expectSavedProgramFrame(t, executor, "heartbeat", "")
					}
				}
			case "clarify_input", "clarify_input_extra", "clarify_input_republished", "clarify_input_unrelated", "clarify_input_wrong_item", "clarify_input_multiple", "clarify_input_ungrounded", "clarify_input_numeric", "clarify_input_decimal", "clarify_input_spoken_hundred", "clarify_input_large_catalog":
				readBackText = "What value should I use for title?"
				readBack("missing-title-question", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				phrase := "Training"
				if trial == "clarify_input_unrelated" {
					phrase = "What time is it?"
				}
				if trial == "clarify_input_numeric" {
					phrase = "one thousand"
				}
				if trial == "clarify_input_decimal" {
					phrase = "one point five"
				}
				if trial == "clarify_input_spoken_hundred" {
					phrase = "one hundred and one"
				}
				if trial == "clarify_input_wrong_item" {
					sendTurn(requester, op, 6, 2, pcm)
					f.commit(pcm)
					f.provider(savedProgramFinal("different-item", "Unrelated", -0.01))
					f.provider(f.committed("title-answer"))
					requester.reply(7)
					f.provider(savedProgramFinal("title-answer", phrase, -0.01))
					checkTranscript(nextSharedEvent("transcript"), phrase)
				} else if trial == "clarify_input_decimal" {
					answer(6, 2, "split-decimal", "one. Point five.", -0.01, false)
					choice := f.wsCommand("response.create")["response"].(object)
					f.provider(responseCreated("first-split-number", choice["metadata"].(object)["turn"].(string)))
					f.provider(dcsToolTerminal("split-number", savedProgramToolName, `{"command":"flight_log","inputs":{"title":1.5}}`))
					readBack("decimal-boundary-reask", readBackText)
					executor.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, executor, "heartbeat", "")
					answer(8, 3, "title-answer", phrase, -0.01, false)
				} else {
					answer(6, 2, "title-answer", phrase, -0.01, false)
				}
				choice := f.wsCommand("response.create")["response"].(object)
				if choice["conversation"] != "none" || !strings.Contains(choice["instructions"].(string), `input "title"`) ||
					!strings.Contains(choice["instructions"].(string), phrase) {
					t.Fatal(choice)
				}
				if trial == "clarify_input_republished" {
					republish(false)
				}
				f.provider(responseCreated("first-structured-title", choice["metadata"].(object)["turn"].(string)))
				structured := `{"command":"flight_log","inputs":{"title":"Training"}}`
				if trial == "clarify_input_extra" {
					structured = `{"command":"flight_log","inputs":{"title":"Training","category":"Other"}}`
				}
				if trial == "clarify_input_numeric" {
					structured = `{"command":"flight_log","inputs":{"title":1000}}`
				}
				if trial == "clarify_input_decimal" {
					structured = `{"command":"flight_log","inputs":{"title":1.5}}`
				}
				if trial == "clarify_input_spoken_hundred" {
					structured = `{"command":"flight_log","inputs":{"title":101}}`
					proposedInputs["title"] = float64(101)
				}
				f.provider(dcsToolTerminal("structured-title", savedProgramToolName, structured))
				if trial == "clarify_input_republished" {
					expectRejection("definition_changed")
					return
				}
				if trial == "clarify_input_extra" || trial == "clarify_input_unrelated" {
					readBack("ask-for-title-again", readBackText)
					executor.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, executor, "heartbeat", "")
					return
				}
				if trial != "clarify_input_numeric" && trial != "clarify_input_decimal" && trial != "clarify_input_spoken_hundred" {
					proposedInputs["title"] = "Training"
				}
				if trial == "clarify_input_multiple" {
					readBackText = "What value should I use for callsign?"
					readBack("missing-callsign-question", readBackText)
					executor.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, executor, "heartbeat", "")
					answer(8, 3, "callsign-answer", "Jester", -0.01, true)
					choice := f.wsCommand("response.create")["response"].(object)
					if !strings.Contains(choice["instructions"].(string), `input "callsign"`) {
						t.Fatal(choice)
					}
					f.provider(responseCreated("first-structured-callsign", choice["metadata"].(object)["turn"].(string)))
					f.provider(dcsToolTerminal("structured-callsign", savedProgramToolName, `{"command":"flight_log","inputs":{"callsign":"Jester"}}`))
					proposedInputs["callsign"] = "Jester"
				}
			case "approve_after_unclear":
				readBack("initial-readback", readBackText)
				answer(6, 2, "weak-reply", "Confirm command", -1, true)
				readBack("weak-readback", readBackText)
				answer(8, 3, "question-reply", "Confirm command?", -0.01, false)
				readBack("question-readback", readBackText)
				answer(10, 4, "strong-reply", "Confirm command", -0.01, false)
			case "lost_result", "shortcut_dispatched", "shortcut_partial", "shortcut_lost_result":
				readBack("initial-readback", readBackText)
				answer(6, 2, "strong-reply", "Confirm command", -0.01, true)
			case "deny", "deny_abort", "deny_cancel", "deny_stop", "deny_saved_program", "deny_named_program", "deny_named_target":
				readBack("initial-readback", readBackText)
				request, utterance := 6, 2
				denial := "Cancel command"
				if trial != "deny" {
					denial = strings.TrimPrefix(trial, "deny_")
				}
				if trial == "deny_saved_program" {
					denial = "No, cancel the saved program"
				}
				if trial == "deny_named_program" {
					denial = "Cancel Flight Log"
				}
				if trial == "deny_named_target" {
					answer(request, utterance, "cancel-other-confirmation", "Cancel Flight Log on Hangar PC", -0.01, false)
					readBack("readback-after-other-cancellation", readBackText)
					executor.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, executor, "heartbeat", "")
					request, utterance = request+2, utterance+1
					denial = "Cancel Flight Log on Office PC"
				}
				answer(request, utterance, "negative-reply", denial, -0.01, false)
				record := expectSavedProgramFrame(t, executor, "conversation_event", "outcome")["event"].(object)["record"].(object)
				if record["result"] != "rejected" || record["reason"] != "saved_program_cancelled_by_pilot" {
					t.Fatal(record)
				}
				nextSharedEvent("outcome")
				if trial != "deny" {
					readBackText = "The saved command was cancelled."
					readBack("cancelled-feedback", readBackText)
					answer(request+2, utterance+1, "yes-after-denial", "Yes", -0.01, false)
					if next := f.wsCommand("response.create")["response"].(object); next["conversation"] == "none" {
						t.Fatal("a new yes still matched the canceled request", next)
					}
					executor.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, executor, "heartbeat", "")
				} else {
					checkRecoveredReply(denial)
				}
				return
			case "registration_changed", "registration_rejects_inputs", "registration_adds_competitor":
				readBack("initial-readback", readBackText)
				sendTurn(requester, op, 6, 2, pcm)
				f.commit(pcm)
				f.provider(f.committed("stale-reply"))
				requester.reply(7)
				next := republish(trial == "registration_rejects_inputs")
				f.provider(savedProgramFinal("stale-reply", "Confirm command", -0.01))
				checkTranscript(nextSharedEvent("transcript"), "Confirm command")
				if trial == "registration_changed" {
					registered = next
					readBack("new-registration-readback", readBackText)
					executor.send(object{"type": "heartbeat"})
					expectSavedProgramFrame(t, executor, "heartbeat", "")
					answer(8, 3, "new-registration-reply", "Confirm command", -0.01, false)
					break
				}
				if trial == "registration_adds_competitor" {
					expectRejection("request_not_explicit")
				} else {
					expectRejection("invalid_inputs")
				}
				return
			case "registration_during_nomination":
				readBack("replacement-nomination-readback", readBackText)
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				answer(6, 2, "replacement-nomination-approval", "Confirm command", -0.01, false)
			case "readback_homophone":
				readBack("spelled-command-readback", readBackText)
				answer(6, 2, "natural-approval", "Yes, go ahead", -0.01, false)
			case "invalid_registration_during_nomination":
				expectRejection("invalid_inputs")
				return
			case "direct_input_mismatch", "direct_weak_asr", "direct_missing_asr", "direct_command_prefix",
				"direct_competing_command_period", "optional_prefix_conflict", "competitor_withdrawn_during_nomination",
				"readback_command_collision", "readback_input_collision", "readback_target_collision":
				expectRejection("request_not_explicit")
				return
			case "readback_case_changed", "readback_spaces_changed":
				altered := strings.Replace(readBackText, "Test Flight", "test Flight", 1)
				if trial == "readback_spaces_changed" {
					altered = strings.Replace(readBackText, "Test Flight", "Test  Flight", 1)
				}
				readBack("altered-readback", altered)
				answer(6, 2, "unarmed-reply", "Confirm command", -0.01, false)
				if next := f.wsCommand("response.create")["response"].(object); next["conversation"] == "none" {
					t.Fatal("the altered read-back was armed")
				}
				executor.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, executor, "heartbeat", "")
				return
			}
			invoke := expectSavedProgramFrame(t, executor, "capability_invoke", "")
			sentInputs := invoke["arguments"].(object)
			if invoke["publication_id"] != registered["publication_id"] || invoke["read_only"] != false || invoke["capability_id"] != proposedCommand ||
				!maps.Equal(sentInputs, proposedInputs) {
				t.Fatal(invoke)
			}
			if trial == "lost_result" || trial == "shortcut_lost_result" {
				executor.c.Close()
				record := expectSavedProgramFrame(t, legacy, "conversation_event", "outcome")["event"].(object)["record"].(object)
				if record["result"] != "unknown" {
					t.Fatal(record)
				}
				nextSharedEvent("outcome")
				checkRecoveredReply("Confirm command")
				rejoined, replay := savedProgramPeer(t, f.ln, true, commandFeatures...)
				if replay["seq"] != strconv.Itoa(conversationSeq) {
					t.Fatalf("unexpected settlement history: %v", replay)
				}
				rejoined.send(publication)
				if fresh := rejoined.read("capability_publish_reply"); fresh["result"] != "ok" ||
					fresh["publication_id"] == invoke["publication_id"] {
					t.Fatal(fresh)
				}
				rejoined.read("capability_availability")
				rejoined.send(object{"type": "heartbeat"})
				expectSavedProgramFrame(t, rejoined, "heartbeat", "")
				return
			}
			result := object{
				"type": capabilityResult, "conversation_id": invoke["conversation_id"], "call_id": invoke["call_id"],
				"provider_id": invoke["provider_id"], "publication_id": invoke["publication_id"],
				"result": "executed", "output": object{"status": proof},
			}
			wantResult, wantReason := "executed", "saved_program_"+proof
			if trial == "shortcut_partial" {
				delete(result, "output")
				wantResult, wantReason = "unknown", "saved_program_dispatch_unconfirmed"
				result["result"], result["reason"] = wantResult, "dispatch_unconfirmed"
			}
			executor.send(result)
			executor.send(result)
			record := expectSavedProgramFrame(t, legacy, "conversation_event", "outcome")["event"].(object)["record"].(object)
			if record["result"] != wantResult || record["reason"] != wantReason {
				t.Fatal(record)
			}
			nextSharedEvent("outcome")
			if trial == "clarify_input" {
				checkRecoveredReply("Training")
			}
			switch trial {
			case "shortcut_dispatched":
				readBack("shortcut-feedback", "I sent the shortcut's key events.")
			case "shortcut_partial":
				readBack("shortcut-feedback", "I could not confirm that all shortcut key events were sent.")
			default:
				requester.status(op, false, false)
			}
			executor.send(object{"type": "heartbeat"})
			expectSavedProgramFrame(t, executor, "heartbeat", "")
		})
	}
}

func TestSavedShortcutNegotiationSeparatesLegacyAndCurrentPublications(t *testing.T) {
	f := newRealtimeFixture(t, func(ln net.Listener) net.Listener {
		return savedProgramSettingsListener{&capabilityFixtureListener{Listener: ln}, true}
	})
	base, _ := savedProgramPeer(t, f.ln, false, savedShortcutsFeature)
	legacy, _ := savedProgramPeer(t, f.ln, true)
	current, _ := savedProgramPeer(t, f.ln, true, savedShortcutsFeature)
	descriptor := func(id, proof string) object {
		return object{"id": id, "readOnly": false, "tool": dcsTool(id, id, object{}),
			"saved_program": object{"device": "Office PC", "confirmation": "always", "success": proof, "feedback": "quiet"}}
	}
	legacy.send(object{"type": capabilityPublish, "context": map[string]any{}, "request_id": 2,
		"capabilities": []object{descriptor("shortcut", "dispatched")}})
	if reply := legacy.read("capability_publish_reply"); reply["result"] != "invalid" {
		t.Fatal(reply)
	}
	current.send(object{"type": capabilityPublish, "context": map[string]any{}, "request_id": 2,
		"capabilities": []object{descriptor("program", "completed"), descriptor("shortcut", "dispatched")}})
	if reply := current.read("capability_publish_reply"); reply["result"] != "ok" {
		t.Fatal(reply)
	}
	for _, test := range []struct {
		peer peer
		want []string
	}{
		{base, nil},
		{legacy, []string{"completed"}},
		{current, []string{"completed", "dispatched"}},
	} {
		frame := test.peer.read("capability_availability")
		var proofs []string
		for _, publication := range frame["providers"].([]any) {
			for _, item := range publication.(object)["capabilities"].([]any) {
				proofs = append(proofs, item.(object)["saved_program"].(object)["success"].(string))
			}
		}
		if !slices.Equal(test.want, proofs) {
			t.Fatalf("availability has proofs %v, want %v", proofs, test.want)
		}
	}
}

func TestSavedProgramLegacyHandoffWithholdsToolWithoutASR(t *testing.T) {
	f := newRealtimeFixture(t, func(ln net.Listener) net.Listener {
		return savedProgramSettingsListener{&capabilityFixtureListener{Listener: ln}, true}
	})
	origin, _ := savedProgramPeer(t, f.ln, false, voiceHandoffFeature)
	origin.read(voiceStateType)
	successor, initial := savedProgramPeer(t, f.ln, true, voiceHandoffFeature)
	state := successor.read(voiceStateType)
	successor.send(object{"type": capabilityPublish, "context": map[string]any{}, "request_id": 2, "capabilities": []object{
		{"id": deviceClockCapability, "readOnly": true, "tool": deviceClockTool},
		{"id": "flight_log", "readOnly": false,
			"saved_program": object{"device": "Office PC", "confirmation": "always", "success": "completed", "feedback": "quiet"},
			"tool":          dcsTool("flight_log", "Write a flight label.", object{})},
	}})
	if got := successor.read("capability_publish_reply"); got["result"] != "ok" {
		t.Fatal(got)
	}
	origin.read("capability_availability")
	successor.read("capability_availability")
	origin.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	origin.reply(2)
	origin.status(nil, false, false)
	origin.send(object{"type": "start", "request_id": 3})
	op := origin.reply(3)["operation_id"]
	origin.status(op, false, false)
	expectSharedEvent(origin, "conversation_event", initial, "1", "state")
	expectSharedEvent(successor, "conversation_event", initial, "1", "state")
	f.watch(f.peers)
	successor.send(selectVoiceRequest(state, 3))
	if selected := successor.read(voiceStateType); selected["role"] != "owner" {
		t.Fatal(selected)
	}
	if got := successor.read(voiceSelectReply); got["result"] != "ok" {
		t.Fatal(got)
	}
	successor.send(object{"type": "media_ready", "request_id": 4, "ready": true})
	successor.reply(4)
	successor.status(op, false, false)
	pcm := testPCM(12, 9)
	sendTurn(successor, op, 5, 1, pcm)
	f.commit(pcm)
	f.provider(f.committed("after-legacy-handoff"))
	response := f.wsCommand("response.create")["response"].(object)
	tools, ok := response["tools"].([]any)
	tools = withoutRealTimerTools(tools)
	if !ok || len(tools) != 1 || tools[0].(object)["name"] != deviceClockCapability {
		t.Fatalf("handoff must keep the clock and withhold saved programs without ASR setup: %v", response)
	}
	successor.reply(6)
}

type savedProgramSettingsListener struct {
	net.Listener
	defaultConfirmation bool
}

type savedProgramSettingsConn struct {
	capabilityFixtureConn
	defaultConfirmation bool
}

func (l savedProgramSettingsListener) Accept() (net.Conn, error) {
	conn, err := l.Listener.Accept()
	if err != nil {
		return nil, err
	}
	return savedProgramSettingsConn{conn.(capabilityFixtureConn), l.defaultConfirmation}, nil
}

func (c savedProgramSettingsConn) CommandConfirmationDefault(*bool) (bool, error) {
	return c.defaultConfirmation, nil
}

func (c savedProgramSettingsConn) ClaimCommandConfirmationDefault(expected bool, claim func() bool) bool {
	return c.defaultConfirmation == expected && claim()
}

func (c savedProgramSettingsConn) ClaimSavedProgramAttachment(claim func() bool) bool {
	return claim()
}

func savedProgramPeer(t *testing.T, ln net.Listener, offersPrograms bool, features ...string) (peer, object) {
	t.Helper()
	conn, err := net.DialTimeout("tcp", ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	if err := conn.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
		t.Fatal(err)
	}
	p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
	offer := append([]string{capabilityFeature}, features...)
	if offersPrograms {
		offer = append(offer, savedProgramsFeature)
	}
	p.send(object{"type": "hello", "request_id": 1, "version": 3, "optional_features": offer})
	h := p.read("hello_reply")
	offersShortcuts := offersPrograms && slices.Contains(features, savedShortcutsFeature)
	if features, ok := h["optional_features"].([]any); !ok || !slices.Contains(features, any(capabilityFeature)) ||
		slices.Contains(features, any(savedProgramsFeature)) != offersPrograms ||
		slices.Contains(features, any(savedShortcutsFeature)) != offersShortcuts {
		t.Fatalf("unexpected saved program negotiation: %v", h)
	}
	p.read("status")
	snapshot := p.read("conversation_snapshot")
	ready := expectSavedProgramFrame(t, p, "conversation_ready", "")
	if ready["conversation_id"] != snapshot["conversation_id"] || ready["seq"] != snapshot["seq"] {
		t.Fatal(ready)
	}
	p.read("capability_availability")
	return p, snapshot
}

func savedProgramFinal(item, phrase string, score float64) object {
	bytes := make([]int, len(phrase))
	for i := range bytes {
		bytes[i] = int(phrase[i])
	}
	return object{"type": "conversation.item.input_audio_transcription.completed", "item_id": item, "content_index": 0,
		"transcript": phrase, "logprobs": []object{{"bytes": bytes, "logprob": score}}}
}

func expectSavedProgramFrame(t *testing.T, p peer, kind, eventKind string) object {
	t.Helper()
	for {
		wire, err := readLine(p.r)
		if err != nil {
			t.Fatal(err)
		}
		var frame object
		if err := json.Unmarshal(wire, &frame); err != nil {
			t.Fatal(err)
		}
		if frame["type"] == kind && (eventKind == "" || frame["event"].(object)["type"] == eventKind) {
			return frame
		}
		if frame["type"] == "capability_invoke" {
			t.Fatalf("unexpected execution: %s", wire)
		}
	}
}
