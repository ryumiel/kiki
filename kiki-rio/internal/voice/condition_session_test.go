package voice

import (
	"fmt"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/worldmodel"
)

const setAlert = "set_condition_alert"
const cancelAlert = "cancel_condition_alert"

func conditionFixture(t *testing.T) (*voiceService, *voiceAttachment, *attachedCoreRelay) {
	t.Helper()
	lifetime := make(chan struct{})
	d := &worldmodel.Definition{Mission: "m", Generation: "1", Player: "seat", Fields: dcsConditionFields}
	r := &attachedCoreRelay{
		binding: activityCoreBinding{logicalID: "owner", enrollment: lifetime},
		state:   newCoreRelayState(newConversationID(), nil), available: true,
		definition:          activityDefinition{id: "dcs", revision: "one"},
		conditionDefinition: d, world: worldmodel.New(worldmodel.Scope{}, d),
	}
	r.state.publish("core", 0)
	p := &voiceAttachment{
		attachment: &attachment{hello: true, shared: true, activityFeatures: []string{coreActivityFeature, activityFeature, worldFeature, coreRelayNoticeFeature}},
		coreRelay:  r, capabilityEnrollment: capabilityEnrollment{device: [16]byte{1}, revoked: lifetime},
	}
	s := &voiceService{
		operation: &voiceOperation{ctx: t.Context(), state: conversation{id: "op"}},
		peers:     map[*voiceAttachment]struct{}{p: {}}, current: p,
	}
	s.config.mode = "general"
	s.activities.selection = activitySelection{ID: "dcs", Core: r.binding}
	s.syncConditions()
	return s, p, r
}

func conditionTurn(t *testing.T, s *voiceService, p *voiceAttachment) *generation {
	t.Helper()
	turn := s.publicationTurnForFlight(p, s.selectedFlightBinding())
	t.Cleanup(turn.cancelCtx)
	if !turn.interactionContext(true, false, false).AllowConditions {
		t.Fatal("missing condition offer")
	}
	g := &generation{origin: p, dcs: turn}
	s.bindActivityGeneration(g, p)
	return g
}

// Direct queue tests consume a notice immediately, without a writer.
func (op *voiceOperation) nextTimerSpeech() (timerExpired, bool) {
	return op.selectTimerSpeech(nil)
}

func wantAlerts(t *testing.T, s *voiceService, ids ...any) {
	t.Helper()
	s.syncConditions()
	c := s.operation.watches
	if c == nil {
		if len(s.operation.pendingTimerSpeech) != 0 {
			t.Fatal("retired queue", s.operation.pendingTimerSpeech)
		}
		if len(ids) > 0 {
			t.Fatal("no session")
		}
		return
	}
	for _, id := range ids {
		if n, ok := s.operation.nextTimerSpeech(); !ok || n.conditionID != id {
			t.Fatalf("expected %v, got %+v", id, n)
		}
	}
	if n, ok := s.operation.nextTimerSpeech(); ok {
		t.Fatalf("unexpected %+v", n)
	}
}

