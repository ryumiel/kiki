package voice

import (
	"encoding/json"
	"math"
	"net"
	"os"
	"reflect"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/worldmodel"
)

func clockFixture(t *testing.T) (object, object) {
	t.Helper()
	fixtures := sharedWireCases(t)
	return fixtures["clock_query_definition"], fixtures["clock_query_snapshot"]
}

func sharedWireCases(t *testing.T) map[string]object {
	t.Helper()
	raw, err := os.ReadFile("../../../contracts/fixtures/rio-shared-conversation-v1.json")
	if err != nil {
		t.Fatal(err)
	}
	var examples struct {
		Cases []struct {
			ID      string
			Message object
		} `json:"wire_cases"`
	}
	if err = json.Unmarshal(raw, &examples); err != nil {
		t.Fatal(err)
	}
	out := make(map[string]object)
	for _, c := range examples.Cases {
		out[c.ID] = c.Message
	}
	return out
}

type clockGrantListener struct {
	net.Listener
	retired    *atomic.Bool
	attachment bool
}

func (l clockGrantListener) Accept() (net.Conn, error) {
	c, err := l.Listener.Accept()
	if err != nil {
		return nil, err
	}
	return clockGrantConn{c.(capabilityFixtureConn), l.retired, l.attachment}, nil
}

type clockGrantConn struct {
	capabilityFixtureConn
	retired    *atomic.Bool
	attachment bool
}

func (c clockGrantConn) PairingRevoked() bool         { return c.attachment && c.retired.Load() }
func (c clockGrantConn) ClaimPairingAttachment() bool { return true }
func (c clockGrantConn) PairingAttachmentRetired()    {}

// The Core grant is separate from pilot enrollment. Hold back its notification
// so the test cannot pass merely because the voice loop has detached the peer.
func (c clockGrantConn) ClaimCoreRelay() (string, string, <-chan struct{}, func(func() bool) bool, func()) {
	return fixtureCoreRef, "Isolated Core", nil, func(begin func() bool) bool {
		return (c.attachment || !c.retired.Load()) && begin()
	}, nil
}

func TestMappedClockSupervised(t *testing.T) {
	for _, stage := range []string{"mapped_local_supervised", "mapped_gap_supervised"} {
		t.Run(stage, func(t *testing.T) { testSelectedActivityTool(t, "current_mission_clock", stage) })
	}
}
func TestMappedClockAttachmentAtWrite(t *testing.T) {
	testSelectedActivityTool(t, "current_mission_clock", "mapped_local_detach")
}

func TestMappedClockGrantAtWrite(t *testing.T) {
	testSelectedActivityTool(t, "current_mission_clock", "mapped_local_revoke")
}

func TestMappedClockNativeCases(t *testing.T) {
	binary := os.Getenv("KIKI_TEST_CORE_REPLAY_BINARY")
	if binary == "" {
		t.Skip("set KIKI_TEST_CORE_REPLAY_BINARY to runtime tests")
	}
	core := openRustReplay(t, binary, "protected_rio_transport::verified_core_relay::tests::replay_integration_condition_alert")
	core.send(object{"world": true, "query_cases": true, "conversation_id": "clock"})
	for i := 0; i < 10; i++ {
		sample := core.read("clock_case")
		sample["peer"] = core
		if sample["direct"] == nil || sample["proof"] == nil {
			t.Fatal(sample)
		}
		if i >= 8 {
			zone := []string{"local", "zulu"}[i-8]
			if sample["direct"].(object)["data"].(object)[zone] != "00:00:00" {
				t.Fatal(sample)
			}
			for _, stage := range []string{"mapped_local_midnight", "mapped_uncertain_midnight"} {
				t.Run(zone+"_"+stage, func(t *testing.T) { testClockActivity(t, "current_mission_clock", sample, stage) })
			}
			continue
		}
		for _, stage := range []string{"mapped_local_native", "mapped_gap_native"} {
			t.Run(stage, func(t *testing.T) { testClockActivity(t, "current_mission_clock", sample, stage) })
		}
	}
}

func TestMappedClockProviders(t *testing.T) {
	for _, stage := range []string{"mapped_baseline", "mapped_local", "mapped_gap", "mapped_unmapped", "mapped_baseline_grok", "mapped_local_grok", "mapped_gap_grok"} {
		t.Run(stage, func(t *testing.T) { testSelectedActivityTool(t, "current_mission_clock", stage) })
	}
}

