package voice

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"strings"
	"time"
)

// Context snapshots and events share the Core-owned observation. A gap or
// lost stream is an availability change; only a verified snapshot can prove
// a new mission identity.
type dcsContextUpdate struct {
	operation     *voiceOperation
	current       *coreContext
	onlyIfMissing bool
}

func (c coreContext) usable() bool {
	return c.Lifecycle.Status == "active" && c.Binding.matches(c.Binding)
}

func (a coreBinding) sameMission(b coreBinding) bool {
	if a.Instance != b.Instance || a.Sequence != b.Sequence {
		return false
	}
	if a.Mission == nil || b.Mission == nil {
		return a.Mission == nil && b.Mission == nil
	}
	return *a.Mission == *b.Mission
}

func validDCSContext(c coreContext) bool {
	return c.Binding.Instance != "" && c.Observation != "" && c.Lifecycle.Status != ""
}

func (d *DCSRoute) watchContext(ctx context.Context, initialized chan<- struct{}, emit func(*coreContext) bool, timer ...func(string, string) bool) {
	first := true
	for ctx.Err() == nil {
		initial, stop := context.WithTimeout(ctx, time.Second)
		snapshot, err := d.readContext(initial)
		stop()
		ok := true
		if err == nil && validDCSContext(snapshot) {
			ok = emit(&snapshot)
		}
		if first {
			close(initialized)
			first = false
		}
		if !ok || ctx.Err() != nil {
			break
		}
		d.contextEvents(ctx, emit, timer...)
		if ctx.Err() != nil || !emit(nil) {
			break
		}
		retry := time.NewTimer(100 * time.Millisecond)
		select {
		case <-retry.C:
		case <-ctx.Done():
			retry.Stop()
		}
	}
	if first {
		close(initialized)
	}
}

func (d *DCSRoute) contextEvents(ctx context.Context, emit func(*coreContext) bool, timer ...func(string, string) bool) {
	credential, err := d.readCredential(ctx)
	if err != nil {
		return
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, d.state+"/v1/stream?subscribe=context", nil)
	if err != nil {
		return
	}
	req.Header.Set("Authorization", "Bearer "+credential)
	req.Header.Set("Accept", "text/event-stream")
	response, err := d.streamClient.Do(req)
	if err != nil {
		return
	}
	defer response.Body.Close()
	if response.StatusCode != http.StatusOK || !strings.HasPrefix(response.Header.Get("Content-Type"), "text/event-stream") {
		return
	}
	reader := bufio.NewScanner(response.Body)
	reader.Buffer(make([]byte, 4096), 4<<20)
	var sequence uint64
	var instance string
	for reader.Scan() {
		data, found := strings.CutPrefix(reader.Text(), "data:")
		if !found {
			continue
		}
		var frame struct {
			Type    string `json:"type"`
			Payload struct {
				Kind     string `json:"kind"`
				Version  int    `json:"version"`
				Instance string `json:"core_instance_id"`
				Sequence uint64 `json:"event_sequence"`
				Event    struct {
					Kind     string      `json:"kind"`
					Snapshot coreContext `json:"snapshot"`
					TimerID  string      `json:"timer_id"`
				} `json:"event"`
			} `json:"payload"`
		}
		if json.Unmarshal([]byte(data), &frame) != nil {
			return
		}
		event := frame.Payload
		if frame.Type == "status" && event.Kind == "resync_required" {
			return
		}
		if frame.Type != "event" || event.Kind != "context_event" {
			continue
		}
		if event.Version != 1 || event.Instance == "" {
			return
		}
		if instance == "" {
			if event.Event.Kind != "snapshot" {
				return
			}
		} else if instance != event.Instance || event.Sequence > sequence+1 {
			return
		} else if event.Sequence <= sequence {
			continue
		}
		instance, sequence = event.Instance, event.Sequence
		if event.Event.Kind == "snapshot" {
			snapshot := event.Event.Snapshot
			if !validDCSContext(snapshot) || snapshot.Binding.Instance != instance || !emit(&snapshot) {
				return
			}
		} else if event.Event.Kind == "mission_timer_elapsed" && len(timer) > 0 {
			if event.Event.TimerID == "" || !timer[0](event.Instance, event.Event.TimerID) {
				return
			}
		}
	}
}

var errDCSContextChanged = errors.New("DCS turn context changed")

// Validate the captured authority without adopting a replacement at the
// provider writer boundary.
func (t *dcsTurn) verifyBinding() (*coreContext, error) {
	baseline := t.baseline.Load()
	if baseline == nil {
		return nil, nil
	}
	ctx, cancel := context.WithTimeout(t.ctx, time.Second)
	defer cancel()
	current, err := t.route.readContext(ctx)
	if err != nil || !validDCSContext(current) {
		return nil, nil
	}
	if !current.usable() || !baseline.Binding.matches(current.Binding) {
		if t.observeContext != nil {
			t.observeContext(&current)
		}
		if t.observed.Load() != nil {
			return &current, errDCSContextChanged
		}
		t.baseline.CompareAndSwap(baseline, nil)
		return nil, nil
	}
	if t.coreTools.Load() == nil {
		if err := t.loadCoreCatalog(ctx, current); err != nil {
			return nil, nil
		}
	}
	return &current, nil
}

