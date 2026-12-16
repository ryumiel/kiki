package voice

import (
	"context"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/worldmodel"
)

type timerFixture struct {
	s          *voiceService
	g          *generation
	r          *attachedCoreRelay
	now        time.Time
	anchor     time.Time
	errorBound time.Duration
}

func timerSetup(t *testing.T) *timerFixture {
	t.Helper()
	s, p, r := conditionFixture(t)
	g := conditionTurn(t, s, p)
	s.generation = g
	r.rioTimers = true
	r.noticeScope = relayNoticeScope{id: "n", operation: s.operation, publication: r.state.current.id}
	f := &timerFixture{s: s, g: g, r: r, now: time.Unix(1000, 0)}
	r.clockMapping = func() (time.Time, *worldmodel.ClockMapping) {
		v, _ := r.world.Read(0)
		return f.now, &worldmodel.ClockMapping{Scope: v.Scope, AtMS: 1, Observed: f.anchor, Uncertainty: f.errorBound}
	}
	t.Cleanup(s.operation.clearMissionTimers)
	return f
}

func (f *timerFixture) sample(t *testing.T, elapsed float64, rate any) {
	t.Helper()
	f.sampleInstance(t, "core", "1", elapsed, rate)
}

func (f *timerFixture) sampleInstance(t *testing.T, instance, generation string, elapsed float64, rate any) {
	t.Helper()
	f.anchor = f.now
	d := worldmodel.Definition{Mission: "m", Generation: generation, Player: "pilot", Fields: map[string]worldmodel.Field{"mission.elapsed_s": {Kind: "clock", Unit: "s", Linear: true, Tolerance: 1}}}
	f.r.world = worldmodel.New(worldmodel.Scope{Instance: instance, Publication: f.r.state.current.id}, &d)
	var value any
	if elapsed >= 0 {
		value = []any{elapsed, rate}
	}
	if f.r.world.Apply(object{"type": worldSnapshot, "version": 1.0, "complete": true, "rows": []any{conditionRow("mission.elapsed_s", nil, value)}}) {
		t.Fatal("clock")
	}
	f.r.worldUpdates++
}

func (f *timerFixture) timers() *missionTimers {
	return f.s.operation.missionTimers[missionSource{f.r.binding, "core"}]
}

func (f *timerFixture) start() object {
	return f.s.commitMissionTimer(f.s.operation, f.g, startMissionTimer, object{"duration_seconds": 300.0, "reminder": "fuel"}, object{"timer_authorized": true}, "trace")
}
func (f *timerFixture) cancel(id any) object {
	return f.s.commitMissionTimer(f.s.operation, f.g, cancelMissionTimer, object{"timer_id": id}, object{"timer_authorized": true}, "trace")
}

func registeredTimer(t *testing.T) (*timerFixture, string) {
	t.Helper()
	f := timerSetup(t)
	f.sample(t, 1200, nil)
	result := f.start()
	if result["status"] != "started" {
		t.Fatal(result)
	}
	return f, result["timer_id"].(string)
}

func (f *timerFixture) check(t *testing.T, delay time.Duration, notices int) *missionWake {
	t.Helper()
	v, _ := f.r.world.Read(0)
	m := f.timers()
	var scheduled time.Duration
	m.evaluate(f.s.operation, v, f.r.clockMapping, func(w *missionWake, d time.Duration) {
		scheduled = d
		w.timer = time.NewTimer(time.Hour)
	})
	if scheduled < delay || scheduled-delay > time.Nanosecond || len(f.s.operation.pendingTimerSpeech) != notices {
		t.Fatalf("delay %v, queue %+v", scheduled, f.s.operation.pendingTimerSpeech)
	}
	return m.wake
}

func TestMissionTimerVirtualClock(t *testing.T) {
	f, _ := registeredTimer(t)
	op := f.s.operation
	f.sample(t, 1400, 2.0)
	stale := f.check(t, 50*time.Second, 0)
	f.now = f.now.Add(10 * time.Second)
	f.sample(t, 1420, 0.0)
	f.check(t, 0, 0)
	f.now = f.now.Add(30 * time.Second)
	f.sample(t, 1420, 4.0)
	current := f.check(t, 20*time.Second, 0)
	f.now = f.now.Add(10 * time.Second)
	op.acceptMissionWake(stale)
	if f.timers().wake != current {
		t.Fatal("stale wake replaced reservation")
	}
	f.now = f.now.Add(10 * time.Second)
	current.timer.Stop()
	op.acceptMissionWake(current)
	f.s.syncMissionTimers()
	f.check(t, 0, 1)
	f.check(t, 0, 1)
	if len(f.r.calls) != 0 {
		t.Fatal("expiry queried Core")
	}
}