func TestSharedConditionAuthorityAndRecovery(t *testing.T) {
	s, p, r := conditionFixture(t)
	g := conditionTurn(t, s, p)
	set := object{"kind": "fuel", "threshold": 2.0}
	if got := s.callCondition(g, setAlert, set); got["result"] != "unavailable" {
		t.Fatal(got)
	}
	r.world = conditionStore(t, "seat", "1", true, conditionRow("warning", "A", false))
	wantAlerts(t, s)
	conditionDelta(t, r.world, 1, nil, conditionRow("fuel", nil, 5.0))
	r.conditionDirty = true
	cancel := s.callCondition(g, setAlert, set)["alert_id"]
	keep := s.callCondition(g, setAlert, set)["alert_id"]
	warning := s.callCondition(g, setAlert, object{"kind": "warning"})["alert_id"]
	if cancel == nil || keep == nil || warning == nil {
		t.Fatal("registration failed")
	}
	r.available = false
	s.syncConditions()
	r.available = true
	r.world = worldmodel.New(worldmodel.Scope{}, r.conditionDefinition)
	g = conditionTurn(t, s, p)
	set["alert_id"] = keep
	if got := s.callCondition(g, setAlert, set); got["result"] != "unavailable" {
		t.Fatal(got)
	}
	if got := s.callCondition(g, cancelAlert, object{"alert_id": cancel}); got["result"] != "ok" {
		t.Fatal(got)
	}
	r.world = conditionStore(t, "seat", "1", true, conditionRow("warning", "A", true))
	wantAlerts(t, s, keep)
	conditionDelta(t, r.world, 1, nil, conditionRow("warning", "A", false))
	r.conditionDirty = true
	s.syncConditions()
	conditionDelta(t, r.world, 2, nil, conditionRow("warning", "A", true))
	r.conditionDirty = true
	wantAlerts(t, s, warning)
	p.activityFeatures = []string{worldFeature, coreActivityFeature}
	for _, call := range []string{setAlert, cancelAlert} {
		if got := s.callCondition(g, call, object{"alert_id": warning, "kind": "warning"}); got["result"] != "unauthorized" {
			t.Fatal(got)
		}
	}
	denied := s.publicationTurnForFlight(p, s.selectedFlightBinding())
	defer denied.cancelCtx()
	if denied.catalog.allowConditions {
		t.Fatal("subscription authorized action")
	}
}

func TestSharedConditionMembership(t *testing.T) {
	const id = "route:A"
	name := conditionRow("destination.name", id, "A")
	eta := func(value any) any { return conditionRow("destination.eta", id, value) }
	for _, tc := range []string{"removed", "merged removal", "merged eta", "missing eta", "unconfirmed"} {
		t.Run(tc, func(t *testing.T) {
			s, p, r := conditionFixture(t)
			r.world = conditionStore(t, "seat", "1", true, name, eta(nil))
			got := s.callCondition(conditionTurn(t, s, p), setAlert, object{"kind": "eta", "threshold": 300.0, "destination_id": id})
			if got["result"] != "ok" {
				t.Fatal(got)
			}
			base := 1.0
			deleted := []any{[]any{"destination.name", id}, []any{"destination.eta", id}}
			var removed []any
			switch tc {
			case "removed":
				conditionDelta(t, r.world, 1, deleted)
				r.conditionDirty = true
				s.syncConditions()
				base++
			case "merged removal":
				removed = deleted
			case "unconfirmed":
				r.world = conditionStore(t, "seat", "1", nil)
				s.syncConditions()
			case "merged eta":
				conditionDelta(t, r.world, 1, nil, eta(6.0))
				r.conditionDirty = true
				s.syncConditions()
				base++
			}
			value := eta(4.0).([]any)
			value[5] = tc == "merged eta"
			conditionDelta(t, r.world, base, removed, name, value)
			r.conditionDirty = true
			if tc == "removed" || tc == "merged removal" {
				wantAlerts(t, s)
			} else {
				wantAlerts(t, s, got["alert_id"])
			}
		})
	}
}

