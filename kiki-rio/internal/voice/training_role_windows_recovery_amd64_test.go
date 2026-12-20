//go:build windows && training_cuda && cgo

package voice

import (
	"context"
	"errors"
	"os"
	"slices"
	"sync"
	"sync/atomic"
	"testing"
	"testing/synctest"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/trainingcuda"
)

type closeGateTestBackend struct{ close func() }

func (b closeGateTestBackend) Synthesize(context.Context, string, bool) ([]int16, error) {
	return []int16{1}, nil
}
func (b closeGateTestBackend) Close() { b.close() }

func TestCUDAActivitySpeechWaitsForRetiringVoice(t *testing.T) {
	synctest.Test(t, testCUDAActivitySpeechWaitsForRetiringVoice)
}

func testCUDAActivitySpeechWaitsForRetiringVoice(t *testing.T) {
	// Keep the lease wait inside this test clock.
	original := cudaRoleLease
	cudaRoleLease = make(chan struct{}, 1)
	defer func() { cudaRoleLease = original }()
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	root := t.TempDir()
	closing, release, closed := make(chan struct{}), make(chan struct{}), make(chan struct{})
	unblock := sync.OnceFunc(func() { close(release) })
	defer unblock()
	var active atomic.Bool
	var calls atomic.Int32
	open := func(trainingcuda.Config) (cudaRoleSynthesis, error) {
		calls.Add(1)
		if !active.CompareAndSwap(false, true) {
			return nil, errors.New("CUDA resources are still owned by previous operation")
		}
		if calls.Load() == 1 {
			return closeGateTestBackend{func() {
				close(closing)
				<-release
				active.Store(false)
			}}, nil
		}
		return closeGateTestBackend{func() { active.Store(false) }}, nil
	}
	first, err := newCUDARoleVoice(ctx, root, open)
	if err != nil {
		t.Fatal(err)
	}
	go func() {
		first.Close()
		close(closed)
	}()
	select {
	case <-closing:
	case <-ctx.Done():
		t.Fatal("old backend did not enter teardown")
	}

	// Setup may be cancelled while native teardown still owns the lease.
	bounded, stop := context.WithTimeout(ctx, 30*time.Millisecond)
	defer stop()
	if voice, err := newCUDARoleVoice(bounded, root, open); voice != nil || !errors.Is(err, context.DeadlineExceeded) || calls.Load() != 1 {
		t.Fatalf("waiting setup should cancel without opening backend: voice=%v error=%v opens=%d", voice, err, calls.Load())
	}

	type result struct {
		voice trainingRoleVoice
		err   error
	}
	pending := make(chan result, 1)
	go func() {
		role, err := newCUDARoleVoice(ctx, root, open)
		pending <- result{role, err}
	}()
	synctest.Wait()
	select {
	case got := <-pending:
		t.Fatalf("successor returned before old teardown ended: %+v", got)
	default:
	}
	unblock()
	select {
	case <-closed:
	case <-ctx.Done():
		t.Fatal("old backend did not release")
	}
	select {
	case got := <-pending:
		if got.err != nil || got.voice == nil || calls.Load() != 2 {
			t.Fatalf("waiting successor did not take the lease: %+v opens=%d", got, calls.Load())
		}
		got.voice.Close()
	case <-ctx.Done():
		t.Fatal("successor did not return")
	}
}

func TestCUDAActivitySpeechLifecycle(t *testing.T) {
	root := os.Getenv("KIKI_TRAINING_CUDA_QUALIFY")
	if root == "" {
		t.Skip("requires local Training CUDA resources")
	}
	t.Setenv("RIO_TRAINING_CUDA_DIR", root)
	// Each Activity utterance opens and drains its own voice on a worker.
	// Do not play the samples or send a request to a provider.
	for i, role := range "TTIITITITI" {
		if i == 2 || i == 5 {
			select {
			case <-time.After(5 * time.Second):
			case <-t.Context().Done():
				t.Fatal("cancelled during idle gap")
			}
		}
		start := time.Now()
		ctx, cancel := context.WithTimeout(t.Context(), 30*time.Second)
		ctx = context.WithValue(ctx, instructorVoiceKey{}, role == 'I')
		done := make(chan error, 1)
		go func() {
			pcm, err := synthesizeClientActivity(ctx, "Certain. Call the tower. Runway Three One Left. Fly heading zero four zero.", false)
			if err == nil && (len(pcm)%2 != 0 || !slices.ContainsFunc(pcm, func(b byte) bool { return b != 0 })) {
				err = errTrainingVoice
			}
			done <- err
		}()
		err := <-done
		cancel()
		if err != nil {
			t.Fatalf("turn %d role %c: %v", i, role, err)
		}
		t.Logf("turn %d role %c completed in %v", i, role, time.Since(start))
	}
}