func TestMissionTimerCorrectionAndBudget(t *testing.T) {
	f, _ := registeredTimer(t)
	f.sample(t, 1490, 1.0)
	f.check(t, 10*time.Second, 0)
	f.now = f.now.Add(5 * time.Second)
	f.sample(t, 1480, 1.0)
	f.check(t, 20*time.Second, 0)
	f.sample(t, 1499, 2.0)
	f.errorBound = 100 * time.Millisecond
	f.now = f.now.Add(time.Second)
	f.check(t, 0, 0)
	f.sample(t, 1499, nil)
	f.now = f.now.Add(time.Hour)
	f.check(t, 0, 0)
	f.sample(t, 1503, nil)
	f.check(t, 0, 1)
	f.sample(t, 1490, 1.0)
	f.check(t, 0, 1)
	f.sample(t, 1500, 1.0)
	f.check(t, 0, 1)
}

func TestMissionTimerUnavailableAndLatePermit(t *testing.T) {
	f := timerSetup(t)
	f.sample(t, -1, nil)
	if got := f.start(); got["status"] != "unavailable" || got["timer_id"] != nil {
		t.Fatal(got)
	}
	f.sample(t, 1500, nil)
	f.s.syncMissionTimers()
	f.g.retired = true
	if f.start() != nil || len(f.s.operation.missionTimers) != 0 {
		t.Fatal("late grant or automatic registration")
	}
	f.g.retired = false
	f.r.noticeScope.operation = &voiceOperation{}
	if f.start() != nil {
		t.Fatal("wrong operation")
	}
	f.r.noticeScope.operation = f.s.operation
	if f.s.commitMissionTimer(f.s.operation, f.g, startMissionTimer, object{"duration_seconds": 300.0}, object{"timer_id": "legacy", "outcome": "executed"}, "trace") != nil {
		t.Fatal("legacy timer receipt admitted")
	}
	f.g.activityPublication++
	if f.start() != nil {
		t.Fatal("old publication")
	}
}

func TestMissionTimerCancellationAndRecovery(t *testing.T) {
	for _, elapsed := range []float64{1499.9, 1500, 1530} {
		f, id := registeredTimer(t)
		op := f.s.operation
		f.sample(t, 1400, 1.0)
		old := f.check(t, 100*time.Second, 0)
		f.r.available = false
		f.s.syncMissionTimers()
		op.acceptMissionWake(old)
		f.r.available = true
		f.sample(t, -1, nil)
		f.s.syncMissionTimers()
		if f.timers().ready || len(op.pendingTimerSpeech) > 0 {
			t.Fatal("invalid clock resumed timer")
		}
		f.sample(t, elapsed, nil)
		f.s.syncMissionTimers()
		f.s.syncMissionTimers()
		if (len(op.pendingTimerSpeech) == 1) != (elapsed >= 1500) {
			t.Fatal(elapsed, op.pendingTimerSpeech)
		}
		other := &voiceOperation{}
		v, _ := f.r.world.Read(0)
		if other.applyMissionTimer(f.r, v, cancelMissionTimer, object{"timer_id": id}, "trace")["status"] != "not_found" {
			t.Fatal("cross-operation cancellation")
		}
		if got := f.cancel(id); got["status"] != "cancelled" {
			t.Fatal(got)
		}
		f.sample(t, 1600, nil)
		f.s.syncMissionTimers()
		if len(op.pendingTimerSpeech) != 0 || len(op.missionTimers) != 0 {
			t.Fatal("cancelled reminder survived")
		}
	}
}

