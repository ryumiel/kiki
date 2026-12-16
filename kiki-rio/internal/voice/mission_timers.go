package voice

import (
	"encoding/json"
	"math"
	"slices"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/worldmodel"
)

const missionTimerFeature = "rio-mission-timers/1"
const startMissionTimer = "start_mission_timer"
const cancelMissionTimer = "cancel_mission_timer"

func isMissionTimer(id any) bool { return id == startMissionTimer || id == cancelMissionTimer }

// Older publishers use the same names for Core mutations. Never forward
// those descriptors, even when offered outside the scoped records module.
func (r *attachedCoreRelay) filterMissionTimers(activity string, d *worldmodel.Definition) {
	r.capabilities = slices.DeleteFunc(r.capabilities, func(c object) bool {
		tool, _ := c["tool"].(object)
		if !isMissionTimer(c["id"]) && !isMissionTimer(tool["name"]) {
			return false
		}
		id, _ := c["id"].(string)
		_, scoped := r.moduleTools[id]
		if r.rioTimers && scoped && activity == "dcs" && d != nil && d.Fields["mission.elapsed_s"].Kind == "clock" && id == tool["name"] {
			return false
		}
		delete(r.moduleTools, id)
		return true
	})
}

type missionEntry struct {
	deadline float64
	reminder string
	pending  bool
}

type missionWake struct{ timer *time.Timer }

// A replacement Core can accept new timers without proving continuity
// for a suspended run on the previous instance.
type missionSource struct {
	owner    activityCoreBinding
	instance string
}

type missionTimers struct {
	missionSource
	run                  worldmodel.View
	entries              map[string]*missionEntry
	relay                *attachedCoreRelay
	publication, updates uint64
	ready, dirty         bool
	wake                 *missionWake
}

func (op *voiceOperation) acceptMissionWake(w *missionWake) {
	for _, m := range op.missionTimers {
		if m.wake != w {
			continue
		}
		m.wake = nil
		m.dirty = true
	}
}

func (m *missionTimers) stop() {
	if m.wake != nil {
		m.wake.timer.Stop()
		m.wake = nil
	}
}

func (op *voiceOperation) clearMissionTimers() {
	for _, m := range op.missionTimers {
		op.dropMissionTimers(m)
	}
}

func (op *voiceOperation) dropMissionTimers(m *missionTimers) {
	m.stop()
	delete(op.missionTimers, m.missionSource)
	op.pendingTimerSpeech = slices.DeleteFunc(op.pendingTimerSpeech, func(e timerExpired) bool { return e.mission == m })
}

// A claimed write may have reached the provider. Only restore a
// reminder when cancellation won the dispatch claim.
func (op *voiceOperation) settleMissionSpeech(e *timerExpired, unsent bool) {
	if e == nil || op != e.operation {
		return
	}
	m := e.mission
	if op.missionTimers[m.missionSource] != m || m.entries[e.timerID] == nil {
		return
	}
	if unsent {
		op.pendingTimerSpeech = append(op.pendingTimerSpeech, *e)
	} else {
		delete(m.entries, e.timerID)
	}
}

// Use the newest qualified elapsed observation. The normal anchor may
// suppress corrections, while the query group renews on every capture.
func missionProgress(v worldmodel.View, read missionClockReader, proof string) (elapsed, rate float64, valid bool) {
	key := worldmodel.Key{Field: "mission.elapsed_s"}
	query := worldmodel.Key{Field: clockPrefix + "elapsed"}
	anchor := v.Rows[key]
	if q := v.Rows[query]; q.Changed != 0 && proof != "" {
		if q.Proof != proof || q.Value == "null" {
			return 0, 0, false
		}
		if anchor.Changed == 0 || anchor.Value == "null" || q.AtMS > anchor.AtMS {
			key = query
		}
	}
	var now time.Time
	var mapping *worldmodel.ClockMapping
	if read != nil {
		now, mapping = read()
	}
	p := v.ProjectClock(key, now, mapping, 1)
	if !p.HasMeasurement || p.Measured < 0 {
		return 0, 0, false
	}
	if !p.Usable {
		return p.Measured, 0, true
	}
	var pair [2]float64
	if json.Unmarshal([]byte(p.Sample.Value), &pair) != nil {
		return 0, 0, false
	}
	if pair[1] < 0 {
		return p.Measured, 0, true
	}
	return p.Estimate, pair[1], true
}

// The write gate authorizes a single request. Commit only while its
// original operation, turn, publication and notice scope are still live.
func (s *voiceService) commitMissionTimer(op *voiceOperation, g *generation, id any, args, permit object, trace string) object {
	r := g.activityCore
	current := s.selectedFlightBinding()
	if permit["timer_authorized"] != true || s.operation != op || op.ctx.Err() != nil ||
		s.generation != g || g.retired || s.current != g.origin || g.origin.epoch != g.epoch ||
		!g.origin.activityAccess() || !g.origin.capabilityEnrollment.active() || g.dcs.actionAuthorityRevoked() ||
		current == nil || current.owner != r || current.publication != g.activityPublication || g.activityRevision != s.activities.selection.Revision ||
		!r.rioTimers || !r.available || r.world == nil ||
		r.noticeScope.operation != op || r.noticeScope.id == "" ||
		r.noticeScope.publication != current.publication || r.noticeScope.activity != g.activityRevision {
		return nil
	}
	v, ok := r.world.Read(0)
	if !ok {
		return timerResult("unavailable", "", trace)
	}
	return op.applyMissionTimer(r, v, id, args, trace)
}

func timerResult(status, id, trace string) object {
	out := object{"status": status, "trace_id": trace, "executed": false, "outcome": "blocked"}
	if id != "" {
		out["timer_id"] = id
	}
	if status == "started" || status == "cancelled" {
		out["executed"] = true
		out["outcome"] = "executed"
	}
	return out
}

