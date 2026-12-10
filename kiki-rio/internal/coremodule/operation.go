package coremodule

import "errors"

type OperationCall interface {
	comparable
	TimerName() string
	RawArguments() string
}

type OperationEffects struct {
	Enqueue func(group, id, text string)
	Discard func(group, id string)
	NextID  func() string
}

type Operation[C OperationCall] struct {
	Effects OperationEffects
	Store   FlightNoteStore
	Pilot   PilotPolicy
	Timers  MissionTimers[C]
}

func (p *Operation[C]) ReconcilePublication(mission object, unavailable bool) {
	binding, _ := DecodeBinding(mission)
	p.Pilot.ReconcileCondition(binding, mission == nil && unavailable, p)
	p.Pilot.ReconcileNote(p.Store, binding, mission == nil && unavailable, p)
}

func (p *Operation[C]) ObservePublication(mission object, observation any) error {
	binding, ok := DecodeBinding(mission)
	if !ok {
		return errors.New("invalid Core publication binding")
	}
	return p.Pilot.AcceptPilotObservation(p.Store, binding, observation, p)
}

func (p *Operation[C]) ObserveSnapshot(current *Snapshot) {
	var binding Binding
	unavailable := current == nil || current.Lifecycle.Status == "unknown"
	if current != nil && current.Usable() {
		binding = current.Binding
	}
	p.Pilot.ReconcileCondition(binding, unavailable, p)
	p.Pilot.ReconcileNote(p.Store, binding, unavailable, p)
	if current != nil && current.Usable() && current.PilotAlertObservation != nil {
		p.Pilot.ApplyPilotObservation(p.Store, binding, current.PilotAlertObservation, p)
	}
}

func (p *Operation[C]) OwnsLocalTool(name string) bool {
	return IsPilotTool(name)
}

func (p *Operation[C]) LocalTool(name string, args object) object {
	return p.Pilot.HandleTool(name, args, p.Effects.NextID, p.Store, p)
}

func (p *Operation[C]) StartTool(call C) {
	if call.TimerName() == StartMissionTimer {
		p.Timers.Start(call)
	}
}

func (p *Operation[C]) AcceptsToolResult(call C) bool {
	var zero C
	return call == zero || call.TimerName() != StartMissionTimer || p.Timers.PendingStarts[call]
}

func (p *Operation[C]) ApplyToolResult(call C, result object) {
	var zero C
	if call == zero {
		return
	}
	if id := p.Timers.AcceptResult(call.TimerName(), call.RawArguments(), result); id != "" {
		if reminder, ready := p.Timers.Expire(id); ready {
			p.QueueNotice(Notice{Group: MissionTimerNotice, ID: id, Text: reminder})
		}
	}
}

func (p *Operation[C]) FinishTool(call C) {
	p.Timers.Finish(call)
}

func (p *Operation[C]) ResetMission() {
	p.Timers.Reset()
	p.DiscardNotices(MissionTimerNotice, "")
}

func (p *Operation[C]) ExpireTimer(id, kind string) (string, bool) {
	if kind != MissionTimerNotice {
		return "", false
	}
	return p.Timers.Expire(id)
}

func (p *Operation[C]) NoticeSpeech(group, id, text string) string {
	p.Pilot.NoticeDelivered(group, id)
	if group == MissionTimerNotice {
		return MissionTimerAnnouncement(text)
	}
	return text
}

func (p *Operation[C]) QueueNotice(n Notice) {
	if p.Effects.Enqueue != nil {
		p.Effects.Enqueue(n.Group, n.ID, n.Text)
	}
}

func (p *Operation[C]) DiscardNotices(group, id string) {
	if p.Effects.Discard != nil {
		p.Effects.Discard(group, id)
	}
}