func TestMissionTimerActivityGapAndRealTimer(t *testing.T) {
	f, id := registeredTimer(t)
	op := f.s.operation
	f.r.world = conditionStore(t, "seat", "1", true, conditionRow("warning", "A", false))
	watch := f.s.callCondition(f.g, setAlert, object{"kind": "warning"})
	if watch["result"] != "ok" {
		t.Fatal(watch)
	}
	conditionDelta(t, f.r.world, 1, nil, conditionRow("warning", "A", true))
	f.r.conditionDirty = true
	f.s.syncConditions()
	if len(op.pendingTimerSpeech) != 1 || op.pendingTimerSpeech[0].conditionID != watch["alert_id"] {
		t.Fatal("expected pending watch")
	}
	f.sample(t, 1400, 0.0)
	f.s.activities.selection = activitySelection{}
	f.s.syncConditions()
	f.s.syncMissionTimers()
	if op.watches != nil || len(op.pendingTimerSpeech) != 0 || f.timers().entries[id] == nil {
		t.Fatal("wrong scope retired")
	}
	f.sample(t, 1500, nil)
	f.s.syncMissionTimers()
	f.r.available = false
	f.s.syncMissionTimers()
	op.realTimers = map[string]*time.Timer{"real": time.NewTimer(time.Hour)}
	op.realTimers["real"].Stop()
	f.s.onTimerExpired(timerExpired{operation: op, timerID: "real", kind: "real"})
	if event, ok := op.nextTimerSpeech(); !ok || event.kind != "real" {
		t.Fatal(event)
	}
	f.r.available = true
	f.s.syncMissionTimers()
	if event, ok := op.nextTimerSpeech(); !ok || event.timerID != id {
		t.Fatal(event)
	}
	f.s.syncMissionTimers()
	if _, ok := op.nextTimerSpeech(); ok {
		t.Fatal("duplicate")
	}
}

func TestMissionTimerMixedPublisher(t *testing.T) {
	for _, enabled := range []bool{false, true} {
		f := timerSetup(t)
		f.sample(t, 1200, nil)
		r := f.r
		r.rioTimers = enabled
		r.moduleTools = map[string]relayModuleTool{startMissionTimer: {}, cancelMissionTimer: {}}
		for _, id := range []string{startMissionTimer, cancelMissionTimer, "save_flight_note"} {
			r.capabilities = append(r.capabilities, object{"id": id, "tool": object{"name": id}})
		}
		v, _ := r.world.Read(0)
		r.filterMissionTimers("dcs", &v.Definition)
		if len(r.capabilities) != map[bool]int{false: 1, true: 3}[enabled] {
			t.Fatal(r.capabilities)
		}
	}
}

func TestMissionTimerOperationRetirement(t *testing.T) {
	for _, pending := range []bool{false, true} {
		f, _ := registeredTimer(t)
		op := f.s.operation
		op.ctx, op.cancel = context.WithCancel(t.Context())
		if pending {
			f.sample(t, 1500, nil)
		} else {
			f.sample(t, 1400, 1.0)
		}
		f.s.syncMissionTimers()
		wake := f.timers().wake
		f.s.generation = nil
		f.s.end()
		if len(op.missionTimers) != 0 || len(op.pendingTimerSpeech) > 0 {
			t.Fatal("old operation retained state")
		}
		for _, service := range []*voiceService{f.s, {peers: f.s.peers}} {
			service.operation = &voiceOperation{ctx: t.Context()}
			if wake != nil {
				service.operation.acceptMissionWake(wake)
			}
			f.sample(t, 1600, nil)
			service.syncMissionTimers()
			if len(service.operation.missionTimers) != 0 || len(service.operation.pendingTimerSpeech) > 0 {
				t.Fatal("restored timers")
			}
		}
	}
}

func TestMissionTimerSimultaneousAndEarlyWake(t *testing.T) {
	f, first := registeredTimer(t)
	second := f.start()["timer_id"]
	if second == nil || second == first {
		t.Fatal(second)
	}
	f.sample(t, 1400, 2.0)
	f.check(t, 50*time.Second, 0)
	f.now = f.now.Add(49900 * time.Millisecond)
	w := f.check(t, 100*time.Millisecond, 0)
	f.sample(t, 1502, 4.0)
	f.check(t, 0, 2)
	op := f.s.operation
	op.acceptMissionWake(w)
	f.check(t, 0, 2)
	if got := f.cancel(first); got["status"] != "cancelled" {
		t.Fatal(got)
	}
	if e, ok := op.nextTimerSpeech(); !ok || e.timerID != second {
		t.Fatal(e)
	}
}