func TestSharedConditionRetirement(t *testing.T) {
	for _, tc := range []string{"cancel", "replace", "seat", "mission", "activity", "restart", "restart before match"} {
		t.Run(tc, func(t *testing.T) {
			s, p, r := conditionFixture(t)
			r.world = conditionStore(t, "seat", "1", true)
			g := conditionTurn(t, s, p)
			if tc == "restart before match" {
				conditionDelta(t, r.world, 1, nil, conditionRow("fuel", nil, 5.0))
			}
			id := s.callCondition(g, setAlert, object{"kind": "fuel", "threshold": 2.0})["alert_id"]
			if id == nil {
				t.Fatal("missing watch")
			}
			switch tc {
			case "cancel":
				s.callCondition(g, cancelAlert, object{"alert_id": id})
			case "replace":
				if got := s.callCondition(g, setAlert, object{"alert_id": id, "kind": "warning"}); got["result"] != "ok" {
					t.Fatal(got)
				}
			case "seat":
				r.conditionDefinition.Player = "new"
			case "mission":
				r.conditionDefinition.Generation = "2"
			case "activity":
				s.activities.selection.Revision++
			default:
				s, p, r = conditionFixture(t)
				r.world = conditionStore(t, "seat", "1", true)
				p.send = func(object) error { return nil }
				s.syncCoreRelayNoticeScopes()
				stale := object{"scope_id": "old", "publication_id": "00000000000000000000000000000001",
					"provider_id": r.state.provider, "sequence": "1", "op": "queue", "notice_id": id, "text": "stale"}
				if err := s.acceptRelayNotice(p, stale); err != nil || len(s.operation.pendingTimerSpeech) != 0 {
					t.Fatal("late notice", err)
				}
			}
			wantAlerts(t, s)
			if got := s.operation.watches.invoke(cancelAlert, object{"alert_id": id}); (tc == "replace") != (got["result"] == "ok") {
				t.Fatal(got)
			}
		})
	}
}

func TestLegacyConditionPublicationRejectedAtomically(t *testing.T) {
	s, p, r := conditionFixture(t)
	original := r.marker()
	var reply object
	p.send = func(m object) error { reply = m; return nil }
	for _, name := range []string{setAlert, cancelAlert} {
		m := object{"request_id": 2, "activity_definition": object{"activity_id": "dcs"},
			"module_capabilities": []any{object{"capability": object{"id": "start_mission_timer"}}, object{"capability": object{"id": name}}}}
		if err := s.handleCoreRelay(p, command{kind: coreRelayPublish, data: m}); err != nil || reply["result"] != "invalid" || *original != *r.marker() || p.coreRelay != r {
			t.Fatal(reply, err)
		}
	}
}

func TestSharedConditionRequiresPlayer(t *testing.T) {
	s, p, r := conditionFixture(t)
	r.conditionDefinition.Player = "unavailable"
	r.world = conditionStore(t, "unavailable", "1", true)
	args := object{"kind": "warning"}
	if result := s.callCondition(conditionTurn(t, s, p), setAlert, args); result["result"] != "unavailable" {
		t.Fatal(result)
	}
	r.conditionDefinition.Player = "2"
	r.world = conditionStore(t, "2", "1", true)
	if result := s.callCondition(conditionTurn(t, s, p), setAlert, args); result["result"] != "ok" {
		t.Fatal(result)
	}
}

func TestSharedConditionMixedQueue(t *testing.T) {
	s, p, r := conditionFixture(t)
	op := s.operation
	var replies []object
	p.send = func(m object) error { replies = append(replies, m); return nil }
	s.shared.Open()
	s.syncCoreRelayNoticeScopes()
	r.world = conditionStore(t, "seat", "1", true)
	g := conditionTurn(t, s, p)
	set := func() string {
		result := s.callCondition(g, setAlert, object{"kind": "fuel", "threshold": 2.0})
		if result["result"] != "ok" {
			t.Fatal(result)
		}
		return result["alert_id"].(string)
	}
	send := func(i int, full bool) {
		t.Helper()
		before := len(replies)
		m := object{"scope_id": r.noticeScope.id, "provider_id": r.state.provider, "publication_id": fmt.Sprintf("%032x", r.state.current.id), "notice_id": fmt.Sprintf("%032x", i), "op": "queue", "sequence": fmt.Sprint(i), "text": "mission reminder"}
		if err := s.acceptRelayNotice(p, m); err != nil {
			t.Fatal(err)
		}
		if full && (len(replies) != before+1 || replies[before]["status"] != "full") || !full && len(replies) != before {
			t.Fatalf("notice %d expected full=%t, replies %v", i, full, replies[before:])
		}
	}
	op.pendingTimerSpeech = append(op.pendingTimerSpeech, timerExpired{kind: "real"})
	first := set()
	for i := 1; i <= 63; i++ {
		send(i, false)
	}
	send(64, true)
	held := set()
	if len(op.pendingTimerSpeech) != 65 {
		t.Fatal("real timer must not use a notice slot")
	}
	if e, ok := op.nextTimerSpeech(); !ok || e.kind != "real" {
		t.Fatal(e)
	}
	send(65, true)
	if e, ok := op.nextTimerSpeech(); !ok || e.conditionID != first || e.reminder == "" {
		t.Fatal("first condition overtaken", e)
	}
	send(66, true)
	for i := 1; i <= 63; i++ {
		e, ok := op.nextTimerSpeech()
		if !ok || e.relayNotice == nil || e.relayNotice.sequence != fmt.Sprint(i) || !s.selectRelayNotice(e.relayNotice, p) {
			t.Fatal(i, e)
		}
		if i == 1 {
			send(67, false)
		}
	}
	if e, ok := op.nextTimerSpeech(); !ok || e.conditionID != held {
		t.Fatal("held condition did not resume", e)
	}
	if e, ok := op.nextTimerSpeech(); !ok || e.relayNotice == nil || e.relayNotice.sequence != "67" {
		t.Fatal("retry missing", e)
	}
	if e, ok := op.nextTimerSpeech(); ok {
		t.Fatal("duplicate", e)
	}
}

