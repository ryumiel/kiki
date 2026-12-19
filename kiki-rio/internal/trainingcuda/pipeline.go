// Package trainingcuda prepares and synthesizes Windows Training role speech.
package trainingcuda

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"strings"
)

const (
	SampleRate    = 24000
	bucketSize    = 96
	styleWidth    = 256
	waveformSize  = 108000
	maxFrames     = 200
	maxTextBytes  = 4096
	maxPCMSamples = SampleRate * 120
)

var errDurationCap = errors.New("utterance reaches the model duration limit")

type voicePipeline struct {
	vocab     map[string]int64
	voice     []float32
	phonemize func(string) (string, error)
	infer     func(context.Context, []int64, []float32, int) ([]float32, []int64, error)
	stretch   func([]int16) ([]int16, error)
}

func readVocab(data []byte) (map[string]int64, error) {
	var tokenizer struct {
		Model struct {
			Vocab map[string]int64 `json:"vocab"`
		} `json:"model"`
	}
	if err := json.Unmarshal(data, &tokenizer); err != nil {
		return nil, err
	}
	if boundary, ok := tokenizer.Model.Vocab["$"]; !ok || boundary != 0 {
		return nil, errors.New("tokenizer is missing the expected boundary token")
	}
	return tokenizer.Model.Vocab, nil
}

func (p *voicePipeline) synthesize(ctx context.Context, text string, slow bool) ([]int16, error) {
	text = strings.TrimSpace(text)
	if len(text) == 0 || len(text) > maxTextBytes || strings.ContainsRune(text, 0) {
		return nil, errors.New("invalid Training speech text length or encoding")
	}
	var audio []float32
	for len(text) > 0 {
		end := sentenceEnd(text)
		var err error
		audio, err = p.appendChunk(ctx, audio, text[:end])
		if err != nil {
			return nil, err
		}
		text = strings.TrimSpace(text[end:])
	}
	pcm, err := encodePCM(audio)
	if err != nil {
		return nil, err
	}
	if slow {
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		var err error
		pcm, err = p.stretch(pcm)
		if err != nil {
			return nil, fmt.Errorf("slow repeat: %w", err)
		}
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	return pcm, nil
}

func sentenceEnd(text string) int {
	for i := 0; i+1 < len(text); i++ {
		if strings.ContainsRune(".!?", rune(text[i])) && strings.ContainsRune(" \t\r\n", rune(text[i+1])) {
			return i + 1
		}
	}
	return len(text)
}

func (p *voicePipeline) appendChunk(ctx context.Context, dst []float32, text string) ([]float32, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	ipa, err := p.phonemize(text)
	if err != nil {
		return nil, fmt.Errorf("English phonemization: %w", err)
	}
	// The pinned English vocabulary has schwa and n, but no syllabic
	// diacritic. Preserve the syllable in eSpeak's n̩ as a vowel plus n.
	ipa = strings.ReplaceAll(ipa, "n\u0329", "ən")
	var ids [bucketSize]int64
	count := 0
	for _, phone := range ipa {
		if count == bucketSize-2 {
			return p.appendSplit(ctx, dst, text)
		}
		id, ok := p.vocab[string(phone)]
		if !ok || id == 0 {
			return nil, fmt.Errorf("unmapped Kokoro phoneme %q", phone)
		}
		count++
		ids[count] = id
	}
	if count == 0 {
		return nil, errors.New("no tokens for Training speech chunk")
	}
	start := count * styleWidth
	waveform, durations, err := p.infer(ctx, ids[:], p.voice[start:start+styleWidth], count+2)
	if err != nil {
		return nil, fmt.Errorf("CUDA synthesis: %w", err)
	}
	chunk, err := trimWaveform(waveform, durations)
	if errors.Is(err, errDurationCap) {
		return p.appendSplit(ctx, dst, text)
	}
	if err != nil {
		return nil, fmt.Errorf("CUDA output: %w", err)
	}
	if len(dst)+len(chunk) > maxPCMSamples {
		return nil, errors.New("Training speech exceeds the audio limit")
	}
	return append(dst, chunk...), nil
}

func (p *voicePipeline) appendSplit(ctx context.Context, dst []float32, text string) ([]float32, error) {
	words := strings.Fields(text)
	if len(words) < 2 {
		return nil, errors.New("unsplittable Training speech chunk exceeds the model limit")
	}
	middle := len(words) / 2
	pcm, err := p.appendChunk(ctx, dst, strings.Join(words[:middle], " "))
	if err != nil {
		return nil, err
	}
	return p.appendChunk(ctx, pcm, strings.Join(words[middle:], " "))
}

func trimWaveform(waveform []float32, durations []int64) ([]float32, error) {
	if len(waveform) != waveformSize || len(durations) != bucketSize {
		return nil, errors.New("incorrect model output size")
	}
	var frames int64
	for _, n := range durations {
		if n < 0 || n > maxFrames {
			return nil, errors.New("invalid model duration")
		}
		frames += n
	}
	if frames >= maxFrames {
		return nil, errDurationCap
	}
	lastAudible := -1
	for i, sample := range waveform {
		peak := math.Abs(float64(sample))
		if math.IsNaN(peak) || math.IsInf(peak, 0) {
			return nil, errors.New("invalid waveform sample")
		}
		if peak > 0.01 {
			lastAudible = i
		}
	}
	if frames == 0 || lastAudible < 0 {
		return nil, errors.New("silence from model")
	}
	end := min(len(waveform), lastAudible+1+SampleRate*15/100)
	for i := range waveform[:end] {
		// Fade only the final sub-threshold padding, never the spoken tail.
		if fade := min(120, end-lastAudible-1); fade > 1 && i >= end-fade {
			waveform[i] *= float32(end-1-i) / float32(fade-1)
		}
	}
	return waveform[:end], nil
}

// b96 produces raw float samples. Use one gain for every validated
// chunk in the utterance to preserve relative levels across boundaries.
func encodePCM(audio []float32) ([]int16, error) {
	divisor := 1.0
	for _, sample := range audio {
		divisor = max(divisor, math.Abs(float64(sample)))
	}
	pcm := make([]int16, len(audio))
	for i, sample := range audio {
		scaled := float64(sample) / divisor
		if math.IsNaN(scaled) || math.Abs(scaled) > 1 {
			return nil, errors.New("invalid PCM sample")
		}
		pcm[i] = int16(math.Round(scaled * 32767))
	}
	return pcm, nil
}