func checkClockTools(t *testing.T, publish, response, snapshot object, withSnapshot, local bool) {
	t.Helper()
	tools := response["tools"].([]any)
	names := map[any]object{}
	for _, raw := range tools {
		tool := raw.(object)
		names[tool["name"]] = tool
	}
	if len(names) != len(tools) {
		t.Fatal("duplicate tool")
	}
	for _, raw := range publish["capabilities"].([]any) {
		tool := raw.(object)["tool"].(object)
		if !reflect.DeepEqual(names[tool["name"]]["parameters"], tool["parameters"]) {
			t.Fatal(tool["name"])
		}
	}
	model, _ := json.Marshal([]any{response["instructions"], tools})
	for _, private := range []string{clockPrefix, "clock-v1", "mission.elapsed_s", "mission_clock"} {
		if strings.Contains(string(model), private) {
			t.Fatal(private)
		}
	}
	var frame []byte
	if withSnapshot {
		frame, _ = json.Marshal(snapshot)
	}
	t.Logf("model instructions and tools %d bytes, %d tools, snapshot %d bytes, local %v", len(model), len(tools), len(frame), local)
}

func TestMappedClockExamples(t *testing.T) {
	raw, err := os.ReadFile("../../../test-data/core-query-clock.json")
	if err != nil {
		t.Fatal(err)
	}
	var examples []struct{ Result object }
	if err = json.Unmarshal(raw, &examples); err != nil || len(examples) != 8 {
		t.Fatal(err)
	}
	for _, example := range examples {
		d, r, m := queryRelay(t, example.Result, nil)
		got := r.localClock(d, m.Observed, m, 1)
		if !reflect.DeepEqual(got["data"], example.Result) {
			t.Fatalf("%v want %v", got, example.Result)
		}
		proof, ok := decodeRelayProof(got["observation"])
		if !ok || !proof.matches(*r.admission(), r.validity) {
			t.Fatal(got)
		}
		r.validity["mission_clock"] = "changed"
		if r.localClock(d, m.Observed, m, 1) != nil {
			t.Fatal("superseded proof")
		}
	}
}

func queryRelay(t *testing.T, result object, rate any) (object, *attachedCoreRelay, *worldmodel.ClockMapping) {
	t.Helper()
	reg, snap := clockFixture(t)
	def := worldmodel.Normalize(reg["world_model"])
	if def == nil || !validClockRegistration(def, reg) {
		t.Fatal("registration")
	}
	state := newCoreRelayState("provider", nil)
	state.publish("instance", 0)
	scope := worldmodel.Scope{Provider: "provider", Instance: "instance", Activity: "dcs", Revision: "revision", Context: "scope", Publication: state.current.id}
	r := &attachedCoreRelay{world: worldmodel.New(scope, def), scope: "scope", available: true, state: state, validity: map[string]string{"mission_clock": "clock-v1"}}
	r.definition.revision = "revision"
	data := result["data"].(object)
	cover := ""
	for _, spec := range clockFields[:5] {
		if data[spec.key] != nil {
			cover += "+"
		} else {
			cover += "-"
		}
	}
	if result["status"] == "stale" {
		cover = "xxxxx"
	}
	for _, raw := range snap["rows"].([]any) {
		row := raw.([]any)
		name := strings.TrimPrefix(row[0].(string), clockPrefix)
		row[2] = data[name]
		switch name {
		case "coverage":
			row[2] = cover
		case "elapsed":
			if row[2] != nil {
				row[2] = []any{row[2], rate}
			}
		case "phase":
			if data["local"] != nil {
				row[2] = 0.0
			}
		}
	}
	if r.world.Apply(snap) {
		t.Fatal("snapshot")
	}
	return reg["capabilities"].([]any)[0].(object), r, &worldmodel.ClockMapping{Scope: scope, Observed: time.Unix(100, 0)}
}

func TestMappedClockFreshness(t *testing.T) {
	for _, rate := range []any{nil, 0.0, 1.0} {
		d, r, m := queryRelay(t, object{"data": object{"elapsed": 10.0}}, rate)
		if r.localClock(d, m.Observed, nil, 1) != nil {
			t.Errorf("missing mapping trusted for rate %v", rate)
		}
		if r.localClock(d, m.Observed, m, 1) == nil {
			t.Errorf("fresh sample rejected for rate %v", rate)
		}
		if r.localClock(d, m.Observed.Add(2*time.Second+time.Nanosecond), m, 1) != nil {
			t.Errorf("silent connection renewed %v", rate)
		}
		m.Uncertainty = 1 * time.Millisecond
		if r.localClock(d, m.Observed.Add(2*time.Second), m, 1) != nil {
			t.Errorf("ignored age uncertainty for %v", rate)
		}
	}
}

