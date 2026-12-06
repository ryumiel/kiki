//go:build darwin && arm64 && cgo

package voice

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

// The observer runs on the backend worker. entered and returned delimit the
// worker call independently of the Go request's lifetime.
type observedSwiftSession struct {
	swiftSpeechSession
	entered, returned chan struct{}
	hold              <-chan struct{}
	calls             atomic.Int32
	nativeDuration    atomic.Int64
}

func (s *observedSwiftSession) synthesize(text string, slow bool, maxBytes int) ([]byte, error) {
	first := s.calls.Add(1) == 1
	if first {
		close(s.entered)
		defer close(s.returned)
	}
	started := time.Now()
	pcm, err := s.swiftSpeechSession.synthesize(text, slow, maxBytes)
	if first {
		s.nativeDuration.Store(int64(time.Since(started)))
	}
	if s.hold != nil {
		<-s.hold
	}
	return pcm, err
}

func requireSwiftQualification(t *testing.T) {
	t.Helper()
	if os.Getenv("KIKI_TRAINING_SWIFT_QUALIFY") != "1" {
		t.Skip("set KIKI_TRAINING_SWIFT_QUALIFY=1 with the packaged Swift Training runtime")
	}
}

func qualifyingSwiftOpener(t *testing.T) (func(context.Context) (trainingRoleVoice, error), *observedSwiftSession) {
	t.Helper()
	requireSwiftQualification(t)
	root := os.Getenv("RIO_TRAINING_SWIFT_DIR")
	if root == "" {
		exe, err := os.Executable()
		if err != nil {
			t.Fatal(err)
		}
		root = filepath.Dir(exe)
	}
	probe := &observedSwiftSession{entered: make(chan struct{}), returned: make(chan struct{})}
	return func(ctx context.Context) (trainingRoleVoice, error) {
		return newSwiftRoleVoice(ctx, func() (swiftSpeechSession, error) {
			session, err := loadSwiftSpeech(root)
			if err != nil {
				return nil, err
			}
			probe.swiftSpeechSession = session
			return probe, nil
		})
	}, probe
}

func awaitSwiftCall(t *testing.T, ctx context.Context, probe *observedSwiftSession) {
	t.Helper()
	select {
	case <-probe.entered:
	case <-ctx.Done():
		t.Fatal("worker did not enter the native call")
	}
	// Let the worker cross the Go/C boundary and begin inference.
	select {
	case <-time.After(50 * time.Millisecond):
	case <-probe.returned:
		t.Fatal("native inference completed before cancellation could be exercised")
	}
}

