package voice

import (
	"context"
	"io"
	"net"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/testgit"
)

// Hold only the ref query. Any retry, fetch, merge or push is unexpected.
func stallStartup(t *testing.T, start memory.GitStart) (memory.GitStart, <-chan struct{}, chan struct{}) {
	entered, release := make(chan struct{}), make(chan struct{})
	return func(cmd *exec.Cmd) (func() memory.GitResult, error) {
		finish, err := start(cmd)
		if err == nil && cmd.Args[6] == "ls-remote" {
			close(entered)
			select {
			case <-release:
			case <-t.Context().Done():
			}
		}
		return finish, err
	}, entered, release
}

func TestMemoryStartupManagedReconnect(t *testing.T) {
	for _, mode := range []string{"managed", "general", "relay"} {
		t.Run(mode, func(t *testing.T) {
			g := newGitRequests(t)
			s := stationFiles(t, "guide", "available")
			gitDirectory(t, s)
			missing := stationFiles(t, "notes", "missing")
			missing.Root = filepath.Join(t.TempDir(), "offline")
			t.Setenv("KIKI_RIO_MEMORY_SOURCES", memoryConfig(t, s, missing))
			const dest = "https://example.invalid/notes"
			pin := strings.Repeat("a", 40)
			g.Bind(s.Root, "main")
			g.Tip(s.Root, "main", pin, 1)
			g.Origin(s.Root, dest, 1)
			list := testgit.ListOrigin(dest, "")
			list.Output, list.ExitCode = "", 128
			before, check := g.Transfers(s.Root, filepath.Join(s.Root, ".git"), list)
			start, entered, release := stallStartup(t, func(cmd *exec.Cmd) (func() memory.GitResult, error) {
				if err := before(cmd); err != nil {
					return nil, err
				}
				return g.start(cmd)
			})
			ctx, cancel := context.WithCancel(context.WithValue(t.Context(), memory.GitStartKey{}, start))
			defer cancel()
			if mode != "managed" {
				pipe, launcher := io.Pipe()
				defer pipe.Close()
				defer launcher.Close()
				lifetime, retire := WithFrontendLifetime(ctx, pipe, func(net.Conn) bool { return true })
				defer retire()
				ctx = WithSupervisedFrontend(lifetime)
				if mode == "relay" {
					ctx = WithSupervisedRelay(lifetime)
				}
			}
			ln, err := net.Listen("tcp4", "127.0.0.1:0")
			if err != nil {
				t.Fatal(err)
			}
			defer ln.Close()
			peerCtx, stopWaiting := context.WithTimeout(ctx, 6*time.Second)
			defer stopWaiting()
			peers := &realtimeFixture{t: t, ctx: peerCtx, ln: ln}
			reports := make(chan map[string]string, 2)
			loaded := make(chan *memory.Registry, 1)
			done := make(chan error, 1)
			go func() {
				provider := OpenAI("", nil)
				if mode == "relay" {
					provider.Close()
					provider = SupervisedRelayOpenAI("", false)
				}
				defer provider.Close()
				if mode == "managed" {
					provider.config.afterVoiceStep = peers.observeStep
				}
				provider.config.memoryLoaded = func(r *memory.Registry) { loaded <- r }
				provider.config.lifecycle = &Lifecycle{MemoryStartup: func(results map[string]string) { reports <- results }}
				done <- serveVoice(ctx, ln, provider.config)
			}()
			waitForFrontendSignal(t, entered, "no background probe")
			r := <-loaded
			client := realPeer(t, ln)
			client.status(nil, false, false)
			if mode != "managed" {
				client.read("conversation_snapshot")
			}
			// Use the same registry and turn admission as the first provider request.
			g.search(s.Root, pin, true, gitDocument{"guide.md", strings.Repeat("1", 40), "available"})
			service := &voiceService{memory: r, config: serviceConfig{mode: "general"}}
			turn := service.admitMemory(&inputLease{memoryPins: r.Snapshot(ctx, "")})
			result := turn.lookup.Read(ctx, memoryQuery("memory_search", `{"query":"available"}`))
			if !turn.verifyReply(ctx, result) || len(turn.lookup.Hits()) != 1 || turn.lookup.Hits()[0].Version != pin {
				t.Fatal(result)
			}
			client.c.Close()
			if mode == "managed" {
				// Closing the client can precede Rio releasing its single media slot.
				again := peers.replacementPeer()
				again.status(nil, false, false)
				again.c.Close()
			}
			if len(reports) != 0 {
				t.Fatal("probe settled before response")
			}
			close(release)
			select {
			case report := <-reports:
				if report["guide"] != "unverified" || report["notes"] != "unavailable" {
					t.Fatal(report)
				}
			case <-time.After(3 * time.Second):
				t.Fatal("missing startup results")
			}
			cancel()
			waitForFrontendStop(t, done)
			check()
			if len(reports) != 0 {
				t.Fatal("duplicate startup results")
			}
		})
	}
}