type dcsWriterContextChange struct {
	current   *coreContext
	withdrawn bool
}

func (d dcsWriterContextChange) Error() string { return errDCSContextChanged.Error() }

func (s *voiceService) updateDCSContext(op *voiceOperation, current *coreContext) {
	if s.operation != op {
		return
	}
	previous := op.dcsCurrent
	if current != nil {
		if op.dcsRetiredInstances[current.Binding.Instance] {
			return
		}
		if last := op.dcsLast; last != nil && current.Binding.Instance == last.Binding.Instance &&
			(current.Binding.Sequence < last.Binding.Sequence ||
				current.Binding.sameMission(last.Binding) && current.Binding.Revision < last.Binding.Revision) {
			return
		}
		if current.Lifecycle.Status != "unknown" {
			confirmed := op.dcsConfirmed
			if confirmed == nil && op.dcsLast != nil && op.dcsLast.Lifecycle.Status != "unknown" {
				confirmed = op.dcsLast
			}
			if confirmed != nil && !confirmed.Binding.sameMission(current.Binding) {
				op.changeMission()
			} else if confirmed != nil && current.Binding.Revision != confirmed.Binding.Revision {
				op.dcsMissionVersion++
			}
			op.dcsConfirmed = current
		}
		if op.dcsLast != nil && op.dcsLast.Binding.Instance != current.Binding.Instance {
			if op.dcsRetiredInstances == nil {
				op.dcsRetiredInstances = make(map[string]bool)
			}
			op.dcsRetiredInstances[op.dcsLast.Binding.Instance] = true
		}
		op.dcsLast = current
		if op.dcsFenced != nil {
			if op.dcsFenced.matches(current.Binding) {
				return
			}
			op.dcsFenced = nil
		}
	}
	op.dcsCurrent = current
	if current == nil || current.Lifecycle.Status == "unknown" {
		s.onConditionalObservation(conditionalObservation{operation: op, unavailable: true})
		s.onNoteObservation(noteObservation{operation: op, unavailable: true})
	} else if !current.usable() {
		s.onConditionalObservation(conditionalObservation{operation: op})
		s.onNoteObservation(noteObservation{operation: op})
	} else if op.lastConditional != nil && !op.lastConditional.binding.matches(current.Binding) {
		s.onConditionalObservation(conditionalObservation{operation: op})
	}
	if current != nil && current.usable() && op.noteBinding.matches(op.noteBinding) && !op.noteBinding.matches(current.Binding) {
		s.onNoteObservation(noteObservation{operation: op})
	}
	if current != nil && current.usable() {
		for _, id := range current.MissionTimerCompletions {
			s.onTimerExpired(timerExpired{operation: op, timerID: id, kind: "mission", instance: current.Binding.Instance})
		}
		if current.PilotAlertObservation != nil {
			s.onConditionalObservation(current.PilotAlertObservation.conditional(op, current.Binding))
			s.onNoteObservation(current.PilotAlertObservation.NoteObservation.note(op, current.Binding))
		}
	}
	if p := s.current; p != nil && previous != nil && previous.usable() {
		if current == nil || !current.usable() || !previous.Binding.matches(current.Binding) || s.dcsObservationWithdrawn(p, *current) {
			if in := s.input; in != nil && in.origin == p && in.dcs != nil {
				in.dcs.dispatch.cancel()
				in.dcs.baseline.Store(nil)
			}
			if g := s.generation; g != nil && g.origin == p && g.dcs != nil {
				g.dcs.dispatch.cancel()
				g.dcs.baseline.Store(nil)
			}
			observation := current
			if observation == nil {
				observation = &coreContext{}
			}
			if s.dcsObservationWithdrawn(p, *observation) {
				s.withdrawDCSOutput(p)
			}
		}
	}
	s.publishDCSHealth()
}

func (op *voiceOperation) changeMission() {
	op.dcsMissionVersion++
	op.dcsMissionEpoch++
	clear(op.missionTimers)
	clear(op.earlyMissionTimers)
	clear(op.pendingTimerStarts)
	pending := op.pendingTimerSpeech[:0]
	for _, event := range op.pendingTimerSpeech {
		if event.kind != "mission" {
			pending = append(pending, event)
		}
	}
	op.pendingTimerSpeech = pending
}

func (s *voiceService) dcsObservationWithdrawn(p *voiceAttachment, current coreContext) bool {
	if g := s.generation; g != nil && g.dcs != nil && g.origin == p && g.epoch == p.epoch {
		if observation := g.dcs.observed.Load(); observation != nil && !observation.matches(current) {
			return true
		}
	}
	if d := p.delivery; d != nil && d.dcsHistory != nil &&
		d.dcsHistory.owner == (dcsOutputOwner{operation: s.operation, peer: p, epoch: p.epoch}) {
		if observation := d.dcsHistory.observation; observation != nil && !observation.matches(current) {
			return true
		}
	}
	if s.operation != nil {
		if correction := s.operation.interrupt.current; correction != nil && correction.origin == p && correction.delivery != nil && !correction.consumed {
			if g := s.generation; g != nil && g.dcs != nil && g.origin == p && g.epoch == correction.epoch && g.token == correction.delivery.token {
				if observation := g.dcs.observed.Load(); observation != nil && !observation.matches(current) {
					return true
				}
			}
			history := correction.delivery.dcsHistory
			if history == nil && correction.dcsRetirement != nil {
				history = correction.dcsRetirement.history
			}
			if history != nil && history.owner == (dcsOutputOwner{operation: s.operation, peer: p, epoch: correction.epoch}) &&
				history.observation != nil && !history.observation.matches(current) {
				return true
			}
		}
	}
	return false
}