func TestSwiftTrainingConcurrentShutdown(t *testing.T) {
	open, probe := qualifyingSwiftOpener(t)
	ctx, stop := context.WithTimeout(t.Context(), time.Minute)
	defer stop()
	voice, err := open(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer voice.Close()
	type result struct {
		pcm []byte
		err error
	}
	call := func(ctx context.Context) <-chan result {
		ch := make(chan result, 1)
		go func() {
			pcm, err := voice.Synthesize(ctx, trainingLessonClearance, false)
			ch <- result{pcm, err}
		}()
		return ch
	}
	expectDiscard := func(ch <-chan result, want error) {
		t.Helper()
		select {
		case got := <-ch:
			if !errors.Is(got.err, want) || len(got.pcm) != 0 {
				t.Fatalf("canceled request returned %d PCM bytes, error %v", len(got.pcm), got.err)
			}
		case <-ctx.Done():
			t.Fatal("canceled request did not return")
		}
	}
	activeCtx, cancelActive := context.WithCancel(ctx)
	defer cancelActive()
	active := call(activeCtx)
	awaitSwiftCall(t, ctx, probe)
	waitCtx, cancelWait := context.WithTimeout(ctx, 20*time.Millisecond)
	defer cancelWait()
	waiting := call(waitCtx)
	expectDiscard(waiting, context.DeadlineExceeded)
	cancelAt := time.Now()
	cancelActive()
	expectDiscard(active, context.Canceled)
	select {
	case <-probe.returned:
		t.Fatal("canceled caller did not return before native inference completed")
	default:
	}
	t.Logf("active cancellation returned in %v; queued deadline expired during the same native call", time.Since(cancelAt))
	pending := []<-chan result{call(ctx), call(ctx), call(ctx)}
	var closers sync.WaitGroup
	for range 4 {
		closers.Go(func() {
			voice.Close()
			select {
			case <-probe.returned:
			default:
				t.Error("Close returned before the native call drained")
			}
		})
	}
	for _, ch := range pending {
		expectDiscard(ch, errTrainingVoice)
	}
	closers.Wait()
	expectDiscard(call(ctx), errTrainingVoice)
	if n := probe.calls.Load(); n != 1 {
		t.Fatalf("dispatched %d native calls with one active request", n)
	}
	t.Logf("four concurrent Close calls finished %v after cancellation", time.Since(cancelAt))
}

func TestSwiftTrainingSimultaneousSpeeds(t *testing.T) {
	requireSwiftQualification(t)
	ctx, cancel := context.WithTimeout(t.Context(), time.Minute)
	defer cancel()
	voice, err := openTrainingRoleVoice(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer voice.Close()
	start := make(chan struct{})
	var calls sync.WaitGroup
	var samples [2]int
	for i, slow := range []bool{false, true} {
		calls.Go(func() {
			<-start
			pcm, err := voice.Synthesize(ctx, trainingLessonClearance, slow)
			if err != nil {
				t.Errorf("slow=%t: %v", slow, err)
			}
			samples[i] = len(pcm) / 2
		})
	}
	close(start)
	calls.Wait()
	if samples[0] == 0 || samples[1] <= samples[0] {
		t.Fatalf("concurrent normal/slow request results: %v samples", samples)
	}
	t.Logf("simultaneous normal/slow requests returned %v samples", samples)
}

// Three clearances exceed Kokoro v0.2.1's 510-token context while fitting
// in Training's 60 seconds of PCM. A truncated first chunk would also be
// nonempty audio; compare against a complete single clearance.
func TestSwiftTrainingLongDialogue(t *testing.T) {
	open, probe := qualifyingSwiftOpener(t)
	voice, err := open(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer voice.Close()
	single, err := voice.Synthesize(t.Context(), trainingLessonClearance, false)
	if err != nil {
		t.Fatal(err)
	}
	long := strings.Join([]string{trainingLessonClearance, trainingLessonClearance, trainingLessonClearance}, " ")
	full, err := voice.Synthesize(t.Context(), long, false)
	if err != nil {
		t.Fatal(err)
	}
	if n := probe.calls.Load(); n < 4 {
		t.Fatalf("long dialogue did not split at the native context limit: %d total calls including reference", n)
	}
	if len(full) < 5*len(single)/2 || len(full) > maxRolePCM {
		t.Fatalf("three clearances: got %d samples, one clearance: %d", len(full)/2, len(single)/2)
	}
	t.Logf("three consecutive clearances: %d samples, %.3fs at 24 kHz", len(full)/2, float64(len(full))/48000)
}

func TestSwiftTrainingEndStart(t *testing.T) {
	openObserved, probe := qualifyingSwiftOpener(t)
	// Hold the retiring worker until the successor reaches the production
	// retirement wait, retaining the native model and discarding old audio.
	release := make(chan struct{})
	var releaseOnce sync.Once
	releaseWorker := func() { releaseOnce.Do(func() { close(release) }) }
	defer releaseWorker()
	probe.hold = release
	cues := make(chan roleCue)
	pendingWait := make(chan struct{})
	var waitCount atomic.Int32
	first := true
	f := newRealtimeTransportFixture(t, nil, nil, func(cfg *serviceConfig) {
		cfg.roleCues = cues
		waitRole := trainingRoleDrainWait()
		if waitRole == nil {
			t.Fatal("production Training service did not enable Swift retirement waiting")
		}
		cfg.waitRole = func(ctx context.Context) (func(), error) {
			if waitCount.Add(1) == 2 {
				close(pendingWait)
			}
			return waitRole(ctx)
		}
		cfg.openRole = func(ctx context.Context) (trainingRoleVoice, error) {
			if first {
				first = false
				return openObserved(ctx)
			}
			return openTrainingRoleVoice(ctx)
		}
	}, realtimeTestTransport{training: true, timeout: 2 * time.Minute})
	p := realPeer(t, f.ln)
	deadline, _ := f.ctx.Deadline()
	if err := p.c.SetDeadline(deadline); err != nil {
		t.Fatal(err)
	}
	op := beginOperation(p)
	// Transcription is the fixture's loopback socket. Tower generation and
	// ordered publication use the same Training service as the Rio listener.
	firstWire := <-f.peers
	defer firstWire.CloseNow()
	cues <- roleCue{operationID: op.(string), phrase: trainingLessonClearance}
	awaitSwiftCall(t, f.ctx, probe)
	endAt := time.Now()
	p.send(object{"type": "end", "request_id": 4, "operation_id": op})
	p.send(object{"type": "start", "request_id": 5})
	p.reply(4)
	p.status(nil, false, false)
	select {
	case <-pendingWait:
	case <-f.ctx.Done():
		t.Fatal("successor did not reach the Swift retirement wait")
	}
	select {
	case <-probe.returned:
		t.Fatal("retired Swift worker returned before the wait was released")
	default:
	}
	controlledHold := time.Since(endAt)
	releaseWorker()
	fresh := p.reply(5)["operation_id"]
	if fresh == nil || fresh == op {
		t.Fatal("Start did not allocate a fresh operation")
	}
	p.status(fresh, false, false)
	secondWire := <-f.peers
	defer secondWire.CloseNow()
	t.Logf("native inference %v; controlled hold after End %v; fresh operation after End %v", time.Duration(probe.nativeDuration.Load()), controlledHold, time.Since(endAt))
	var counts [2]int
	for i, slow := range []bool{false, true} {
		start := time.Now()
		cues <- roleCue{operationID: fresh.(string), epoch: 1, phrase: trainingLessonClearance, slow: slow}
		p.status(fresh, false, true)
		samples, output := readSwiftClearance(t, p, fresh)
		counts[i] = samples
		t.Logf("Fallon clearance slow=%t: %d samples (%.3fs at 24 kHz), %v to TCP output_done", slow, samples, float64(samples)/24000, time.Since(start))
		p.send(object{"type": "playback", "operation_id": fresh, "output_id": output, "played_samples": samples, "state": "complete"})
		p.status(fresh, false, false)
	}
	if counts[1] <= counts[0] {
		t.Fatalf("slow repeat has %d samples, normal has %d", counts[1], counts[0])
	}
	p.send(object{"type": "end", "request_id": 6, "operation_id": fresh})
	p.reply(6)
	p.status(nil, false, false)
}

func readSwiftClearance(t *testing.T, p peer, operation any) (int, any) {
	t.Helper()
	var samples int
	var nonzero, transcript bool
	var output any
	for {
		line, err := readLine(p.r)
		if err != nil {
			t.Fatal(err)
		}
		var event object
		if err := json.Unmarshal(line, &event); err != nil {
			t.Fatal(err)
		}
		if event["operation_id"] != operation {
			t.Fatalf("stale %v for operation %v", event["type"], event["operation_id"])
		}
		switch event["type"] {
		case "output_audio":
			if output == nil {
				output = event["output_id"]
			}
			pcm, err := base64.StdEncoding.Strict().DecodeString(event["pcm_base64"].(string))
			if err != nil || len(pcm) == 0 || len(pcm)%2 != 0 || event["start_sample"] != float64(samples) || event["output_id"] != output {
				t.Fatalf("invalid PCM frame at sample %d", samples)
			}
			nonzero = nonzero || len(bytes.Trim(pcm, "\x00")) > 0
			samples += len(pcm) / 2
		case "transcript":
			if transcript || event["role"] != "tower" || event["text"] != trainingLessonClearance {
				t.Fatal("unexpected Training transcript")
			}
			transcript = true
		case "output_done":
			if !nonzero || !transcript || event["output_id"] != output || event["final_samples"] != float64(samples) {
				t.Fatalf("incomplete tower output at %d samples", samples)
			}
			return samples, output
		default:
			t.Fatalf("unexpected %v during tower output", event["type"])
		}
	}
}