func TestMappedClockProjection(t *testing.T) {
	result := object{"data": object{"elapsed": 3600.0, "local": "00:30:00", "local_date": "2025-01-01", "zulu": "21:30:00", "zulu_date": "2024-12-31"}}
	d, r, m := queryRelay(t, result, 2.0)
	// At real second two a fresh capture renews the source, not the old token.
	if r.localClock(d, m.Observed.Add(3*time.Second), m, 1) != nil {
		t.Fatal("old anchor survived without fresh evidence")
	}
	d, r, m = queryRelay(t, object{"data": object{"elapsed": 3604.0, "local": "00:30:04", "local_date": "2025-01-01", "zulu": "21:30:04", "zulu_date": "2024-12-31"}}, 2.0)
	m.Observed = m.Observed.Add(2 * time.Second)
	read := func(delay time.Duration, budget float64) object {
		m.Uncertainty = delay
		return r.localClock(d, m.Observed.Add(time.Second), m, budget)
	}
	if r.localClock(d, time.Now(), nil, 1) != nil {
		t.Fatal("unmapped projection")
	}
	got := read(500*time.Millisecond, 1)
	want := object{"elapsed": 3606.0, "local": "00:30:06", "local_date": "2025-01-01", "zulu": "21:30:06", "zulu_date": "2024-12-31"}
	if got == nil || !reflect.DeepEqual(got["data"].(object)["data"], want) {
		t.Fatal(got)
	}
	if read(500*time.Millisecond+1, 1) != nil || read(500*time.Millisecond, 0.99) != nil || read(500*time.Millisecond, 1.01) == nil {
		t.Fatal("inclusive bound")
	}
	for _, zone := range []string{"local", "zulu"} {
		data := result["data"].(object)
		data[zone] = "23:59:59"
		data[zone+"_date"] = "2024-12-31"
		d, r, m = queryRelay(t, result, 1.0)
		at := m.Observed.Add(time.Second)
		got = r.localClock(d, at, m, 1)
		if got == nil || got["data"].(object)["data"].(object)[zone+"_date"] != "2025-01-01" {
			t.Fatal(got)
		}
		m.Uncertainty = time.Millisecond
		if r.localClock(d, at, m, 1) != nil {
			t.Fatal("ambiguous midnight")
		}
		delete(data, zone+"_date")
		d, r, m = queryRelay(t, result, 1.0)
		m.Uncertainty = time.Millisecond
		if r.localClock(d, at, m, 1) == nil {
			t.Fatal("source omitted date")
		}
	}
}

func TestMappedClockDelayedPause(t *testing.T) {
	for _, c := range []struct {
		rate     float64
		delay    time.Duration
		residual float64
	}{{4, 100 * time.Millisecond, 0.4}, {8, 200 * time.Millisecond, 1.6}} {
		d, r, m := queryRelay(t, object{"data": object{"elapsed": 3600.8}}, c.rate)
		at := m.Observed.Add(c.delay)
		got := r.localClock(d, at, m, 1)
		if got == nil {
			t.Fatal("unknown pause")
		}
		estimate := got["data"].(object)["data"].(object)["elapsed"].(float64)
		if math.Abs(estimate-3600.8-c.residual) > 1e-9 {
			t.Fatal(estimate)
		}
		m.Uncertainty = c.delay
		if (r.localClock(d, at, m, 1) != nil) != (c.residual <= 1) {
			t.Fatal("known lag", c)
		}
	}
}