func TestSharedConditionHeldBehindReminders(t *testing.T) {
	s, p, r := conditionFixture(t)
	r.world = conditionStore(t, "seat", "1", true)
	op := s.operation
	for i := 0; i < maxRelayNotices; i++ {
		op.pendingTimerSpeech = append(op.pendingTimerSpeech, timerExpired{relayNotice: &relayNotice{scope: "records", id: fmt.Sprint(i)}})
	}
	g := conditionTurn(t, s, p)
	set := object{"kind": "fuel", "threshold": 2.0}
	id := s.callCondition(g, setAlert, set)["alert_id"]
	if id == nil || len(op.pendingTimerSpeech) != maxRelayNotices {
		t.Fatal("missing held watch", id)
	}
	conditionDelta(t, r.world, 1, nil, conditionRow("fuel", nil, 5.0))
	r.conditionDirty = true
	s.syncConditions()
	if e, ok := op.nextTimerSpeech(); !ok || e.relayNotice == nil || len(op.pendingTimerSpeech) != maxRelayNotices {
		t.Fatal("no refill on selection", e)
	}
	scope := relayNoticeScope{id: "records", operation: op}
	scope.discard("")
	r.available = false
	s.syncConditions()
	op.pendingTimerSpeech = append(op.pendingTimerSpeech, timerExpired{kind: "real"})
	if e, ok := op.nextTimerSpeech(); !ok || e.kind != "real" {
		t.Fatal("suspended condition blocked timer", e)
	}
	r.available = true
	wantAlerts(t, s, id)
}

func TestSharedConditionWarningCoalescesAtMixedLimit(t *testing.T) {
	s, p, r := conditionFixture(t)
	op := s.operation
	r.world = conditionStore(t, "seat", "1", true, conditionRow("warning", "A", false), conditionRow("warning", "B", false))
	g := conditionTurn(t, s, p)
	id := s.callCondition(g, setAlert, object{"kind": "warning"})["alert_id"]
	if id == nil {
		t.Fatal("no warning watch")
	}
	conditionDelta(t, r.world, 1, nil, conditionRow("warning", "A", true))
	r.conditionDirty = true
	s.syncConditions()
	for i := 1; i < maxRelayNotices; i++ {
		op.pendingTimerSpeech = append(op.pendingTimerSpeech, timerExpired{relayNotice: &relayNotice{scope: "records"}})
	}
	conditionDelta(t, r.world, 2, nil, conditionRow("warning", "B", true))
	r.conditionDirty = true
	s.syncConditions()
	if len(op.pendingTimerSpeech) != maxRelayNotices {
		t.Fatal("warning repeated at capacity")
	}
	if e, ok := op.nextTimerSpeech(); !ok || e.conditionID != id || e.reminder != "Warning activated: B." {
		t.Fatal("missing latest warning", e)
	}
}
