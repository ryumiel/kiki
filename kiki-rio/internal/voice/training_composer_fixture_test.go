package voice

import "context"

func (s personalSetup) trainingService(open func(context.Context) (trainingRoleVoice, error)) serviceConfig {
	return trainingServiceConfig(s.connectTrainingProvider, open)
}

func trainingServiceConfig(setup func(context.Context, object) (streamingProvider, error), open func(context.Context) (trainingRoleVoice, error)) serviceConfig {
	return serviceConfig{mode: "training", setupTimeout: realtimeSetupTimeout, setup: setup, openRole: open}
}
