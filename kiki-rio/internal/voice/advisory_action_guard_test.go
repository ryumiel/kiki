package voice

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
)

func TestAdvisoryRequestsNeverDispatchSimulatorActions(t *testing.T) {
	for _, text := range []string{
		"지금 연료로 항모로 돌아가면 얼마나 남아? 육상 대체공항으로 가면?",
		"새 윙맨한테 인계하게 바뀐 집결 시간하고 주파수만 한 문장으로 정리해줘.",
		"Compare fuel remaining for carrier versus divert.",
		"Summarize the new rendezvous time for wingman handoff.",
		"Give me one line for the new wingman.",
		"Draft what to send to the wingman.",
		"Summarize the handoff, do not send it.",
		"Compare fuel using preset 1 versus divert.",
	} {
		for _, shared := range []bool{false, true} {
			t.Run(text+map[bool]string{false: "/direct", true: "/shared"}[shared], func(t *testing.T) {
				peer := &voiceAttachment{attachment: &attachment{}}
				epoch := &deliveryEpoch{}
				g := &generation{origin: peer, epoch: epoch, token: 1, dcs: &dcsTurn{}, dcsInputItem: "pilot"}
				op := &voiceOperation{writes: make(chan providerAction, 1)}
				s := &voiceService{operation: op, generation: g, pilot: &pilotTurn{origin: peer, epoch: epoch, item: "pilot", published: true, text: text}}
				call := &dcsToolCall{Name: "execute_comm", CallID: "call"}
				if shared {
					call.publicationTool = &publishedTool{descriptor: object{"id": "execute_comm", "readOnly": false}}
				}
				s.dispatchDCSTool(g, call)
				select {
				case result := <-op.writes:
					if result.toolResult["reason"] != "advisory_only" {
						t.Fatalf("unexpected result: %v", result.toolResult)
					}
				default:
					t.Fatal("advisory guard did not return a rejection")
				}
			})
		}
	}
}

func TestAdvisoryGuardKeepsExplicitCompoundActions(t *testing.T) {
	for _, text := range []string{
		"Compare the fuel, then switch to the divert.",
		"연료를 비교하고 대체공항으로 바꿔줘.",
		"Summarize the handoff and send it.",
	} {
		if advisoryOnlyPilotRequest(text) {
			t.Fatalf("explicit action lost: %q", text)
		}
	}
}
func TestLatePilotDraftRejectsTransmissionBeforeCoreWrite(t *testing.T) {
	testLatePilotAction(t, "Give me one line for the new wingman.", false)
}

func TestLateExplicitPilotRequestDispatchesOnce(t *testing.T) {
	testLatePilotAction(t, "Request refueling.", true)
}

