//go:build windows && training_cuda && cgo

package voice

import (
	"errors"
	"testing"
)

func TestCheckpointCUDAFactoryHandlesNativeInitError(t *testing.T) {
	root := t.TempDir()
	role, err := openWindowsTrainingRoleVoice(t.Context(), func(string) string { return root })
	if role != nil || !errors.Is(err, errTrainingVoice) {
		t.Fatalf("expected unavailable initialization with no role: %v %v", role, err)
	}
}