func (s *voiceService) retireDCSWriterTurn(event dcsWriterWithdrawal) {
	op := event.operation
	if s.operation != op {
		return
	}
	input := s.input != nil && s.input.token == event.turn && s.input.dcs != nil && s.input.dcs.ctx.Err() == nil
	generation := s.generation != nil && s.generation.token == event.turn && !s.generation.retired
	if !input && !generation {
		return
	}
	if event.current != nil {
		s.updateDCSContext(op, event.current)
		return
	}
	if event.withdrawn {
		if generation && s.current != nil && s.current == s.generation.origin {
			s.withdrawDCSOutput(s.current)
		}
		return
	}
	if event.rejected != nil {
		s.fenceDCSBinding(op, *event.rejected)
		if s.generation != nil && !s.generation.retired && s.generation.token == event.turn && s.current == s.generation.origin {
			s.withdrawDCSOutput(s.current)
		}
	}
}

func (s *voiceService) fenceDCSBinding(op *voiceOperation, rejected coreBinding) {
	observed := op.dcsCurrent
	if observed == nil {
		// Transport gaps withdraw authority but retain the last verified
		// identity. A rejection for that exact identity survives resync.
		observed = op.dcsLast
	}
	if observed == nil || !rejected.matches(observed.Binding) ||
		op.dcsFenced != nil && rejected.matches(*op.dcsFenced) {
		return
	}
	op.dcsFenced = &rejected
	s.updateDCSContext(op, nil)
	if s.operation != op {
		return
	}

	// An early rejection retires the old authority before the stream sees
	// it. Request a fresh snapshot for later explicit input.
	s.launch(func() {
		ctx, cancel := context.WithTimeout(op.ctx, time.Second)
		defer cancel()
		if current, err := s.config.dcs.readContext(ctx); err == nil && validDCSContext(current) {
			s.post(op.ctx, dcsContextUpdate{operation: op, current: &current, onlyIfMissing: true})
		}
	})
}

type dcsHealthUpdate struct{ operation *voiceOperation }

func (s *voiceService) dcsHealth() string {
	if s.current == nil || s.operation == nil || s.config.dcs == nil ||
		s.operation.dcsCurrent == nil || !s.operation.dcsCurrent.usable() {
		return "unavailable"
	}
	return s.config.dcs.coreStatus()
}

func (s *voiceService) publishDCSHealth() {
	if p := s.current; p != nil && p.hello && p.reportedCore != s.dcsHealth() {
		if err := p.status("core_health_changed"); err != nil {
			s.detach(p)
		}
	}
}

func (s *voiceService) onDCSToolResult(event dcsToolResult) {
	s.settleDCSOutcome(event)
	g := event.generation
	op := event.operation
	defer op.finishMissionTimerStart(event.call)
	if s.operation != op || g.dcs.actionAuthorityRevoked() {
		return
	}
	if g.dcs.missionEpoch == op.dcsMissionEpoch && (event.call == nil || event.call.timerName() != "start_mission_timer" || op.pendingTimerStarts[event.call]) {
		s.recordMissionTimerResult(op, event.call, event.result)
	}

	if event.result["reason"] == "context_changed" {
		// A sent action can settle after its speech was retired. Its
		// rejection still fences that exact authority, never a newer one.
		if baseline := g.dcs.baseline.Load(); baseline != nil {
			s.fenceDCSBinding(op, baseline.Binding)
		}
		if s.generation == g && s.current == g.origin && !g.retired {
			s.withdrawDCSOutput(g.origin)
		}
		return
	}
	if s.generation == g && !g.retired && s.current == g.origin && g.origin.epoch == g.epoch && g.origin.ready {
		if entry := event.call.publicationTool; entry != nil && event.call.readOnly() && event.result["data"] != nil {
			if entry.device != nil {
				g.coreRelaySpeech = coreRelayReadSpeech{device: entry.device}
			} else {
				g.coreRelaySpeech = coreRelayReadSpeech{relay: g.activityCore, publication: g.activityPublication}
			}
			if provider, ok := op.provider.(*realtimeProvider); ok {
				provider.relayReadHistoryPending.Store(true)
			}
		}
		op.writes <- providerAction{
			providerActionID: providerActionID{kind: providerCreate, turn: g.token},
			dispatch:         g.createDispatch, route: g.dcs.providerRoute(), tool: event.call, toolResult: event.result,
			dcsResultSequence: g.dcsToolCount,
		}
	}
}