func testLatePilotAction(t *testing.T, speech string, shouldSend bool) {
	t.Helper()
	var posts atomic.Int32
	snapshot := object{"observation_id": "one", "binding": object{"core_instance_id": "core", "mission_id": "mission", "generation": 1, "player_revision": 1}, "lifecycle": object{"status": "active"}}
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/v1/state":
			_ = json.NewEncoder(w).Encode(object{"context": snapshot})
		case "/v1/context/snapshot":
			_ = json.NewEncoder(w).Encode(snapshot)
		case "/v1/stream":
			testContextStream(w, r, snapshot)
		case "/v1/tools":
			_ = json.NewEncoder(w).Encode(object{"binding": object{"instance": "core", "mission": object{"mission": "mission", "generation": 1, "player_revision": 1}},
				"tools": []object{{"id": "execute_comm", "readOnly": false, "tool": dcsActions[0]}}})
		case "/v1/tools/call":
			posts.Add(1)
			var request object
			_ = json.NewDecoder(r.Body).Decode(&request)
			_ = json.NewEncoder(w).Encode(object{"outcome": "queued", "executed": true, "trace_id": request["trace_id"]})
		case "/":
			ws, err := websocket.Accept(w, r, nil)
			if err == nil {
				defer ws.CloseNow()
				ctx, stop := context.WithTimeout(r.Context(), 2*time.Second)
				defer stop()
				if _, err := coreRead(ctx, ws); err != nil {
					return
				}
				_ = writeJSONMessage(ctx, ws, object{"type": "handshake", "version": coreVersion, "role": "core"})
				probe, err := coreRead(ctx, ws)
				if err != nil {
					return
				}
				_ = writeJSONMessage(ctx, ws, object{"type": "health_ack", "timestamp": probe["timestamp"]})
				_, _ = coreRead(ctx, ws)
			}
		}
	}))
	defer core.Close()
	defer core.CloseClientConnections()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	f, p, op := lifecycleVoice(t, route, func(c *serviceConfig) { c.expectPilotTranscript = true })
	create := dcsTestTurn(f, p, op, 4, 1, nil)
	token := create["metadata"].(object)["turn"].(string)
	proposeDCSTool(f, token, "premature", "execute_comm", `{"intent":"COMMS.TANKER_REQUEST_REFUEL"}`)
	select {
	case command := <-f.commands:
		t.Fatalf("action settled before pilot transcript: %v", command)
	case <-time.After(120 * time.Millisecond):
	}
	f.provider(pilotFinal("pilot-1", speech))
	p.read("transcript")
	item := f.wsCommand("conversation.item.create")["item"].(object)
	var result object
	if err := json.Unmarshal([]byte(item["output"].(string)), &result); err != nil {
		t.Fatalf("late result: %v %v", result, err)
	}
	if shouldSend && (posts.Load() != 1 || result["outcome"] != "queued") {
		t.Fatalf("explicit request was not sent once: %v %d", result, posts.Load())
	}
	if !shouldSend && (posts.Load() != 0 || result["reason"] != "advisory_only") {
		t.Fatalf("sent %d simulator actions", posts.Load())
	}
}
func TestRawMutationCannotBypassDeferredSetting(t *testing.T) {
	for _, text := range []string{"Wait until I say now, tune preset five.", "Hold preset five until I say now", "Now"} {
		peer := &voiceAttachment{attachment: &attachment{}}
		epoch := &deliveryEpoch{}
		g := &generation{origin: peer, epoch: epoch, token: 2, dcs: &dcsTurn{}, dcsInputItem: "pilot"}
		op := &voiceOperation{writes: make(chan providerAction, 1)}
		if text == "Now" {
			mission := "mission"
			baseline := coreContext{Binding: coreBinding{Instance: "core", Mission: &mission, Revision: 1}}
			baseline.Lifecycle.Status = "active"
			g.dcs.baseline.Store(&baseline)
			op.pendingSetting = &deferredSetting{binding: baseline.Binding, origin: peer, epoch: epoch}
		}
		s := &voiceService{operation: op, generation: g, pilot: &pilotTurn{origin: peer, epoch: epoch, item: "pilot", published: true, text: text}}
		call := &dcsToolCall{Name: "execute_jester", Arguments: `{"intent":"JESTER.TUNE_ARC182_PRESET","channel":5}`}
		s.dispatchDCSTool(g, call)
		result := <-op.writes
		if result.toolResult["reason"] != "advisory_only" {
			t.Fatalf("%q bypassed held setting: %v", text, result.toolResult)
		}
	}
}

func TestStaleHoldAllowsNewPlayersExplicitSetting(t *testing.T) {
	mission := "mission"
	old := coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1}
	current := old
	current.Revision++
	baseline := coreContext{Binding: current}
	baseline.Lifecycle.Status = "active"
	peer := &voiceAttachment{}
	epoch := &deliveryEpoch{}
	g := &generation{origin: peer, epoch: epoch, dcs: &dcsTurn{}, dcsInputItem: "pilot"}
	g.dcs.baseline.Store(&baseline)
	pending := &deferredSetting{origin: peer, epoch: epoch, binding: old}
	s := &voiceService{operation: &voiceOperation{pendingSetting: pending}, pilot: &pilotTurn{origin: peer, epoch: epoch, item: "pilot", published: true, text: "Tune preset five."}}
	call := &dcsToolCall{Name: "execute_jester", Arguments: `{"intent":"JESTER.TUNE_ARC182_PRESET","channel":5}`}
	if s.blocksPendingSettingBypass(g, call) || s.operation.pendingSetting != nil {
		t.Fatal("new player's explicit setting was blocked by an old hold")
	}
	s.pilot.text = "Now"
	if !s.blocksPendingSettingBypass(g, call) {
		t.Fatal("bare release cue authorized new arguments")
	}
}
