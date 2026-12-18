package voice

import (
	"context"
	"net"
	"os"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/runloop"
)

// Package fixtures inject unexported hooks and registry snapshots directly.
func serveVoice(ctx context.Context, ln net.Listener, cfg serviceConfig) error {
	transport, err := (Provider{config: cfg}).Transport(ctx, ln)
	if err != nil {
		return err
	}
	if policy, enabled := transport.MemoryPolicy(); enabled {
		registry := cfg.fixtureMemory
		if registry == nil {
			registry, err = memory.Open(ctx, os.Getenv("KIKI_RIO_MEMORY_SOURCES"), policy)
			if err != nil {
				return err
			}
		}
		transport.BindMemory(registry)
		if cfg.fixtureMemory != nil {
			// Injected snapshots represent an already running session.
			transport.startupCheck = nil
		}
	}
	return runloop.Run(ctx, transport)
}

func Serve(ctx context.Context, ln net.Listener, respond Responder) error {
	return serveVoice(ctx, ln, Deterministic(respond, nil).config)
}

func ServeManaged(ctx context.Context, ln net.Listener, respond Responder, lifecycle Lifecycle) error {
	return serveVoice(ctx, ln, Deterministic(respond, &lifecycle).config)
}

func serveGrok(ctx context.Context, ln net.Listener, key string, options grokOptions, compose func(grokSetup) serviceConfig) error {
	p := grokProvider(key, options, compose)
	defer p.Close()
	return serveVoice(ctx, ln, p.config)
}
