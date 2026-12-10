package main

import (
	"context"
	"net"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
	"github.com/ryumiel/kiki/kiki-rio/internal/corewire"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

func integrationPolicy() voice.IntegrationPolicy {
	return voice.IntegrationPolicy{
		Relay: voice.RelayPayloadPolicy{
			ValidObservation:     coremodule.ValidPilotAlertObservation,
			Purpose:              coremodule.LegacyPublicationPurpose,
			StructuredDescriptor: coremodule.StructuredRelayDescriptor,
			Hint:                 coremodule.LegacyPublicationHint,
			Result:               coremodule.ProjectRelayResult,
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
		NewOperation: func(effects voice.OperationEffects, store string) voice.OperationApplication {
			return &coremodule.Operation[*voice.ApplicationCall]{
				Effects: coremodule.OperationEffects(effects),
				Store:   coremodule.FlightNoteStore{Dir: store},
			}
		},
	}
}

func prepareStandaloneCore(provider, control, state, token string) (func(context.Context, net.Listener, string, bool) error, error) {
	client, err := coremodule.NewManual(control, state, token, 5*time.Second)
	if err != nil {
		return nil, err
	}
	return voice.PrepareStandaloneCore(provider, client, func() corewire.Turn {
		return &coremodule.Turn{}
	}), nil
}
