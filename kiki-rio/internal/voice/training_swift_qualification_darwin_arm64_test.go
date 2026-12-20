//go:build darwin && arm64 && cgo

package voice

import (
	"bytes"
	"context"
	"errors"
	"os"
	"os/exec"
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
	returned       chan struct{}
	entered        *os.File
	gate           *os.File
	completed      atomic.Bool
	calls          atomic.Int32
	nativeDuration atomic.Int64
}

func (s *observedSwiftSession) synthesize(text string, slow bool, maxBytes int) ([]byte, error) {
	first := s.calls.Add(1) == 1
	if first {
		defer close(s.returned)
	}
	started := time.Now()
	pcm, err := s.swiftSpeechSession.synthesize(text, slow, maxBytes)
	if first {
		s.nativeDuration.Store(int64(time.Since(started)))
	}
	if first {
		s.completed.Store(err == nil && len(pcm) > 0)
	}
	return pcm, err
}

func requireSwiftQualification(t *testing.T) {
	t.Helper()
	if os.Getenv("KIKI_TRAINING_SWIFT_QUALIFY") != "1" {
		t.Skip("set KIKI_TRAINING_SWIFT_QUALIFY=1 with the packaged Swift Training runtime")
	}
}

func TestSwiftTrainingRoleVoices(t *testing.T) {
	requireSwiftQualification(t)
	synthesize := func(instructor bool) []byte {
		t.Helper()
		ctx := context.WithValue(t.Context(), instructorVoiceKey{}, instructor)
		voice, err := openSwiftRoleVoice(ctx)
		if err != nil {
			t.Fatal(err)
		}
		defer voice.Close()
		pcm, err := voice.Synthesize(ctx, "Gunfighter One One, runway three one left.", false)
		if err != nil || len(pcm) == 0 {
			t.Fatalf("role synthesis: %d bytes, %v", len(pcm), err)
		}
		return pcm
	}
	if bytes.Equal(synthesize(false), synthesize(true)) {
		t.Fatal("Tower and Instructor returned identical audio")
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
	reader, writer, err := os.Pipe()
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { reader.Close(); writer.Close() })
	probe := &observedSwiftSession{entered: reader, returned: make(chan struct{})}
	return func(ctx context.Context) (trainingRoleVoice, error) {
		return newSwiftRoleVoice(ctx, func() (swiftSpeechSession, error) {
			session, err := loadSwiftSpeech(root)
			if err != nil {
				return nil, err
			}
			session.(*nativeSwiftSpeech).entry = writer
			session.(*nativeSwiftSpeech).gate = probe.gate
			probe.swiftSpeechSession = session
			return probe, nil
		})
	}, probe
}

func awaitSwiftCall(t *testing.T, ctx context.Context, probe *observedSwiftSession) {
	t.Helper()
	deadline, ok := ctx.Deadline()
	if !ok {
		t.Fatal("missing qualification deadline")
	}
	if err := probe.entered.SetReadDeadline(deadline); err != nil {
		t.Fatal(err)
	}
	var signal [1]byte
	if _, err := probe.entered.Read(signal[:]); err != nil || signal[0] != 'S' {
		t.Fatalf("native entry: %q %v", signal, err)
	}
}

// The queued request inherits this deadline before the worker is released.
// Arm it when Synthesize subscribes, then expire it explicitly.
type queuedSwiftDeadline struct {
	context.Context
	armed, expired chan struct{}
	at             time.Time
	once           sync.Once
}

func (d *queuedSwiftDeadline) Deadline() (time.Time, bool) { return d.at, true }
func (d *queuedSwiftDeadline) Done() <-chan struct{} {
	d.once.Do(func() { close(d.armed) })
	return d.expired
}
func (d *queuedSwiftDeadline) Err() error {
	select {
	case <-d.expired:
		return context.DeadlineExceeded
	default:
		return nil
	}
}

func TestSwiftTrainingConcurrentShutdown(t *testing.T) {
	requireSwiftQualification(t)
	// A synchronous native call cannot be preempted by a Go context.
	// Bound the entire worker lifetime, including deferred Close, from its parent.
	const child = "KIKI_SWIFT_SHUTDOWN_CHILD"
	if os.Getenv(child) != "1" {
		exe, err := os.Executable()
		if err != nil {
			t.Fatal(err)
		}
		ctx, stop := context.WithTimeout(t.Context(), time.Minute)
		defer stop()
		cmd := exec.CommandContext(ctx, exe, "-test.run=^TestSwiftTrainingConcurrentShutdown$", "-test.v")
		cmd.Env = append(os.Environ(), child+"=1")
		out, err := cmd.CombinedOutput()
		if err != nil {
			t.Fatalf("Swift shutdown worker: %v (context %v)\n%s", err, ctx.Err(), out)
		}
		t.Logf("%s", out)
		return
	}
	open, probe := qualifyingSwiftOpener(t)
	// Even a fast native backend must not return to the serial worker
	// until the caller cancellations and retirement have been observed.
	gate, writer, err := os.Pipe()
	if err != nil {
		t.Fatal(err)
	}
	defer gate.Close()
	release := sync.OnceFunc(func() { _ = writer.Close() })
	probe.gate = gate
	ctx, stop := context.WithTimeout(t.Context(), time.Minute)
	defer stop()
	voice, err := open(ctx)
	if err != nil {
		release()
		t.Fatal(err)
	}
	defer voice.Close()
	defer release()
	type result struct {
		pcm []byte
		err error
	}
	call := func(ctx context.Context) <-chan result {
		ch := make(chan result, 1)
		go func() {
			pcm, err := voice.Synthesize(ctx, fixtureTrainingClearance, false)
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
	waitCtx := &queuedSwiftDeadline{Context: context.Background(), at: time.Now().Add(time.Second), armed: make(chan struct{}), expired: make(chan struct{})}
	waiting := call(waitCtx)
	select {
	case <-waitCtx.armed:
		close(waitCtx.expired)
	case <-ctx.Done():
		t.Fatal("queued synthesis did not subscribe to the deadline")
	}
	expectDiscard(waiting, context.DeadlineExceeded)
	cancelAt := time.Now()
	cancelActive()
	expectDiscard(active, context.Canceled)
	select {
	case <-probe.returned:
		t.Fatal("canceled caller did not return before the native worker drained")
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
	select {
	case <-voice.(*swiftRoleVoice).retired:
	case <-ctx.Done():
		t.Fatal("worker did not begin retirement")
	}
	release()
	closers.Wait()
	if !probe.completed.Load() {
		t.Fatal("native synthesis did not produce valid audio before returning")
	}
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
			pcm, err := voice.Synthesize(ctx, fixtureTrainingClearance, slow)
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
	single, err := voice.Synthesize(t.Context(), fixtureTrainingClearance, false)
	if err != nil {
		t.Fatal(err)
	}
	long := strings.Join([]string{fixtureTrainingClearance, fixtureTrainingClearance, fixtureTrainingClearance}, " ")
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
