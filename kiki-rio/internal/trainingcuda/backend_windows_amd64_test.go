//go:build training_cuda && cgo

package trainingcuda

import (
	"context"
	"encoding/binary"
	"errors"
	"math"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestCloseCancelsAndWaitsForActiveSynthesis(t *testing.T) {
	lifetime, cancel := context.WithCancel(context.Background())
	ctx, deadline := context.WithTimeout(t.Context(), 5*time.Second)
	defer deadline()
	started, cancelled, done, released := make(chan struct{}), make(chan struct{}), make(chan struct{}), make(chan struct{})
	defer close(released)
	b := &Backend{
		lifetime: lifetime,
		cancel:   cancel,
		pipeline: voicePipeline{
			vocab:     map[string]int64{"a": 1},
			voice:     make([]float32, bucketSize*styleWidth),
			phonemize: func(string) (string, error) { return "a", nil },
			infer: func(run context.Context, _ []int64, _ []float32, _ int) ([]float32, []int64, error) {
				close(started)
				<-run.Done()
				close(cancelled)
				<-released
				return nil, nil, run.Err()
			},
		},
	}
	type result struct {
		pcm []int16
		err error
	}
	output := make(chan result, 1)
	go func() {
		pcm, err := b.Synthesize(ctx, "Fallon", false)
		output <- result{pcm, err}
	}()
	select {
	case <-started:
	case <-ctx.Done():
		t.Fatal("synthesis did not start")
	}
	go func() {
		b.Close()
		close(done)
	}()
	select {
	case <-cancelled:
	case <-ctx.Done():
		t.Fatal("Close did not cancel the current call")
	}
	if lifetime.Err() == nil {
		t.Fatal("backend lifetime is still open")
	}
	select {
	case <-done:
		t.Fatal("Close returned before the current call finished")
	default:
	}
	if pcm, err := b.Synthesize(ctx, "Second call", false); pcm != nil || err == nil {
		t.Fatalf("closed backend admitted new work: output %v, error %v", pcm, err)
	}
	released <- struct{}{}
	select {
	case got := <-output:
		if got.pcm != nil || !errors.Is(got.err, context.Canceled) {
			t.Fatalf("cancelled synthesis returned output %v, error %v", got.pcm, got.err)
		}
	case <-ctx.Done():
		t.Fatal("synthesis did not return")
	}
	select {
	case <-done:
	case <-ctx.Done():
		t.Fatal("Close did not finish")
	}
}

func TestFallonOnCUDA(t *testing.T) {
	dir := os.Getenv("KIKI_TRAINING_CUDA_QUALIFY")
	if dir == "" {
		t.Skip("set KIKI_TRAINING_CUDA_QUALIFY to the local qualification directory")
	}
	text, err := os.ReadFile(filepath.Join(dir, "fallon-clearance.txt"))
	if err != nil {
		t.Fatal(err)
	}
	cfg := Config{
		RuntimeDir: filepath.Join(dir, "runtime"),
		EnglishDir: filepath.Join(dir, "english"),
		AssetDir:   filepath.Join(dir, "assets"),
	}
	b, err := open(cfg, filepath.Join(dir, "fallon-cuda-profile"))
	if err != nil {
		t.Fatal(err)
	}
	defer b.Close()
	expectDecimalPronunciation(t)
	normal, err := b.Synthesize(t.Context(), string(text), false)
	if err != nil {
		t.Fatal(err)
	}
	slow, err := b.Synthesize(t.Context(), string(text), true)
	if err != nil {
		t.Fatal(err)
	}
	if ratio := float64(len(slow)) / float64(len(normal)); math.Abs(ratio-1.25) > 0.04 {
		t.Fatalf("slow/normal sample count ratio %.4f, expected about 1.25", ratio)
	}
	for name, pcm := range map[string][]int16{"fallon-normal.wav": normal, "fallon-slow.wav": slow} {
		if len(pcm) == 0 {
			t.Fatalf("%s is empty", name)
		}
		if err := saveWAV(filepath.Join(dir, name), pcm); err != nil {
			t.Fatal(err)
		}
		t.Logf("%s: samples=%d duration=%.3fs", name, len(pcm), float64(len(pcm))/SampleRate)
	}
	ctx, cancel := context.WithCancel(t.Context())
	cancel()
	if pcm, err := b.Synthesize(ctx, string(text), false); pcm != nil || !errors.Is(err, context.Canceled) {
		t.Fatalf("cancelled call returned %d samples and %v", len(pcm), err)
	}
	b.Close()

	cfg.DeviceID = 999
	failed, err := Open(cfg)
	if failed != nil {
		failed.Close()
		t.Fatal("out-of-range GPU device initialized")
	}
	if err == nil || !strings.Contains(err.Error(), "CUDA initialization:") {
		t.Fatalf("unexpected invalid CUDA device result: %v", err)
	}
	t.Logf("separate invalid-device initialization result: %v", err)
}

func expectDecimalPronunciation(t *testing.T) {
	t.Helper()
	decimal, err := phonemize("Contact Departure on 360.2.")
	if err != nil {
		t.Fatal(err)
	}
	point, err := phonemize("point")
	if err != nil {
		t.Fatal(err)
	}
	unstressed := strings.NewReplacer("ˈ", "", "ˌ", "")
	if point == "" || !strings.Contains(unstressed.Replace(decimal), unstressed.Replace(point)) {
		t.Fatalf("decimal frequency omitted the spoken separator: %q (point %q)", decimal, point)
	}
}

func saveWAV(path string, pcm []int16) error {
	size := uint32(len(pcm) * 2)
	wav := make([]byte, 44, 44+size)
	copy(wav, "RIFF")
	binary.LittleEndian.PutUint32(wav[4:], 36+size)
	copy(wav[8:], "WAVEfmt ")
	binary.LittleEndian.PutUint32(wav[16:], 16)
	binary.LittleEndian.PutUint16(wav[20:], 1)
	binary.LittleEndian.PutUint16(wav[22:], 1)
	binary.LittleEndian.PutUint32(wav[24:], SampleRate)
	binary.LittleEndian.PutUint32(wav[28:], SampleRate*2)
	binary.LittleEndian.PutUint16(wav[32:], 2)
	binary.LittleEndian.PutUint16(wav[34:], 16)
	copy(wav[36:], "data")
	binary.LittleEndian.PutUint32(wav[40:], size)
	for _, sample := range pcm {
		wav = binary.LittleEndian.AppendUint16(wav, uint16(sample))
	}
	return os.WriteFile(path, wav, 0600)
}
