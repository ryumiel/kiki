package voice

import (
	"context"
	"net"

	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

// IntegrationPolicy is installed by the application for its Core transports.
// Presence supplies policy, while each accepted attachment supplies authority.
type IntegrationPolicy struct {
	Relay             RelayPayloadPolicy
	NewOperation      func(OperationEffects, string) OperationApplication
	Conditions, Notes []map[string]any
	Instructions      func(interaction.CompatibilityTurn) string
	Preferences       func(string, map[string]any) string
	ContextTransition func(uint64) string
	ContinueRead      func(any, uint8, uint8) bool
}

type integrationPolicyKey struct{}
type clientPolicyKey struct{}

// WithClientPolicy requires current owner-authored General and relay definitions
// on protected realtime launchers.
func WithClientPolicy(ctx context.Context) context.Context {
	return context.WithValue(ctx, clientPolicyKey{}, true)
}

func WithIntegrationPolicy(ctx context.Context, policy IntegrationPolicy) context.Context {
	return context.WithValue(ctx, integrationPolicyKey{}, policy)
}

func serveVoice(ctx context.Context, ln net.Listener, cfg serviceConfig) error {
	if required, _ := ctx.Value(clientPolicyKey{}).(bool); required {
		cfg.clientPolicy = true
	}
	if cfg.turnPolicy.Define == nil {
		cfg.turnPolicy = interaction.PolicyFrom(ctx)
	}
	if integration, ok := ctx.Value(integrationPolicyKey{}).(IntegrationPolicy); ok {
		cfg.integration = integration
		cfg.relayPayload = integration.Relay
		if integration.NewOperation != nil {
			cfg.application = func(op *voiceOperation) OperationApplication {
				return integration.NewOperation(op.applicationEffects(), cfg.noteStoreDir)
			}
		}
	}
	return runVoice(ctx, ln, cfg)
}
