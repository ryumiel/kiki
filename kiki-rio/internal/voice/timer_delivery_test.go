package voice

import (
	"context"
	"encoding/json"
	"fmt"
	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
)

func TestMissionTimerCompletionUsesContextSequence(t *testing.T) {
	for _, mode := range []string{"manual", "supervised"} {
		t.Run(mode, func(t *testing.T) {
			core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.URL.RawQuery != "subscribe=context" {
					t.Errorf("unexpected query: %s", r.URL.RawQuery)
				}
				w.Header().Set("Content-Type", "text/event-stream")
				snapshot := object{"observation_id": "one", "binding": object{
					"core_instance_id": "core", "mission_id": "one", "generation": 1, "player_revision": 1,
				}, "lifecycle": object{"status": "active"}}
				writeTestContextEvent(w, snapshot, 1)
				fmt.Fprint(w, "data: {\"type\":\"event\",\"payload\":{\"kind\":\"context_event\",\"version\":1,\"core_instance_id\":\"core\",\"event_sequence\":2,\"event\":{\"kind\":\"mission_timer_elapsed\",\"timer_id\":\"t1\"}}}\n\n")
				w.(http.Flusher).Flush()
			}))
			defer core.Close()
			ctx, cancel := context.WithTimeout(t.Context(), time.Second)
			defer cancel()
			control := "ws" + strings.TrimPrefix(core.URL, "http")
			var route *DCSRoute
			var err error
			if mode == "manual" {
				route, err = NewDCSRoute(control, core.URL, fixtureToken)
			} else {
				route, err = NewSupervisedDCSRoute(control, core.URL)
				if err == nil {
					route.streamClient.Transport = core.Client().Transport
				}
				ctx = context.WithValue(ctx, coreAttachmentContextKey{}, &integrationDCSConn{ctx: ctx, token: fixtureToken})
			}
			if err != nil {
				t.Fatal(err)
			}
			var got string
			streamCoreContext(ctx, route, func(*coreContext) bool { return true }, func(instance, id string) bool {
				got = instance + "/" + id
				return true
			})
			if got != "core/t1" {
				t.Fatalf("completion = %q", got)
			}
		})
	}
}

func TestTimerDeliveryAssociatesExpiryAndHonorsCancel(t *testing.T) {
	op := &voiceOperation{application: &integrationOperation{Timers: coremodule.MissionTimers[*ApplicationCall]{Reminders: map[string]string{"a": ""}}}, realTimers: map[string]*time.Timer{"b": time.NewTimer(time.Hour)}}
	defer op.realTimers["b"].Stop()
	s := &voiceService{operation: op}
	op.fixtureApplication()
	s.onTimerExpired(timerExpired{operation: op, timerID: "other", kind: "mission"})
	s.onTimerExpired(timerExpired{operation: op, timerID: "a", kind: "mission"})
	s.onTimerExpired(timerExpired{operation: op, timerID: "a", kind: "mission"})
	if len(op.pendingTimerSpeech) != 1 {
		t.Fatalf("mission completions: %v", op.pendingTimerSpeech)
	}
	delete(op.realTimers, "b")
	s.onTimerExpired(timerExpired{operation: op, timerID: "b", kind: "real"})
	if len(op.pendingTimerSpeech) != 1 {
		t.Fatal("cancelled real timer announced")
	}
}
func TestTimerSpeechWaitsForPilotAndUsesExistingOutput(t *testing.T) {
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	op := &voiceOperation{ctx: ctx, provider: &realtimeProvider{}, writes: make(chan providerAction, 2)}
	peer := &voiceAttachment{attachment: &attachment{ready: true}}
	s := &voiceService{operation: op, current: peer, input: &inputLease{}}
	op.fixtureApplication()
	op.pendingTimerSpeech = []timerExpired{{operation: op, kind: "real", timerID: "x", reminder: "Check fuel."}}
	s.advanceTimerSpeech()
	if len(op.writes) != 0 || len(op.pendingTimerSpeech) != 1 {
		t.Fatal("spoke during pilot input")
	}
	s.input = nil
	op.interrupt.waiting = &waitingUtterance{}
	s.advanceTimerSpeech()
	if len(op.writes) != 0 || len(op.pendingTimerSpeech) != 1 {
		t.Fatal("timer preempted waiting pilot input")
	}
	op.interrupt.waiting = nil
	s.advanceTimerSpeech()
	select {
	case action := <-op.writes:
		if action.kind != providerCreate || !action.announcement || action.instructions != interaction.AnnouncementInstructions("Your timer is complete. Check fuel.") {
			t.Fatalf("unexpected output: %+v", action)
		}
	default:
		t.Fatal("completion did not create speech")
	}
	if len(op.pendingTimerSpeech) != 0 {
		t.Fatal("completion not consumed")
	}
	s.finishGeneration()
}

