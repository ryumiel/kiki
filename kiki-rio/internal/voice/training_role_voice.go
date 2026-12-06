package voice

import (
	"context"
	"errors"
	"os"
	"runtime"
	"time"
)

type trainingRoleVoice interface {
	Synthesize(context.Context, string, bool) ([]byte, error)
	Close()
}

type reservedRoleLease struct{}

const maxRolePCM = 2_880_000
const trainingRoleDrainTimeout = 30 * time.Second

var errTrainingVoice = errors.New("training voice unavailable")

func openTrainingRoleVoice(ctx context.Context) (trainingRoleVoice, error) {
	if runtime.GOOS == "windows" {
		return openWindowsTrainingRoleVoice(ctx, os.Getenv)
	}
	return openSwiftRoleVoice(ctx)
}

func trainingRoleDrainWait() func(context.Context) (func(), error) {
	if runtime.GOOS == "darwin" && runtime.GOARCH == "arm64" {
		return waitSwiftRoleLease
	}
	return nil
}
