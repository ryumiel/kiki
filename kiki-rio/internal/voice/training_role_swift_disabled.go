//go:build !darwin || !arm64 || !cgo

package voice

import (
	"context"
	"log"
	"runtime"
)

const swiftTrainingVoiceBuilt = false

func openSwiftRoleVoice(context.Context) (trainingRoleVoice, error) {
	if runtime.GOOS == "darwin" {
		log.Print("Training Kokoro requires the macOS arm64 cgo Rio build and its Swift resources")
	}
	return nil, errTrainingVoice
}