func validMissionTimerArguments(tool any, args object) bool {
	if tool == cancelMissionTimer {
		id, _ := args["timer_id"].(string)
		return len(args) == 1 && id != "" && len(id) <= 128
	}
	seconds, _ := args["duration_seconds"].(float64)
	if tool != startMissionTimer || seconds < 1 || seconds >= math.Exp2(64) || math.Trunc(seconds) != seconds {
		return false
	}
	if len(args) == 1 {
		return true
	}
	text, ok := args["reminder"].(string)
	return len(args) == 2 && ok && utf8.RuneCountInString(text) <= 256
}

func (op *voiceOperation) applyMissionTimer(r *attachedCoreRelay, v worldmodel.View, tool any, args object, trace string) object {
	if !validMissionTimerArguments(tool, args) {
		return nil
	}
	if _, known := v.SameMission(v); !known {
		return timerResult("unavailable", "", trace)
	}
	source := missionSource{r.binding, v.Scope.Instance}
	m := op.missionTimers[source]
	if m != nil {
		same, known := m.run.SameMission(v)
		if !known {
			return timerResult("unavailable", "", trace)
		}
		if !same {
			op.dropMissionTimers(m)
			m = nil
		}
	}
	if tool == cancelMissionTimer {
		id, _ := args["timer_id"].(string)
		if m == nil || m.entries[id] == nil {
			return timerResult("not_found", id, trace)
		}
		delete(m.entries, id)
		op.pendingTimerSpeech = slices.DeleteFunc(op.pendingTimerSpeech, func(e timerExpired) bool { return e.mission == m && e.timerID == id })
		m.dirty = true
		if len(m.entries) == 0 {
			op.dropMissionTimers(m)
		}
		return timerResult("cancelled", id, trace)
	}
	elapsed, _, valid := missionProgress(v, r.clockMapping, r.validity["mission_clock"])
	seconds, _ := args["duration_seconds"].(float64)
	text, _ := args["reminder"].(string)
	if !valid {
		return timerResult("unavailable", "", trace)
	}
	if m == nil {
		m = &missionTimers{
			missionSource: source,
			run: worldmodel.View{Scope: v.Scope, Definition: worldmodel.Definition{
				Mission: v.Definition.Mission, Generation: v.Definition.Generation,
			}},
			entries: make(map[string]*missionEntry),
		}
		if op.missionTimers == nil {
			op.missionTimers = make(map[missionSource]*missionTimers)
		}
		op.missionTimers[source] = m
	}
	id := newConversationID()
	m.entries[id] = &missionEntry{deadline: elapsed + seconds, reminder: strings.TrimSpace(text)}
	m.dirty = true
	return timerResult("started", id, trace)
}

// Activity selection owns watches. Mission reminders instead follow the
// authenticated publisher for the lifetime of this operation.
func (s *voiceService) syncMissionTimers() {
	op := s.operation
	if op == nil || op.missionTimers == nil {
		return
	}
	for _, m := range op.missionTimers {
		s.syncMissionSource(op, m)
	}
	// A resync or invalid clock can suspend speech without retiring the
	// publication. Compete with the writer even after it obtained admission.
	if g := s.generation; g != nil && g.missionSpeech != nil {
		m := g.missionSpeech.mission
		if (!m.ready || op.missionTimers[m.missionSource] != m) && g.createDispatch.cancel() {
			s.finishGeneration()
		}
	}
}

func (s *voiceService) syncMissionSource(op *voiceOperation, m *missionTimers) {
	if len(m.entries) == 0 {
		op.dropMissionTimers(m)
		return
	}
	for p := range s.peers {
		r := p.coreRelay
		if r == nil || r.binding != m.owner || !p.corePublicationReady() || !r.available || !r.rioTimers || r.world == nil {
			continue
		}
		if !m.dirty && m.relay == r && m.publication == r.state.current.id && m.updates == r.worldUpdates {
			return
		}
		v, ok := r.world.Read(0)
		if !ok {
			break
		}
		m.relay, m.publication, m.updates = r, r.state.current.id, r.worldUpdates
		m.dirty = false
		m.evaluate(op, v, r.clockMapping, func(w *missionWake, d time.Duration) {
			w.timer = time.AfterFunc(d, func() { s.post(op.ctx, w) })
		})
		return
	}
	m.stop()
	m.ready = false
	m.relay = nil
}

func (m *missionTimers) evaluate(op *voiceOperation, v worldmodel.View, read missionClockReader, schedule func(*missionWake, time.Duration)) {
	m.stop()
	m.ready = false
	same, known := m.run.SameMission(v)
	if !known {
		return
	}
	if !same {
		op.dropMissionTimers(m)
		return
	}
	var proof string
	if m.relay != nil {
		proof = m.relay.validity["mission_clock"]
	}
	elapsed, rate, ok := missionProgress(v, read, proof)
	if !ok {
		return
	}
	m.ready = true
	next := math.Inf(1)
	for id, e := range m.entries {
		if e.pending {
			continue
		}
		if elapsed < e.deadline {
			next = math.Min(next, e.deadline-elapsed)
			continue
		}
		e.pending = true
		text := "Your mission timer is complete."
		if e.reminder != "" {
			text += " " + e.reminder
		}
		op.pendingTimerSpeech = append(op.pendingTimerSpeech, timerExpired{operation: op, mission: m, timerID: id, reminder: text})
	}
	if rate > 0 && !math.IsInf(next, 1) {
		ns := math.Ceil(next / rate * float64(time.Second))
		if ns >= float64(math.MaxInt64) {
			return
		}
		m.wake = &missionWake{}
		schedule(m.wake, max(time.Nanosecond, time.Duration(ns)))
	}
}
