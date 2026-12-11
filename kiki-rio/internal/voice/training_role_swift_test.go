package voice

import (
	"bytes"
	"context"
	"errors"
	"strings"
	"sync"
	"testing"
	"testing/synctest"
	"time"
)

// A blocked native call models a GPU dispatch that cannot be preempted.
type gatedSwiftSession struct {
	entered chan string
	drain   chan struct{}
	closed  chan struct{}
}

func (s *gatedSwiftSession) synthesize(phrase string, slow bool, maxBytes int) ([]byte, error) {
	s.entered <- phrase
	<-s.drain
	return []byte(phrase), nil
}
func (s *gatedSwiftSession) close() { close(s.closed) }

func TestSwiftRoleRetirement(t *testing.T) {
	synctest.Test(t, testSwiftRoleRetirement)
}

func testSwiftRoleRetirement(t *testing.T) {
	// Keep the lease wait inside this test clock.
	original := swiftRoleLease
	swiftRoleLease = make(chan struct{}, 1)
	defer func() { swiftRoleLease = original }()
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	session := &gatedSwiftSession{make(chan string, 8), make(chan struct{}), make(chan struct{})}
	voice, err := newSwiftRoleVoice(ctx, func() (swiftSpeechSession, error) { return session, nil })
	if err != nil {
		t.Fatal(err)
	}
	defer voice.Close()
	drain := sync.OnceFunc(func() { close(session.drain) })
	defer drain()
	active, cancelActive := context.WithCancel(ctx)
	defer cancelActive()
	reply := make(chan swiftSpeechResult, 1)
	go func() {
		pcm, err := voice.Synthesize(active, "retired", false)
		reply <- swiftSpeechResult{pcm, err}
	}()
	if phrase := awaitTestValue(t, ctx, session.entered); phrase != "retired" {
		t.Fatal(phrase)
	}
	wait, stop := context.WithTimeout(ctx, 10*time.Millisecond)
	defer stop()
	if pcm, err := voice.Synthesize(wait, "waiting", false); pcm != nil || !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("waiting call returned %q, %v", pcm, err)
	}
	cancelActive()
	if got := awaitTestValue(t, ctx, reply); got.pcm != nil || !errors.Is(got.err, context.Canceled) {
		t.Fatalf("active call returned %q, %v", got.pcm, got.err)
	}
	var closers sync.WaitGroup
	for range 4 {
		closers.Go(voice.Close)
	}
	<-voice.(*swiftRoleVoice).retired
	if pcm, err := voice.Synthesize(ctx, "late", false); pcm != nil || err == nil {
		t.Fatalf("closed voice returned %q, %v", pcm, err)
	}
	next := &gatedSwiftSession{make(chan string, 1), session.drain, make(chan struct{})}
	openNext := func() (swiftSpeechSession, error) {
		select {
		case <-session.closed:
			return next, nil
		default:
			t.Error("new model opened while old model was active")
			return nil, errTrainingVoice
		}
	}
	bounded, stopSetup := context.WithTimeout(ctx, 10*time.Millisecond)
	defer stopSetup()
	if v, err := newSwiftRoleVoice(bounded, openNext); v != nil || !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("successor setup while draining returned %v, %v", v, err)
	}
	drain()
	fresh, err := newSwiftRoleVoice(ctx, openNext)
	if err != nil {
		t.Fatal(err)
	}
	defer fresh.Close()
	closers.Wait()
	if len(session.entered) != 0 {
		t.Fatal("old session dispatched a queued or late call")
	}
	if pcm, err := fresh.Synthesize(ctx, "next", true); err != nil || !bytes.Equal(pcm, []byte("next")) {
		t.Fatalf("successor returned %q, %v", pcm, err)
	}
}

func TestSwiftRoleInvalidPhrase(t *testing.T) {
	v := &swiftRoleVoice{}
	for _, phrase := range []string{" ", "hello\x00world", "\xff", strings.Repeat("a", 1601)} {
		if pcm, err := v.Synthesize(t.Context(), phrase, false); pcm != nil || err == nil {
			t.Fatal("invalid phrase accepted")
		}
	}
}

