package voice

import (
	"context"

	"github.com/coder/websocket"
)

func (s personalSetup) trainingService(open func(context.Context) (trainingRoleVoice, error)) serviceConfig {
	return trainingServiceConfig(s.connectTrainingProvider, open)
}

func trainingServiceConfig(setup func(context.Context, object) (streamingProvider, error), open func(context.Context) (trainingRoleVoice, error)) serviceConfig {
	return serviceConfig{trainingWriter: fixtureTrainingWriter, mode: "training", setupTimeout: realtimeSetupTimeout, setup: setup, openRole: open}
}

func newTrainingProvider(sockets map[string]*websocket.Conn) (*trainingProvider, error) {
	trans, director, instructor := sockets["transcription"], sockets["director"], sockets["instructor"]
	if trans == nil || director == nil || instructor == nil || trans == director || trans == instructor || director == instructor {
		for _, socket := range sockets {
			if socket != nil {
				socket.CloseNow()
			}
		}
		return nil, errPersonalSetup
	}
	transcription := newRealtimeProvider(trans)
	transcription.trainingInput = true
	return &trainingProvider{transcription: transcription, director: director, directorRecovery: make(chan struct{}, 1), instructor: newRealtimeProvider(instructor), inputs: make(chan trainingInput, 1)}, nil
}

func (s personalSetup) connectTrainingProvider(ctx context.Context, _ object) (streamingProvider, error) {
	sockets, credential, err := s.connectTrainingWithCapabilities(ctx)
	if err != nil {
		return nil, err
	}
	p, err := newTrainingProvider(sockets)
	if err != nil {
		credential.close()
		return nil, err
	}
	p.installAssessor(credential.openAssessor)
	p.installDirectorRecovery(credential.openDirector)
	p.credentialsClose = credential.close
	return p, nil
}
