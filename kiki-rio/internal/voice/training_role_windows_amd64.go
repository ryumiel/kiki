//go:build training_cuda && cgo

package voice

import (
	"context"
	"encoding/binary"
	"log"
	"path/filepath"
	"sync"

	"github.com/ryumiel/kiki/kiki-rio/internal/trainingcuda"
)

type cudaRoleSynthesis interface {
	Synthesize(context.Context, string, bool) ([]int16, error)
	Close()
}

var cudaRoleLease = make(chan struct{}, 1)

type cudaRoleVoice struct {
	backend   cudaRoleSynthesis
	closeOnce sync.Once
}

const windowsTrainingVoiceBuilt = true

func openWindowsTrainingRoleVoice(ctx context.Context, lookup func(string) string) (trainingRoleVoice, error) {
	return newCUDARoleVoice(ctx, lookup("RIO_TRAINING_CUDA_DIR"), openNativeCUDABackend)
}

func openNativeCUDABackend(cfg trainingcuda.Config) (cudaRoleSynthesis, error) {
	backend, err := trainingcuda.Open(cfg)
	if err != nil {
		return nil, err
	}
	return backend, nil
}

func newCUDARoleVoice(ctx context.Context, root string, open func(trainingcuda.Config) (cudaRoleSynthesis, error)) (trainingRoleVoice, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if !filepath.IsAbs(root) {
		log.Print("Training CUDA role voice initialization requires an absolute RIO_TRAINING_CUDA_DIR")
		return nil, errTrainingVoice
	}
	// The service acknowledges End before the retired role's asynchronous Close.
	// Keep its replacement within the same setup deadline while native resources drain.
	select {
	case cudaRoleLease <- struct{}{}:
	case <-ctx.Done():
		return nil, ctx.Err()
	}
	keepLease := false
	defer func() {
		if !keepLease {
			<-cudaRoleLease
		}
	}()
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	backend, err := open(trainingcuda.Config{
		Instructor: instructorVoice(ctx),
		RuntimeDir: filepath.Join(root, "runtime"),
		EnglishDir: filepath.Join(root, "english"),
		AssetDir:   filepath.Join(root, "assets"),
	})
	if err != nil {
		if backend != nil {
			backend.Close()
		}
		if ctx.Err() == nil {
			log.Printf("Training CUDA role voice initialization: %v", err)
		}
		return nil, errTrainingVoice
	}
	if backend == nil {
		return nil, errTrainingVoice
	}
	if err := ctx.Err(); err != nil {
		backend.Close()
		return nil, err
	}
	keepLease = true
	return &cudaRoleVoice{backend: backend}, nil
}

func (v *cudaRoleVoice) Synthesize(ctx context.Context, phrase string, slow bool) ([]byte, error) {
	pcm, err := v.backend.Synthesize(ctx, phrase, slow)
	if ctx.Err() != nil {
		return nil, ctx.Err()
	}
	if err != nil {
		log.Printf("Training CUDA role voice synthesis: %v", err)
		return nil, errTrainingVoice
	}
	if len(pcm) == 0 || len(pcm) > maxRolePCM/2 {
		log.Print("Training CUDA role voice synthesis returned an invalid PCM length")
		return nil, errTrainingVoice
	}
	raw := make([]byte, 2*len(pcm))
	for i, sample := range pcm {
		binary.LittleEndian.PutUint16(raw[i*2:], uint16(sample))
	}
	return raw, nil
}

func (v *cudaRoleVoice) Close() {
	v.closeOnce.Do(func() {
		v.backend.Close()
		<-cudaRoleLease
	})
}