func TestSwiftRoleDiscardsModelLoadedAfterSetupCanceled(t *testing.T) {
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	retired := &gatedSwiftSession{closed: make(chan struct{})}
	voice, err := newSwiftRoleVoice(ctx, func() (swiftSpeechSession, error) {
		cancel()
		return retired, nil
	})
	if voice != nil || !errors.Is(err, context.Canceled) {
		t.Fatalf("expired setup returned %v, %v", voice, err)
	}
	select {
	case <-retired.closed:
	default:
		t.Fatal("discarded model was not released")
	}
}

func TestSwiftRoleSetupCanRetryAfterMissingBackend(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), time.Second)
	defer cancel()
	if voice, err := newSwiftRoleVoice(ctx, func() (swiftSpeechSession, error) { return nil, errTrainingVoice }); voice != nil || !errors.Is(err, errTrainingVoice) {
		t.Fatalf("failed setup returned %v, %v", voice, err)
	}
	voice, err := newSwiftRoleVoice(ctx, func() (swiftSpeechSession, error) {
		return &gatedSwiftSession{closed: make(chan struct{})}, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	voice.Close()
}

type swiftChunkFunc func(string, bool, int) ([]byte, error)

func (f swiftChunkFunc) synthesize(text string, slow bool, maxBytes int) ([]byte, error) {
	return f(text, slow, maxBytes)
}
func (swiftChunkFunc) close() {}

func TestSwiftRolePlainSpeech(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), time.Second)
	defer cancel()
	session := swiftChunkFunc(func(text string, slow bool, maxBytes int) ([]byte, error) {
		if strings.ContainsAny(text, "[]") || !strings.Contains(text, "café") || !strings.Contains(text, "360.2") {
			t.Errorf("unexpected plain speech %q", text)
		}
		return []byte{1, 0}, nil
	})
	role, err := newSwiftRoleVoice(ctx, func() (swiftSpeechSession, error) { return session, nil })
	if err != nil {
		t.Fatal(err)
	}
	defer role.Close()
	if _, err := role.Synthesize(ctx, "Call [café] on 360.2.", false); err != nil {
		t.Fatal(err)
	}
}

func TestSwiftRoleContextSplitsWithinOneOutput(t *testing.T) {
	v := &swiftRoleVoice{}
	var chunks []string
	session := swiftChunkFunc(func(text string, slow bool, maxBytes int) ([]byte, error) {
		if !slow || maxBytes != maxRolePCM-2*len(chunks) {
			t.Fatalf("chunk %q slow=%t, has %d bytes remaining", text, slow, maxBytes)
		}
		if strings.Contains(text, " ") {
			return nil, errSwiftContextLength
		}
		chunks = append(chunks, text)
		return []byte{byte(len(chunks)), 0}, nil
	})
	pcm, err := v.synthesizeChunks(session, swiftSpeechRequest{ctx: t.Context(), phrase: "one two three", slow: true})
	if err != nil || strings.Join(chunks, " ") != "one two three" || !bytes.Equal(pcm, []byte{1, 0, 2, 0, 3, 0}) {
		t.Fatalf("chunks %v, PCM %v, error %v", chunks, pcm, err)
	}
}

func TestSwiftRoleDiscardsPartialChunks(t *testing.T) {
	for _, reason := range []string{"cap", "cancel", "retire"} {
		t.Run(reason, func(t *testing.T) {
			v := &swiftRoleVoice{retired: make(chan struct{})}
			ctx, cancel := context.WithCancel(t.Context())
			defer cancel()
			session := swiftChunkFunc(func(text string, slow bool, maxBytes int) ([]byte, error) {
				switch text {
				case "one two":
					return nil, errSwiftContextLength
				case "one":
					switch reason {
					case "cap":
						return make([]byte, maxBytes), nil
					case "cancel":
						cancel()
					case "retire":
						close(v.retired)
					}
				default:
					t.Fatalf("processed %q after %s", text, reason)
				}
				return []byte{1, 0}, nil
			})
			pcm, err := v.synthesizeChunks(session, swiftSpeechRequest{ctx: ctx, phrase: "one two"})
			if pcm != nil || err == nil {
				t.Fatalf("returned %d partial bytes, error %v", len(pcm), err)
			}
		})
	}
}