func TestMissionTimerQualifiedRenewal(t *testing.T) {
	f, _ := registeredTimer(t)
	f.sample(t, 1499, 1.0)
	f.r.clockMapping = nil
	f.r.validity = map[string]string{"mission_clock": "v1"}
	m := f.timers()
	m.relay = f.r
	v, _ := f.r.world.Read(0)
	key := worldmodel.Key{Field: clockPrefix + "elapsed"}
	v.Definition.Fields[key.Field] = worldmodel.Field{Kind: "clock", Linear: true, Unit: "s"}
	v.Rows[key] = worldmodel.Sample{Changed: 2, Proof: "old", AtMS: 2, Value: "[1500,1]"}
	m.evaluate(f.s.operation, v, nil, nil)
	if m.ready || len(f.s.operation.pendingTimerSpeech) > 0 {
		t.Fatal("retired clock proof")
	}
	v.Rows[key] = worldmodel.Sample{Changed: 3, Proof: "v1", AtMS: 3, Value: "[1500,1]"}
	m.evaluate(f.s.operation, v, nil, nil)
	if !m.ready || len(f.s.operation.pendingTimerSpeech) != 1 {
		t.Fatal("missed measured crossing at steady rate")
	}
}

func TestMissionTimerMissionOnlyMeasurement(t *testing.T) {
	f := timerSetup(t)
	f.sample(t, -1, nil)
	v, _ := f.r.world.Read(0)
	v.Definition.Player = ""
	key := worldmodel.Key{Field: clockPrefix + "elapsed"}
	v.Definition.Fields[key.Field] = worldmodel.Field{Kind: "clock", Linear: true, Unit: "s"}
	f.r.validity = map[string]string{"mission_clock": "current"}
	v.Rows[key] = worldmodel.Sample{Changed: 1, Proof: "current", AtMS: 1, Value: "[1200,null]"}
	if got := f.s.operation.applyMissionTimer(f.r, v, startMissionTimer, object{"duration_seconds": 300.0}, "trace"); got["status"] != "started" {
		t.Fatal(got)
	}
	v.Rows[key] = worldmodel.Sample{Changed: 2, Proof: "current", AtMS: 2, Value: "[1500,null]"}
	m := f.timers()
	m.relay = f.r
	m.evaluate(f.s.operation, v, nil, nil)
	if len(f.s.operation.pendingTimerSpeech) != 1 {
		t.Fatal("missed mission-only measurement")
	}
}

func TestMissionTimerRestartIsolation(t *testing.T) {
	f, old := registeredTimer(t)
	s, op := f.s, f.s.operation
	f.sample(t, 1500, nil)
	s.syncMissionTimers()
	f.sampleInstance(t, "new", "1", 1200, nil)
	s.syncMissionTimers()
	if _, ok := op.nextTimerSpeech(); ok {
		t.Fatal("unverified continuity")
	}
	fresh := f.start()
	if fresh["status"] != "started" {
		t.Fatal(fresh)
	}
	if f.cancel(old)["status"] == "cancelled" {
		t.Fatal("cross-instance cancellation")
	}
	f.sampleInstance(t, "new", "1", 1500, nil)
	s.syncMissionTimers()
	if e, ok := op.nextTimerSpeech(); !ok || e.timerID != fresh["timer_id"] {
		t.Fatal(e)
	}
	f.sample(t, 1530, nil)
	s.syncMissionTimers()
	if e, ok := op.nextTimerSpeech(); !ok || e.timerID != old {
		t.Fatal("original run did not resume", e)
	}
	s.syncMissionTimers()
	if _, ok := op.nextTimerSpeech(); ok {
		t.Fatal("duplicate")
	}
}

func TestMissionTimerMalformedArguments(t *testing.T) {
	for _, args := range []object{{"duration_seconds": 300.0, "reminder": false}, {"duration_seconds": 300.0, "reminder": nil}, {"duration_seconds": 300.0, "extra": true}, {"duration_seconds": 300.0, "reminder": strings.Repeat("a", 257)}} {
		f := timerSetup(t)
		f.sample(t, 1200, nil)
		if got := f.s.commitMissionTimer(f.s.operation, f.g, startMissionTimer, args, object{"timer_authorized": true}, "trace"); got != nil {
			t.Errorf("invalid start: %v", got)
		}
	}
	f, id := registeredTimer(t)
	for _, args := range []object{{"timer_id": ""}, {"timer_id": strings.Repeat("a", 129)}, {"timer_id": false}, {"timer_id": id, "extra": true}} {
		if got := f.s.commitMissionTimer(f.s.operation, f.g, cancelMissionTimer, args, object{"timer_authorized": true}, "trace"); got != nil {
			t.Errorf("invalid cancel: %v", got)
		}
	}
	if f.cancel(id)["status"] != "cancelled" {
		t.Fatal("malformed call changed state")
	}
}

