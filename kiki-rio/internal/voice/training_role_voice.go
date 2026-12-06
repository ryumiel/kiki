package voice

import (
	"context"
	"errors"
	"os"
	"runtime"
)

type trainingRoleVoice interface {
	Synthesize(context.Context, string, bool) ([]byte, error)
	Close()
}

const maxRolePCM = 2_880_000

var errTrainingVoice = errors.New("training voice unavailable")

func openTrainingRoleVoice(ctx context.Context) (trainingRoleVoice, error) {
	if runtime.GOOS == "windows" {
		return openWindowsTrainingRoleVoice(ctx, os.Getenv)
	}
	return openSwiftRoleVoice(ctx)
}
