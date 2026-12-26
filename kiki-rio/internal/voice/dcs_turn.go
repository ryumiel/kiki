package voice

import (
	"context"

	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
	"github.com/ryumiel/kiki/kiki-rio/internal/voiceruntime"
)

type dcsTurn struct {
	guidance           *instructionSet
	base               *baseDefinition
	previousTimerID    string
	baseSpeakerActive  func() bool
	missionVersion     uint64
	missionEpoch       uint64
	commonOnly         bool
	commonInstructions string
	compatibility      func(interaction.CompatibilityTurn) string
	integration        IntegrationPolicy
	relayTools         []object
	catalog            *publicationTurn
	actions            bool
	ctx                context.Context
	cancelCtx          context.CancelFunc
	dispatch           providerDispatch
	resultDispatch     providerDispatch
	prompts            object
	routing            object
}

func enum(values ...string) object { return object{"type": "string", "enum": values} }

func dcsTool(name, description string, properties object, required ...string) object {
	return voiceruntime.FunctionDescriptor(name, description, properties, required...)
}

func (t *dcsTurn) retire() {
	t.dispatch.cancel()
	t.resultDispatch.cancel()
	t.cancelCtx()
}

func (t *dcsTurn) instructions() string {
	if t.commonOnly {
		return t.commonInstructions
	}
	compose := t.compatibility
	if t.catalog.contextAvailable {
		compose = t.integration.Instructions
	}
	if compose == nil {
		return t.catalog.instructions
	}
	return compose(interaction.CompatibilityTurn{
		Preferences: t.prompts, Actions: t.actions, Routing: t.routing, Publication: t.catalog.instructions,
	})
}

func (t *dcsTurn) observationCurrent() bool { return true }
