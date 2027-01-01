//go:build training_cuda && cgo

package trainingcuda

import (
	"context"
	"encoding/binary"
	"errors"
	"math"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
	"testing"
	"time"
	"unsafe"

	ort "github.com/yalue/onnxruntime_go"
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

func TestFallonRoleVoices(t *testing.T) {
	dir := os.Getenv("KIKI_TRAINING_CUDA_QUALIFY")
	if dir == "" {
		t.Skip("requires local CUDA qualification assets")
	}
	cfg := Config{RuntimeDir: filepath.Join(dir, "runtime"), EnglishDir: filepath.Join(dir, "english"), AssetDir: filepath.Join(dir, "assets")}
	phrase := "Runway Three One Left. Fly heading zero four zero."
	var tower []int16
	for _, name := range []string{"am_adam", "af_heart"} {
		cfg.Instructor = name == "af_heart"
		voice, err := Open(cfg)
		if err != nil {
			t.Fatal(err)
		}
		pcm, err := voice.Synthesize(t.Context(), phrase, false)
		for _, short := range []string{"Certain.", "It wasn’t clear.", "Call the tower."} {
			samples, synthErr := voice.Synthesize(t.Context(), short, false)
			if synthErr != nil || len(samples) == 0 {
				t.Errorf("%s %q: %d samples, %v", name, short, len(samples), synthErr)
			}
		}
		voice.Close()
		if err != nil || len(pcm) == 0 || slices.Equal(pcm, tower) {
			t.Fatalf("%s invalid or duplicate voice output: %v", name, err)
		}
		if !cfg.Instructor {
			tower = pcm
		}
		if err := saveWAV(filepath.Join(dir, "fallon-"+name+".wav"), pcm); err != nil {
			t.Fatal(err)
		}
		t.Logf("%s samples=%d", name, len(pcm))
		// Only the opposite matrix is installed. No fallback is allowed.
		missing := t.TempDir()
		other := "af_heart.bin"
		if cfg.Instructor {
			other = "am_adam.bin"
		}
		for _, file := range []string{"tokenizer.json", other} {
			data, err := os.ReadFile(filepath.Join(cfg.AssetDir, file))
			if err != nil {
				t.Fatal(err)
			}
			if err = os.WriteFile(filepath.Join(missing, file), data, 0600); err != nil {
				t.Fatal(err)
			}
		}
		var b Backend
		if err := b.loadAssets(missing, cfg.Instructor); err == nil {
			t.Fatal("substituted missing voice", name)
		}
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

func TestCUDARuntimeLifetime(t *testing.T) {
	dir := os.Getenv("KIKI_TRAINING_CUDA_QUALIFY")
	if dir == "" {
		t.Skip("requires local Training CUDA resources")
	}
	cfg := Config{RuntimeDir: filepath.Join(dir, "runtime"), EnglishDir: filepath.Join(dir, "english"), AssetDir: filepath.Join(dir, "assets")}
	// Query without taking another DLL reference. Check while the lease is
	// idle; matching addresses across two opens would not exclude reuse.
	loaded := syscall.NewLazyDLL("kernel32.dll").NewProc("GetModuleHandleW")
	if !ort.IsInitialized() {
		// Exercise rollback after the first preload, before ORT takes ownership.
		partial := cfg
		partial.RuntimeDir = t.TempDir()
		const first = "cudart64_12.dll"
		data, err := os.ReadFile(filepath.Join(cfg.RuntimeDir, first))
		if err != nil {
			t.Fatal(err)
		}
		copyPath := filepath.Join(partial.RuntimeDir, first)
		if err := os.WriteFile(copyPath, data, 0600); err != nil {
			t.Fatal(err)
		}
		failed, err := Open(partial)
		if failed != nil {
			failed.Close()
			t.Fatal("opened incomplete runtime")
		}
		if err == nil || !strings.Contains(err.Error(), "cublas64_12.dll") || nativeActive.Load() || processRuntime.dir != "" || ort.IsInitialized() {
			t.Fatalf("partial runtime did not roll back: %v", err)
		}
		path, err := syscall.UTF16PtrFromString(copyPath)
		if err != nil {
			t.Fatal(err)
		}
		if h, _, _ := loaded.Call(uintptr(unsafe.Pointer(path))); h != 0 {
			t.Fatal("partial preload still resident")
		}
		t.Log("partial preload rolled back before first successful open")
	}
	for i, instructor := range []bool{true, false, false, true} {
		cfg.Instructor = instructor
		b, err := Open(cfg)
		if err != nil {
			t.Fatal(err)
		}
		pcm, err := b.Synthesize(t.Context(), "Runway Three One Left. Call the tower.", false)
		b.Close()
		if err != nil || !slices.ContainsFunc(pcm, func(s int16) bool { return s != 0 }) {
			t.Fatalf("turn %d: invalid synthesis: %v", i, err)
		}
		if b.session != nil || b.espeak || len(b.dlls) != 0 || nativeActive.Load() || !ort.IsInitialized() {
			t.Fatalf("turn %d: expected retired role and live runtime", i)
		}
		for _, name := range []string{"onnxruntime.dll", "onnxruntime_providers_shared.dll", "onnxruntime_providers_cuda.dll"} {
			path, err := syscall.UTF16PtrFromString(filepath.Join(cfg.RuntimeDir, name))
			if err != nil {
				t.Fatal(err)
			}
			if h, _, _ := loaded.Call(uintptr(unsafe.Pointer(path))); h == 0 {
				t.Fatalf("turn %d: %s absent after Close", i, name)
			}
		}
		t.Logf("turn %d: session closed; ORT and both providers resident", i)
		if i == 0 {
			other := cfg
			other.RuntimeDir = t.TempDir()
			failed, err := Open(other)
			if failed != nil {
				failed.Close()
				t.Fatal("accepted a different runtime directory")
			}
			if err == nil || !strings.Contains(err.Error(), "restart Rio") || nativeActive.Load() {
				t.Fatalf("runtime change did not fail closed and release lease: %v", err)
			}
		}
	}
}

func TestCUDAInferenceRetirement(t *testing.T) {
	dir := os.Getenv("KIKI_TRAINING_CUDA_QUALIFY")
	if dir == "" {
		t.Skip("requires local Training CUDA resources")
	}
	cfg := Config{RuntimeDir: filepath.Join(dir, "runtime"), EnglishDir: filepath.Join(dir, "english"), AssetDir: filepath.Join(dir, "assets")}
	for _, mode := range []string{"cancel", "close", "recover"} {
		cfg.Instructor = mode == "close"
		b, err := Open(cfg)
		if err != nil {
			t.Fatal(err)
		}
		ctx, cancel := context.WithTimeout(t.Context(), 30*time.Second)
		done := make(chan struct{})
		started := false
		if mode != "recover" {
			infer := b.pipeline.infer
			b.pipeline.infer = func(c context.Context, ids []int64, style []float32, length int) ([]float32, []int64, error) {
				// Request retirement during the first dispatch. Backend.Close
				// must wait until the active synthesis has relinquished the GPU.
				if !started {
					started = true
					time.AfterFunc(time.Millisecond, func() {
						if mode == "close" {
							b.Close()
						} else {
							cancel()
						}
						close(done)
					})
				}
				return infer(c, ids, style, length)
			}
		}
		pcm, err := b.Synthesize(ctx, "Runway Three One Left.", false)
		cancel()
		b.Close()
		if mode == "recover" {
			if err != nil || len(pcm) == 0 {
				t.Fatalf("recovery: %v", err)
			}
		} else {
			if !started {
				t.Fatalf("no inference: %v", err)
			}
			<-done
			if !errors.Is(err, context.Canceled) || len(pcm) != 0 {
				t.Fatalf("%s: %d samples, %v", mode, len(pcm), err)
			}
		}
		t.Logf("%s completed", mode)
	}
}
