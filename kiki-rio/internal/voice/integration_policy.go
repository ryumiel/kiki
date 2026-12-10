package voice

import (
	"context"
	"net"

	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

// These remain the compatibility defaults for the existing provider definitions.
var (
	conditionalAlertTools = coremodule.ConditionalAlertTools
	flightNoteTools       = coremodule.FlightNoteTools
)

var integrationRelayPayload = relayPayloadPolicy{
	validObservation:     coremodule.ValidPilotAlertObservation,
	purpose:              coremodule.LegacyPublicationPurpose,
	structuredDescriptor: coremodule.StructuredRelayDescriptor,
	hint:                 coremodule.LegacyPublicationHint,
	result:               coremodule.ProjectRelayResult,
}

// Compose the built-in Integration adapter for the Rio application. The same
// adapter handles manual snapshots and authenticated paired or supervised Core
// publications. Installing it grants no attachment or invocation authority.
func serveVoice(ctx context.Context, ln net.Listener, cfg serviceConfig) error {
	if cfg.turnPolicy.Define == nil {
		cfg.turnPolicy = interaction.PolicyFrom(ctx)
	}
	cfg.relayPayload = integrationRelayPayload
	store := coremodule.FlightNoteStore{Dir: cfg.noteStoreDir}
	cfg.application = func(op *voiceOperation) operationApplicationPolicy {
		return newIntegrationOperation(op, store)
	}
	return runVoice(ctx, ln, cfg)
}

type integrationOperation struct {
	operation *voiceOperation
	store     coremodule.FlightNoteStore
	pilot     coremodule.PilotPolicy
	timers    coremodule.MissionTimers[*dcsToolCall]
}

func newIntegrationOperation(op *voiceOperation, store coremodule.FlightNoteStore) operationApplicationPolicy {
	return &integrationOperation{operation: op, store: store}
}

func (p *integrationOperation) reconcilePublication(mission object, unavailable bool) {
	binding, _ := coremodule.DecodeBinding(mission)
	p.pilot.ReconcileCondition(binding, mission == nil && unavailable, p)
	p.pilot.ReconcileNote(p.store, binding, mission == nil && unavailable, p)
}

func (p *integrationOperation) observePublication(mission object, observation any) error {
	binding, ok := coremodule.DecodeBinding(mission)
	if !ok {
		return errWire
	}
	return p.pilot.AcceptPilotObservation(p.store, binding, observation, p)
}

func (p *integrationOperation) observeSnapshot(current *coreContext) {
	var binding coreBinding
	unavailable := current == nil || current.Lifecycle.Status == "unknown"
	if current != nil && current.Usable() {
		binding = current.Binding
	}
	p.pilot.ReconcileCondition(binding, unavailable, p)
	p.pilot.ReconcileNote(p.store, binding, unavailable, p)
	if current != nil && current.Usable() && current.PilotAlertObservation != nil {
		p.pilot.ApplyPilotObservation(p.store, binding, current.PilotAlertObservation, p)
	}
}

func (p *integrationOperation) ownsLocalTool(name string) bool {
	return coremodule.IsPilotTool(name)
}

func (p *integrationOperation) localTool(name string, args object) object {
	return p.pilot.HandleTool(name, args, newConversationID, p.store, p)
}

func (p *integrationOperation) startTool(call *dcsToolCall) {
	if call.timerName() == coremodule.StartMissionTimer {
		p.timers.Start(call)
	}
}

func (p *integrationOperation) acceptsToolResult(call *dcsToolCall) bool {
	return call == nil || call.timerName() != coremodule.StartMissionTimer || p.timers.PendingStarts[call]
}

func (p *integrationOperation) applyToolResult(call *dcsToolCall, result object) {
	if call == nil {
		return
	}
	if id := p.timers.AcceptResult(call.timerName(), call.Arguments, result); id != "" {
		if reminder, ready := p.timers.Expire(id); ready {
			p.operation.enqueueNotice(coremodule.MissionTimerNotice, id, reminder)
		}
	}
}

func (p *integrationOperation) finishTool(call *dcsToolCall) {
	p.timers.Finish(call)
}

func (p *integrationOperation) resetMission() {
	p.timers.Reset()
	p.operation.discardNotices(coremodule.MissionTimerNotice, "")
}

func (p *integrationOperation) expireTimer(id, kind string) (string, bool) {
	if kind != coremodule.MissionTimerNotice {
		return "", false
	}
	return p.timers.Expire(id)
}

func (p *integrationOperation) noticeSpeech(group, id, text string) string {
	p.pilot.NoticeDelivered(group, id)
	if group == coremodule.MissionTimerNotice {
		return coremodule.MissionTimerAnnouncement(text)
	}
	return text
}

func (p *integrationOperation) QueueNotice(n coremodule.Notice) {
	p.operation.enqueueNotice(n.Group, n.ID, n.Text)
}

func (p *integrationOperation) DiscardNotices(group, id string) {
	p.operation.discardNotices(group, id)
}
