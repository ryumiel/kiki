package trainingcuda

import (
	"context"
	"errors"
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
