package voice

import (
	"context"
	"net"

	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
)

func decode(line []byte) (command, error) {
	return (relayPayloadPolicy{}).decodeShared(line, false)
}

func decodeShared(line []byte, shared bool) (command, error) {
	return integrationRelayPayload.decodeShared(line, shared)
}

func decodeActivityCommand(line []byte, m object, kind string, shared bool) (command, error) {
	return integrationRelayPayload.decodeActivityCommand(line, m, kind, shared)
}

func validCoreRelayPublication(m object) bool {
	return integrationRelayPayload.validCoreRelayPublication(m)
}

func publicationDescriptors(raw []any, core bool) ([]object, bool) {
	return integrationRelayPayload.descriptors(raw, core)
}

func coreDCSDescriptor(d object) (object, bool) {
	return integrationRelayPayload.structured(d)
}

func fixtureIntegrationPolicy() IntegrationPolicy {
	return IntegrationPolicy{
		Relay: RelayPayloadPolicy{DefaultActivity: "dcs",
			ValidObservation:     coremodule.ValidPilotAlertObservation,
			Purpose:              fixturePublicationPurpose,
			StructuredDescriptor: coremodule.StructuredRelayDescriptor,
			Hint:                 fixturePublicationHint,
		},
		Conditions: coremodule.ConditionalAlertTools,
		Notes:      coremodule.FlightNoteTools,
		Instructions: func(turn interaction.CompatibilityTurn) string {
			return kikiapp.DCSInstructions(kikiapp.DCSContext{
				Preferences: turn.Preferences, Actions: turn.Actions, Routing: turn.Routing, Publication: &turn.Publication,
			})
		},
		Preferences:       kikiapp.WithPersonalPreferences,
		ContextTransition: kikiapp.MissionTransition,
		ContinueRead:      kikiapp.AllowReadContinuation,
		NewOperation: func(effects OperationEffects, store string) OperationApplication {
			return &coremodule.Operation[*ApplicationCall]{
				Effects: coremodule.OperationEffects(effects),
				Store:   coremodule.FlightNoteStore{Dir: store},
			}
		},
	}
}

var fixtureIntegration = fixtureIntegrationPolicy()
var integrationRelayPayload = fixtureIntegration.Relay
var conditionalAlertTools = fixtureIntegration.Conditions
var flightNoteTools = fixtureIntegration.Notes

type integrationOperation = coremodule.Operation[*ApplicationCall]

func serveTestVoice(ctx context.Context, ln net.Listener, cfg serviceConfig) error {
	return serveVoice(WithIntegrationPolicy(ctx, fixtureIntegration), ln, cfg)
}

func (op *voiceOperation) fixtureApplication() *integrationOperation {
	if op.application == nil {
		op.application = &integrationOperation{}
	}
	app := op.application.(*integrationOperation)
	app.Effects = coremodule.OperationEffects(op.applicationEffects())
	return app
}

func fixturePublicationHint(purpose any, name string) string {
	switch purpose {
	case "mission_time":
		return "\nUse " + name + " for mission time and unspecified time in this mission. Report only verified clock values."
	case "flight_status":
		return "\nUse " + name + " for flight status and unspecified status in this mission."
	}
	return ""
}

func fixturePublicationPurpose(value any) (string, bool) {
	purpose, ok := value.(string)
	return purpose, ok && (purpose == "mission_time" || purpose == "flight_status")
}
