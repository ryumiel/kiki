package rioapp

import (
	"context"
	"errors"
	"github.com/ryumiel/kiki/kiki-rio/internal/voicetest"
	"io"
	"net"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

func TestSupervisedRelayReconnectAndRetirement(t *testing.T) {
	t.Setenv("KIKI_RIO_MEMORY_SOURCES", "")
	t.Setenv("KIKI_RIO_DCS_PROFILE_OPTIONS", "")
	for name, serve := range map[string]func(context.Context, net.Listener, string, bool) error{
		"openai": ServeSupervisedRelayOpenAI, "grok": ServeSupervisedRelayGrok,
	} {
		t.Run(name, func(t *testing.T) {
			ln, err := net.Listen("tcp4", "127.0.0.1:0")
			if err != nil {
				t.Fatal(err)
			}
			defer ln.Close()
			pipe, launcher := io.Pipe()
			defer pipe.Close()
			defer launcher.Close()
			ctx, retire := voice.WithFrontendLifetime(t.Context(), pipe, func(net.Conn) bool { return true })
			defer retire()
			done := make(chan error, 1)
			go func() { done <- serve(voice.WithSupervisedRelay(ctx), ln, "", false) }()
			for i := 0; i < 2; i++ {
				conn, err := net.DialTimeout("tcp4", ln.Addr().String(), time.Second)
				if err != nil {
					t.Fatal(err)
				}
				defer conn.Close()
				if err := conn.SetDeadline(time.Now().Add(4 * time.Second)); err != nil {
					t.Fatal(err)
				}
				decoder := voicetest.Upgrade(t, conn)
				if err := decoder.Encode(map[string]any{"type": "hello", "request_id": 1, "version": 4}); err != nil {
					t.Fatal(err)
				}

				for _, want := range []string{"hello_reply", "status", "conversation_snapshot"} {
					var reply struct{ Type string }
					if err := decoder.Decode(&reply); err != nil || reply.Type != want {
						t.Fatalf("connection %d: want %s, got %q, %v", i, want, reply.Type, err)
					}
				}
				if i == 0 {
					conn.Close()
				}
			}
			launcher.Close()
			select {
			case err := <-done:
				if err != nil {
					t.Fatal(err)
				}
			case <-time.After(4 * time.Second):
				t.Fatal("launcher EOF did not retire the session")
			}
		})
	}
}

// Like the managed LAN listener, Close retires work started before Accept.
type startupListener struct {
	net.Listener
	stop, done chan struct{}
	closeErr   error
}

func (l *startupListener) Close() error {
	close(l.stop)
	<-l.done
	return l.closeErr
}

func TestManagedStartupEmptyReport(t *testing.T) {
	t.Setenv("KIKI_RIO_MEMORY_SOURCES", "")
	for _, enabled := range []bool{false, true} {
		ctx, cancel := context.WithCancel(t.Context())
		ln, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			cancel()
			t.Fatal(err)
		}
		calls := 0
		lifecycle := voice.Lifecycle{MemoryStartup: func(results map[string]string) {
			calls++
			if len(results) != 0 {
				t.Error(results)
			}
			cancel()
		}}
		timer := time.AfterFunc(3*time.Second, cancel)
		if enabled {
			err = ServeManagedOpenAI(ctx, ln, "", lifecycle)
		} else {
			err = ServeManaged(ctx, ln, voice.DeterministicReply, lifecycle)
		}
		timer.Stop()
		cancel()
		if err != nil || calls != 1 {
			t.Fatal(enabled, err, calls)
		}
	}
}

func TestManagedStartupFailureRetiresListener(t *testing.T) {
	t.Setenv("KIKI_RIO_MEMORY_SOURCES", t.TempDir())
	for name, serve := range map[string]func(context.Context, net.Listener, string, voice.Lifecycle) error{
		"openai": ServeManagedOpenAI, "grok": ServeManagedGrok,
	} {
		t.Run(name, func(t *testing.T) {
			l := &startupListener{stop: make(chan struct{}), done: make(chan struct{}), closeErr: errors.New("listener cleanup")}
			go func() { <-l.stop; close(l.done) }()
			err := serve(t.Context(), l, "", voice.Lifecycle{})
			select {
			case <-l.done:
			default:
				l.Close()
				t.Fatal("startup returned before listener retirement")
			}
			if !errors.Is(err, sources.ErrInvalid) || !errors.Is(err, l.closeErr) {
				t.Fatalf("lost startup or cleanup cause: %v", err)
			}
		})
	}
}