func TestMissionTimerDispatchRetirement(t *testing.T) {
	for _, action := range []string{"recover", "started", "cancel", "replace", "end", "resync", "invalid-clock", "gap-after-claim"} {
		t.Run(action, func(t *testing.T) {
			f, id := registeredTimer(t)
			s, p, op := f.s, f.s.current, f.s.operation
			s.generation = nil
			s.fences = make(map[*deliveryEpoch]*voiceAttachment)
			p.ready = true
			p.epoch = &deliveryEpoch{}
			p.out = make(chan deliveryItem, 4)
			p.statusHeld = func() bool { return true }
			op.provider = &realtimeProvider{}
			op.writes = make(chan providerAction, 4)
			op.ctx, op.cancel = context.WithCancel(t.Context())
			defer op.cancel()
			f.sample(t, 1500, nil)
			s.syncMissionTimers()
			s.advanceTimerSpeech()
			if len(op.writes) != 1 {
				t.Fatal("missing initial selection")
			}
			first := <-op.writes
			gap := action == "resync" || action == "invalid-clock" || action == "gap-after-claim"
			if action == "resync" && !s.beginProviderWrite(first) {
				t.Fatal("expected writer admission before gap")
			}
			if (action == "started" || action == "gap-after-claim") && !first.dispatch.start() {
				t.Fatal("cannot start")
			}
			if gap {
				if action == "resync" {
					if !f.r.world.Apply(object{"type": worldDelta, "base": 2.0, "version": 3.0, "deleted": []any{}, "rows": []any{}}) {
						t.Fatal("expected resync")
					}
				} else {
					conditionDelta(t, f.r.world, 1, nil, conditionRow("mission.elapsed_s", nil, nil))
				}
				f.r.worldUpdates++
				s.syncMissionTimers()
				if action == "invalid-clock" && s.beginProviderWrite(first) {
					t.Fatal("writer admitted during clock gap")
				}
				s.advanceTimerSpeech()
				if len(op.writes) != 0 {
					t.Fatal("dispatched during gap")
				}
			} else {
				f.r.available = false
				s.retireCoreRelayReadSpeech(f.r, f.r.state.current.id)
			}
			if first.dispatch.start() {
				t.Fatal("old dispatch still eligible")
			}
			s.finishGeneration()
			s.syncMissionTimers()
			clear(s.fences)
			if action == "end" {
				op.provider = nil
				s.end()
				if len(op.pendingTimerSpeech) != 0 {
					t.Fatal("operation retained reminder")
				}
				return
			}
			f.r.available = true
			generation := "1"
			if action == "replace" {
				generation = "2"
			}
			if gap {
				if f.r.world.Apply(object{"type": worldSnapshot, "version": 4.0, "complete": true, "rows": []any{conditionRow("mission.elapsed_s", nil, []any{1530.0, nil})}}) {
					t.Fatal("recovery snapshot")
				}
				f.r.worldUpdates++
			} else {
				f.sampleInstance(t, "core", generation, 1530, nil)
			}
			s.syncMissionTimers()
			if action == "cancel" {
				v, _ := f.r.world.Read(0)
				if got := op.applyMissionTimer(f.r, v, cancelMissionTimer, object{"timer_id": id}, "trace"); got["status"] != "cancelled" {
					t.Fatal(got)
				}
			}
			s.advanceTimerSpeech()
			if action == "recover" || action == "resync" || action == "invalid-clock" {
				if len(op.writes) != 1 || !(<-op.writes).dispatch.start() {
					t.Fatal("lost unsent reminder")
				}
				s.finishGeneration()
			}
			f.sampleInstance(t, "core", generation, 1530, nil)
			s.syncMissionTimers()
			s.advanceTimerSpeech()
			if len(op.writes) != 0 {
				t.Fatal("unexpected replay")
			}
		})
	}
}