func TestMissionTimerEarlyCompletionAssociatesOnce(t *testing.T) {
	op := &voiceOperation{application: &integrationOperation{Timers: coremodule.MissionTimers[*ApplicationCall]{Reminders: make(map[string]string)}}}
	op.fixtureApplication().Timers.PendingStarts = map[*ApplicationCall]bool{&ApplicationCall{Name: "start_mission_timer"}: true}
	s := &voiceService{operation: op}
	op.fixtureApplication()
	s.onTimerExpired(timerExpired{operation: op, timerID: "m1", kind: "mission"})
	op.fixtureApplication().ApplyToolResult(&ApplicationCall{Name: "start_mission_timer"}, object{"outcome": "executed", "timer_id": "m1"})
	s.onTimerExpired(timerExpired{operation: op, timerID: "m1", kind: "mission"})
	if len(op.pendingTimerSpeech) != 1 {
		t.Fatalf("got %d completions", len(op.pendingTimerSpeech))
	}
}
func TestMissionTimerSharedResultAssociates(t *testing.T) {
	op := &voiceOperation{}
	s := &voiceService{operation: op}
	op.fixtureApplication()
	op.fixtureApplication().ApplyToolResult(&ApplicationCall{Name: "start_mission_timer"}, object{
		"outcome": "executed", "data": object{"status": "started", "timer_id": "shared"},
	})
	s.onTimerExpired(timerExpired{operation: op, timerID: "shared", kind: "mission"})
	if len(op.pendingTimerSpeech) != 1 {
		t.Fatal("shared result did not associate completion")
	}
}
func TestSharedTimerEventRequiresSelectedPublishedCore(t *testing.T) {
	op := &voiceOperation{application: &integrationOperation{Timers: coremodule.MissionTimers[*ApplicationCall]{Reminders: map[string]string{"timer": ""}}}}
	relay := &attachedCoreRelay{payload: integrationRelayPayload,
		binding:   activityCoreBinding{logicalID: "core", enrollment: make(chan struct{})},
		state:     &coreRelayState{provider: "00000000000000000000000000000001", current: coreRelayPublication{id: 1}},
		available: true,
	}
	peer := &voiceAttachment{coreRelay: relay}
	s := &voiceService{operation: op}
	op.fixtureApplication()
	s.activities.selection = activitySelection{ID: legacyCoreActivity, Core: relay.binding}
	data := object{"type": coreRelayTimerElapsed, "provider_id": relay.state.provider, "publication_id": "00000000000000000000000000000001", "timer_id": "timer"}
	raw, err := json.Marshal(data)
	if err != nil {
		t.Fatal(err)
	}
	cmd, err := decodeActivityCommand(raw, data, coreRelayTimerElapsed, true)
	if err != nil {
		t.Fatal(err)
	}
	data["publication_id"] = "00000000000000000000000000000002"
	if err := deliverFixtureTimer(s, peer, cmd); err != nil {
		t.Fatal(err)
	}
	if len(op.pendingTimerSpeech) != 0 {
		t.Fatal("stale publisher delivered")
	}
	data["publication_id"] = "00000000000000000000000000000001"
	if err := deliverFixtureTimer(s, peer, cmd); err != nil {
		t.Fatal(err)
	}
	if len(op.pendingTimerSpeech) != 1 {
		t.Fatal("selected publisher failed")
	}
	if err := deliverFixtureTimer(s, peer, cmd); err != nil {
		t.Fatal(err)
	}
	if len(op.pendingTimerSpeech) != 1 {
		t.Fatal("duplicate delivered")
	}
}
func TestMissionTimerSnapshotRecoversMissedCompletion(t *testing.T) {
	mission := "mission"
	current := &coreContext{
		Observation:             "observation",
		Binding:                 coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1},
		MissionTimerCompletions: []string{"timer"},
	}
	current.Lifecycle.Status = "active"
	op := &voiceOperation{application: &integrationOperation{Timers: coremodule.MissionTimers[*ApplicationCall]{Reminders: map[string]string{"timer": ""}}}}
	s := &voiceService{operation: op}
	op.fixtureApplication()
	s.updateDCSContext(op, current)
	s.updateDCSContext(op, current)
	if len(op.pendingTimerSpeech) != 1 {
		t.Fatalf("snapshot replay delivered %d completions", len(op.pendingTimerSpeech))
	}
}

