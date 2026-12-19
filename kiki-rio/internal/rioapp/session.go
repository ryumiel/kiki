// Package rioapp assembles the standalone, supervised and managed Rio sessions.
package rioapp

import (
	"context"
	"errors"
	"log"
	"net"
	"os"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/runloop"
	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

func serve(ctx context.Context, ln net.Listener, provider voice.Provider) error {
	defer provider.Close()
	// A managed listener may already have LAN workers. Until Run takes
	// ownership, startup failures must retire them here.
	transport, err := provider.Transport(ctx, ln)
	if err != nil {
		return errors.Join(err, ln.Close())
	}
	var registry *memory.Registry
	if policy, enabled := transport.MemoryPolicy(); enabled {
		registry, err = memory.Open(ctx, os.Getenv("KIKI_RIO_MEMORY_SOURCES"), policy)
		if err != nil {
			return errors.Join(err, ln.Close())
		}
		if registry != nil && len(registry.Overlaps) > 0 {
			log.Printf("warning: memory sources share material %v", registry.Overlaps)
		}
	}
	transport.BindMemory(registry)
	return runloop.Run(ctx, transport)
}

func Serve(ctx context.Context, ln net.Listener, respond voice.Responder) error {
	return serve(ctx, ln, voice.Deterministic(respond, nil))
}

func ServeManaged(ctx context.Context, ln net.Listener, respond voice.Responder, lifecycle voice.Lifecycle) error {
	return serve(ctx, ln, voice.Deterministic(respond, &lifecycle))
}

func ServeOpenAI(ctx context.Context, ln net.Listener, path string) error {
	return serve(ctx, ln, voice.OpenAI(path, nil))
}

func ServeManagedOpenAI(ctx context.Context, ln net.Listener, path string, lifecycle voice.Lifecycle) error {
	return serve(ctx, ln, voice.OpenAI(path, &lifecycle))
}

func ServeGrok(ctx context.Context, ln net.Listener, key string) error {
	return serve(ctx, ln, voice.Grok(key, nil))
}

func ServeManagedGrok(ctx context.Context, ln net.Listener, key string, lifecycle voice.Lifecycle) error {
	return serve(ctx, ln, voice.Grok(key, &lifecycle))
}

func ServeSupervisedRelayGrok(ctx context.Context, ln net.Listener, key string, diagnostics bool) error {
	provider, err := voice.SupervisedRelayGrok(key, diagnostics)
	if err != nil {
		return errors.Join(err, ln.Close())
	}
	return serve(ctx, ln, provider)
}

func ServeSupervisedRelayOpenAI(ctx context.Context, ln net.Listener, path string, diagnostics bool) error {
	return serve(ctx, ln, voice.SupervisedRelayOpenAI(path, diagnostics))
}
