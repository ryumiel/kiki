package trainingcuda

import (
	"context"
	"errors"
	"math"
	"strings"
	"testing"
)

func TestPipelineSplitsAndStretchesOnlySlowRepeats(t *testing.T) {
	calls, stretches := 0, 0
	p := voicePipeline{
		vocab: map[string]int64{"a": 1},
		voice: make([]float32, bucketSize*styleWidth),
		phonemize: func(text string) (string, error) {
			return strings.Repeat("a", len(strings.Fields(text))*60), nil
		},
		infer: func(_ context.Context, ids []int64, style []float32, length int) ([]float32, []int64, error) {
			calls++
			if length != 62 || len(ids) != 96 || ids[0] != 0 || ids[60] != 1 || ids[61] != 0 || len(style) != 256 {
				t.Fatal("unexpected b96 inputs")
			}
			wave := make([]float32, waveformSize)
			for i := range 120 {
				wave[i] = 0.1
			}
			frames := make([]int64, bucketSize)
			frames[1] = 1
			return wave, frames, nil
		},
		stretch: func(pcm []int16) ([]int16, error) {
			stretches++
			return append(pcm, make([]int16, len(pcm)/4)...), nil
		},
	}
	normal, err := p.synthesize(context.Background(), "one two", false)
	if err != nil || len(normal) == 0 || calls != 2 || stretches != 0 {
		t.Fatalf("normal: samples=%d CUDA calls=%d stretches=%d err=%v", len(normal), calls, stretches, err)
	}
	slow, err := p.synthesize(context.Background(), "one two", true)
	if err != nil || len(slow) != len(normal)+len(normal)/4 || calls != 4 || stretches != 1 {
		t.Fatalf("slow: samples=%d CUDA calls=%d stretches=%d err=%v", len(slow), calls, stretches, err)
	}
}

func TestPipelineDiscardsEarlierPCMOnInferenceFailure(t *testing.T) {
	failure := errors.New("GPU execution failed")
	calls := 0
	p := voicePipeline{
		vocab:     map[string]int64{"a": 1},
		voice:     make([]float32, bucketSize*styleWidth),
		phonemize: func(string) (string, error) { return "a", nil },
		infer: func(context.Context, []int64, []float32, int) ([]float32, []int64, error) {
			calls++
			if calls == 2 {
				return nil, nil, failure
			}
			wave := make([]float32, waveformSize)
			wave[0] = 0.1
			frames := make([]int64, bucketSize)
			frames[1] = 1
			return wave, frames, nil
		},
	}
	pcm, err := p.synthesize(context.Background(), "one. two.", false)
	if pcm != nil || !errors.Is(err, failure) || calls != 2 {
		t.Fatalf("partial inference failure: samples=%d calls=%d err=%v", len(pcm), calls, err)
	}
}

func TestPipelineDiscardsPCMWhenCancelledBetweenClauses(t *testing.T) {
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	calls := 0
	p := voicePipeline{
		vocab:     map[string]int64{"a": 1},
		voice:     make([]float32, bucketSize*styleWidth),
		phonemize: func(string) (string, error) { return "a", nil },
		infer: func(context.Context, []int64, []float32, int) ([]float32, []int64, error) {
			calls++
			cancel()
			wave := make([]float32, waveformSize)
			wave[0] = 0.1
			frames := make([]int64, bucketSize)
			frames[1] = 1
			return wave, frames, nil
		},
	}
	pcm, err := p.synthesize(ctx, "one. two.", false)
	if pcm != nil || !errors.Is(err, context.Canceled) || calls != 1 {
		t.Fatalf("cancelled synthesis: samples=%d calls=%d err=%v", len(pcm), calls, err)
	}
}

func TestSyllabicN(t *testing.T) {
	phones := "ʔn\u0329"
	calls := 0
	p := voicePipeline{
		vocab:     map[string]int64{"ʔ": 148, "ə": 83, "n": 56},
		voice:     make([]float32, bucketSize*styleWidth),
		phonemize: func(string) (string, error) { return phones, nil },
		infer: func(_ context.Context, ids []int64, _ []float32, n int) ([]float32, []int64, error) {
			calls++
			if n != 5 || ids[1] != 148 || ids[2] != 83 || ids[3] != 56 {
				t.Fatal(ids[:n])
			}
			return nil, nil, context.Canceled
		},
	}
	if _, err := p.synthesize(t.Context(), "Certain.", false); !errors.Is(err, context.Canceled) || calls != 1 {
		t.Fatal(err, calls)
	}
	for _, phones = range []string{"\u0329", "n\u0329\u0329", "ʔ\u0329"} {
		if _, err := p.synthesize(t.Context(), "test", false); err == nil || calls != 1 {
			t.Fatal(phones, err, calls)
		}
	}
}

func TestRawWaveformToPCM(t *testing.T) {
	wave := make([]float32, waveformSize)
	frames := make([]int64, bucketSize)
	frames[1] = 2
	for _, peak := range []float32{0.5, 1, 1.1005859375} {
		wave[0], wave[1], wave[2] = -peak, peak/2, peak
		chunk, err := trimWaveform(wave, frames)
		if err != nil {
			t.Fatal(err)
		}
		pcm, err := encodePCM(chunk)
		want := int16(math.Round(32767 * min(float64(peak), 1)))
		if err != nil || len(pcm) < 3 || pcm[0] != -want || pcm[2] != want || pcm[1] != int16(math.Round(float64(min(peak, 1))*32767/2)) {
			t.Fatalf("peak %v did not preserve relative levels: %v", peak, err)
		}
	}
	for _, v := range []float64{math.NaN(), math.Inf(1), math.Inf(-1)} {
		wave[len(wave)-1] = float32(v)
		if pcm, err := trimWaveform(wave, frames); err == nil || pcm != nil {
			t.Fatal("accepted invalid padding")
		}
	}
	clear(wave)
	if pcm, err := trimWaveform(wave, frames); err == nil || pcm != nil {
		t.Fatal("accepted silence")
	}
}

func TestOneGainAcrossSpeechChunks(t *testing.T) {
	calls := 0
	p := voicePipeline{vocab: map[string]int64{"a": 1}, voice: make([]float32, bucketSize*styleWidth),
		phonemize: func(string) (string, error) { return "a", nil },
		infer: func(context.Context, []int64, []float32, int) ([]float32, []int64, error) {
			calls++
			w := make([]float32, waveformSize)
			d := make([]int64, bucketSize)
			d[1] = 1
			w[0] = 0.625
			if calls == 2 {
				w[1] = -1.25
			}
			return w, d, nil
		}}
	pcm, err := p.synthesize(t.Context(), "First. Second.", false)
	second := 1 + SampleRate*15/100
	if err != nil || calls != 2 || len(pcm) <= second+1 || pcm[0] != 16384 || pcm[second] != pcm[0] || pcm[second+1] != -32767 {
		t.Fatalf("gain changed between chunks: %d calls, %d samples, %v", calls, len(pcm), err)
	}
}