func TestMissionTimerRemindersStayWithTheirIDs(t *testing.T) {
	op := &voiceOperation{}
	op.fixtureApplication().Timers.PendingStarts = map[*ApplicationCall]bool{&ApplicationCall{Name: "start_mission_timer"}: true}
	s := &voiceService{operation: op}
	op.fixtureApplication()
	// A timer may expire before its start response arrives.
	s.onTimerExpired(timerExpired{operation: op, timerID: "one", kind: "mission"})
	op.fixtureApplication().ApplyToolResult(&ApplicationCall{Name: "start_mission_timer", Arguments: `{"duration_seconds":1,"reminder":"check fuel"}`}, object{
		"outcome": "executed", "timer_id": "one",
	})
	op.fixtureApplication().ApplyToolResult(&ApplicationCall{Name: "start_mission_timer", Arguments: `{"duration_seconds":5,"reminder":"contact tower"}`}, object{
		"outcome": "executed", "data": object{"timer_id": "two"},
	})
	s.onTimerExpired(timerExpired{operation: op, timerID: "two", kind: "mission"})
	if len(op.pendingTimerSpeech) != 2 || op.pendingTimerSpeech[0].reminder != "check fuel" || op.pendingTimerSpeech[1].reminder != "contact tower" {
		t.Fatalf("wrong reminder association: %+v", op.pendingTimerSpeech)
	}
	s.generation = nil
	op.provider = &realtimeProvider{}
	op.writes = make(chan providerAction, 2)
	s.current = &voiceAttachment{attachment: &attachment{ready: true}}
	for _, expected := range []string{"Your mission timer is complete. check fuel", "Your mission timer is complete. contact tower"} {
		s.advanceTimerSpeech()
		action := <-op.writes
		if !action.announcement || action.instructions != interaction.AnnouncementInstructions(expected) {
			t.Fatalf("got speech %q, want %q", action.instructions, expected)
		}
		s.generation = nil
	}
}
func TestMissionTimerRecoveryAcrossStreamDisconnect(t *testing.T) {
	for _, mode := range []string{"manual", "supervised"} {
		t.Run(mode, func(t *testing.T) {
			var disconnected atomic.Bool
			reconnect := make(chan struct{}, 1)
			core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				snapshot := object{"observation_id": "one", "binding": object{
					"core_instance_id": "core", "mission_id": "one", "generation": 1, "player_revision": 1,
				}, "lifecycle": object{"status": "active"}}
				if disconnected.Load() {
					snapshot["mission_timer_completions"] = []string{"timer"}
				}
				switch r.URL.Path {
				case "/v1/context/snapshot":
					_ = json.NewEncoder(w).Encode(snapshot)
				case "/v1/stream":
					w.Header().Set("Content-Type", "text/event-stream")
					writeTestContextEvent(w, snapshot, 1)
					if !disconnected.Swap(true) {
						reconnect <- struct{}{}
						return
					}
					<-r.Context().Done()
				}
			}))
			defer core.Close()
			ctx, cancel := context.WithTimeout(t.Context(), 3*time.Second)
			defer cancel()
			control := "ws" + strings.TrimPrefix(core.URL, "http")
			var route *DCSRoute
			var err error
			if mode == "manual" {
				route, err = NewDCSRoute(control, core.URL, fixtureToken)
			} else {
				route, err = NewSupervisedDCSRoute(control, core.URL)
				if err == nil {
					route.client.Transport = core.Client().Transport
					route.streamClient.Transport = core.Client().Transport
				}
				ctx = context.WithValue(ctx, coreAttachmentContextKey{}, &integrationDCSConn{ctx: ctx, token: fixtureToken})
			}
			if err != nil {
				t.Fatal(err)
			}
			op := &voiceOperation{application: &integrationOperation{Timers: coremodule.MissionTimers[*ApplicationCall]{Reminders: map[string]string{"timer": ""}}}}
			s := &voiceService{operation: op}
			op.fixtureApplication()
			route.reconnect = reconnect
			found := make(chan int, 1)
			initial := make(chan struct{})
			go watchCoreContext(ctx, route, initial, func(snapshot *coreContext) bool {
				s.updateDCSContext(op, snapshot)
				if len(op.pendingTimerSpeech) != 0 {
					found <- len(op.pendingTimerSpeech)
					return false
				}
				return true
			})
			select {
			case count := <-found:
				if count != 1 {
					t.Fatalf("completion count %d", count)
				}
			case <-ctx.Done():
				t.Fatal("completion not recovered after stream disconnect")
			}
		})
	}
}

