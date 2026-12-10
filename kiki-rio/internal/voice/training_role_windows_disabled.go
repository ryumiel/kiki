//go:build !windows || !amd64 || !cgo || !training_cuda

package voice

import "context"

const windowsTrainingVoiceBuilt = false

func openWindowsTrainingRoleVoice(context.Context, func(string) string) (trainingRoleVoice, error) {
	return nil, errTrainingVoice
}
