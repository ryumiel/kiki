package voice

import (
	"context"

	"github.com/ryumiel/kiki/kiki-rio/internal/corewire"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
	"github.com/ryumiel/kiki/kiki-rio/internal/voiceruntime"
)

type dcsTurn struct {
	base               *baseDefinition
	previousTimerID    string
	baseSpeakerActive  func() bool
	missionVersion     uint64
	missionEpoch       uint64
	commonOnly         bool
	commonInstructions string
	compatibility      func(interaction.CompatibilityTurn) string
	integration        IntegrationPolicy
	deferDirectBind    bool
	relayTools         []object
	catalog            *publicationTurn
	actions            bool
	attachment         *integrationDCSConn
	manualAuthority    context.Context
	route              coreRoute
	ctx                context.Context
	cancelCtx          context.CancelFunc
	dispatch           providerDispatch
	resultDispatch     providerDispatch
	prompts            object
	routing            object
	admitted           *coreContext
	observeContext     func(*coreContext)
	core               corewire.Turn
}

type dcsToolCall struct {
	publicationTool *publishedTool
	coreDescriptor  object
	ItemID          string `json:"id"`
	Name            string `json:"name"`
	CallID          string `json:"call_id"`
	Arguments       string `json:"arguments"`
}

func (c dcsToolCall) readOnly() bool {
	if c.publicationTool != nil {
		return c.publicationTool.descriptor["readOnly"] == true
	}
	if c.coreDescriptor != nil {
		return c.coreDescriptor["readOnly"] == true
	}
	return false
}

func enum(values ...string) object { return object{"type": "string", "enum": values} }

func dcsTool(name, description string, properties object, required ...string) object {
	return voiceruntime.FunctionDescriptor(name, description, properties, required...)
}

type coreTurnInput struct {
	operation                    context.Context
	prompts, routing             object
	permit                       bool
	manualAuthority              context.Context
	attachment                   *integrationDCSConn
	deferBinding                 bool
	baseline, current            *coreContext
	missionVersion, missionEpoch uint64
	observe                      func(*coreContext)
}

// composeCoreTurn adapts the module turn to the service's existing output and
// provider correlation. Only the configured route can install a direct turn.
func composeCoreTurn(route coreRoute, input coreTurnInput, core corewire.Turn) *dcsTurn {
	ctx, cancel := context.WithCancel(input.operation)
	turn := &dcsTurn{
		core: core, route: route, ctx: ctx, cancelCtx: cancel, routing: input.routing, prompts: input.prompts,
		actions: input.permit, attachment: input.attachment, deferDirectBind: input.deferBinding,
		manualAuthority: input.manualAuthority, observeContext: input.observe,
		missionVersion: input.missionVersion, missionEpoch: input.missionEpoch,
	}
	if turn.core.Admit(input.baseline, input.current) {
		turn.admitted = input.baseline
	}
	return turn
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
	if t.relayTools == nil {
		return t.core.Instructions(t.prompts, t.routing, t.actions)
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

func (t *dcsTurn) currentObservation() *dcsObservation {
	if t.core == nil {
		return nil
	}
	return t.core.CurrentObservation()
}

func (t *dcsTurn) baselineSnapshot() *coreContext {
	if t.core == nil {
		return nil
	}
	return t.core.BaselineSnapshot()
}

func (t *dcsTurn) withdrawBaseline() {
	if t.core != nil {
		t.core.WithdrawBaseline()
	}
}

func (t *dcsTurn) observationCurrent() bool {
	if t.route == nil {
		return true
	}
	return t.core.ObservationCurrent(t.ctx, t.route.readJSON)
}