func TestInterruptedTimerStartsSettleOutOfOrder(t *testing.T) {
	first := &ApplicationCall{Name: "start_mission_timer"}
	second := &ApplicationCall{Name: "start_mission_timer"}
	op := &voiceOperation{application: &integrationOperation{Timers: coremodule.MissionTimers[*ApplicationCall]{PendingStarts: map[*ApplicationCall]bool{first: true, second: true}}}}
	s := &voiceService{operation: op}
	op.fixtureApplication()
	for _, id := range []string{"first", "second", "unrelated"} {
		s.onTimerExpired(timerExpired{operation: op, timerID: id, kind: "mission"})
	}
	for _, entry := range []struct {
		call *ApplicationCall
		id   string
	}{{second, "second"}, {first, "first"}} {
		common := &calls.Call{Name: entry.call.Name}
		retired := &generation{applicationCall: entry.call, retired: true, dcs: &dcsTurn{}, tools: retiredTools(common)}
		s.onDCSToolResult(dcsToolResult{operation: op, generation: retired, call: common, result: object{"outcome": "executed", "timer_id": entry.id}})
		s.onTimerExpired(timerExpired{operation: op, timerID: entry.id, kind: "mission"})
	}
	if len(op.pendingTimerSpeech) != 2 || op.pendingTimerSpeech[0].timerID != "second" || op.pendingTimerSpeech[1].timerID != "first" || len(op.fixtureApplication().Timers.EarlyCompletions) != 0 || len(op.fixtureApplication().Timers.PendingStarts) != 0 {
		t.Fatalf("unexpected timer settlement: speech %v, early %v, pending %v", op.pendingTimerSpeech, op.fixtureApplication().Timers.EarlyCompletions, op.fixtureApplication().Timers.PendingStarts)
	}
}

func deliverFixtureTimer(s *voiceService, p *voiceAttachment, c command) error {
	relay := p.coreRelay
	if relay.available && relay.state.current.id == relayPublicationID(c.data["publication_id"]) && relay.state.provider == c.data["provider_id"] && s.activities.selection.Core == relay.binding {
		s.onTimerExpired(timerExpired{operation: s.operation, timerID: c.data["timer_id"].(string), kind: "mission"})
	}
	return nil
}