func TestMappedClockDispatch(t *testing.T) {
	for _, mode := range []string{"local", "revoked", "replaced", "invalid", "gap", "withdraw-queued", "resync", "uncertain", "changed-proof", "silent", "unmapped", "after-action", "expired", "unavailable", "projection"} {
		t.Run(mode, func(t *testing.T) {
			var rate any
			result := object{"data": object{"elapsed": 2.0}, "status": "partial"}
			if mode == "expired" || mode == "unavailable" {
				result = object{"data": object{}, "status": "unavailable"}
				if mode == "expired" {
					result["status"] = "stale"
				}
			}
			if mode == "silent" {
				rate = 0.0
			}
			if mode == "uncertain" || mode == "projection" {
				rate = 2.0
			}
			d, r, m := queryRelay(t, result, rate)
			r.capabilities = []object{d}
			r.calls = make(map[coreRelayCallRef]relayCompletion)
			enrolled := make(chan struct{})
			r.binding = activityCoreBinding{logicalID: fixtureCoreRef, enrollment: enrolled}
			p := &voiceAttachment{attachment: &attachment{shared: true}, coreRelay: r, out: make(chan deliveryItem, 2), capabilityEnrollment: capabilityEnrollment{device: [16]byte{1}, revoked: enrolled}}
			p.hello = true
			s := &voiceService{ctx: t.Context(), peers: map[*voiceAttachment]struct{}{p: {}}}
			s.shared.Open()
			s.activities.selection = activitySelection{ID: "dcs", Core: r.binding}
			args := object{}
			id := r.state.current.id
			wantCalls, wantLocal := 0, 1
			switch mode {
			case "revoked":
				close(enrolled)
				wantLocal = 0
			case "replaced":
				r.state.publish("instance", id)
				wantLocal = 0
			case "invalid":
				args["unexpected"] = true
				wantLocal = 0
			case "gap", "withdraw-queued":
				r.world = nil
				wantCalls, wantLocal = 1, 0
			case "resync":
				r.world.Apply(object{"type": worldDelta, "base": float64(1), "version": float64(12)})
				wantCalls, wantLocal = 1, 0
			case "changed-proof":
				r.validity["mission_clock"] = "new"
				wantCalls, wantLocal = 1, 0
			case "silent":
				m.Observed = time.Now().Add(-3 * time.Second)
				r.clockMapping = func() (time.Time, *worldmodel.ClockMapping) { return time.Now(), m }
				wantCalls, wantLocal = 1, 0
			case "unmapped":
				wantCalls, wantLocal = 1, 0
			case "local":
				m.Observed = time.Now()
				r.clockMapping = func() (time.Time, *worldmodel.ClockMapping) { return time.Now(), m }
			case "after-action":
				s.generation = &generation{publishedActionSettled: true}
				wantCalls, wantLocal = 1, 0
			case "uncertain":
				wantCalls, wantLocal = 1, 0
			case "projection":
				m.Observed = time.Now().Add(-time.Second)
				r.clockMapping = func() (time.Time, *worldmodel.ClockMapping) { return time.Now(), m }
			}
			completions := 0
			accepted := s.invokeSelectedCore(r, id, clockQuery, args, true, func(status string, output object) {
				completions++
				if status != "executed" || mode != "projection" && !reflect.DeepEqual(output["data"], result) {
					t.Fatal(status, output)
				}
			})
			for _, call := range r.calls {
				call.timer.Stop()
			}
			if accepted != (wantCalls+wantLocal == 1) || len(p.out) != wantCalls || completions != wantLocal || len(r.state.pending) != wantCalls {
				t.Fatal(accepted, len(p.out), completions)
			}
			if wantCalls == 1 {
				delivery := (<-p.out).coreRelay
				frame := delivery.frame
				if mode == "withdraw-queued" {
					retired := 0
					r.state.record = func(settlement coreRelaySettlement) {
						retired++
						if settlement.unknown || settlement.ref != delivery.call.ref {
							t.Fatal(settlement)
						}
					}
					if r.state.withdraw("provider", id) != coreRelayAccepted || delivery.beginWrite() || r.state.acceptResult(delivery.call.ref) || retired != 1 || completions != 0 {
						t.Fatal("retired read escaped its queue")
					}
				}
				if frame["capability_id"] != clockQuery || frame["provider_id"] != "provider" {
					t.Fatal(frame)
				}
			}
		})
	}
}

func TestMappedClockRejectsIncompatibleDeclarations(t *testing.T) {
	for _, change := range []string{"type", "unit", "source", "action", "purpose", "target", "field"} {
		t.Run(change, func(t *testing.T) {
			reg, _ := clockFixture(t)
			d := reg["capabilities"].([]any)[0].(object)
			def := worldmodel.Normalize(reg["world_model"])
			key := clockPrefix + "elapsed"
			field := def.Fields[key]
			switch change {
			case "type":
				field.Kind = "number"
			case "unit":
				field.Unit = "ms"
			case "source":
				field.Source = "other"
			case "action":
				d["readOnly"] = false
			case "purpose":
				d["purpose"] = "flight_status"
			case "target":
				field.Targeted = true
			case "field":
				delete(def.Fields, clockPrefix+"zulu")
			}
			def.Fields[key] = field
			if validClockRegistration(def, reg) {
				t.Fatal("invalid mapping")
			}
		})
	}
}

func TestMappedClockNeverJoinsDifferentSamples(t *testing.T) {
	d, r, m := queryRelay(t, object{"data": object{"elapsed": 2.0}}, nil)
	first := r.localClock(d, m.Observed, m, 1)
	proof, _ := decodeRelayProof(first["observation"])
	if r.world.Apply(object{"type": worldDelta, "base": 10.0, "version": 11.0, "deleted": []any{}, "rows": []any{[]any{clockPrefix + "elapsed", nil, []any{3.0, nil}, 0.0, "clock-v1", false}}}) {
		t.Fatal("unexpected resync")
	}
	if r.localClock(d, m.Observed, m, 1) != nil {
		t.Fatal("combined different cuts")
	}
	if !proof.matches(*r.admission(), r.validity) || first["data"].(object)["data"].(object)["elapsed"] != 2.0 {
		t.Fatal("numeric change replaced one-shot answer")
	}
}
