package pairing

import (
	"bufio"
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/json"
	"fmt"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

// The Apple controller supplies its captured Rust test executable. Use only
// disposable identities, a loopback listener and the worker's synthetic devices.
func TestAppleFrontendVoiceJourney(t *testing.T) {
	worker := os.Getenv("KIKI_APPLE_FRONTEND_WORKER")
	if worker == "" {
		t.Skip("requires the Apple qualification worker")
	}
	if !filepath.IsAbs(worker) {
		t.Fatal("worker must be an absolute build artifact")
	}
	route := os.Getenv("KIKI_APPLE_VOICE_ROUTE")
	ctx, cancel := context.WithTimeout(context.Background(), 25*time.Second)
	defer cancel()
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	var invite string
	var host *Host
	switch route {
	case "local":
	case "protected":
		// Exercise the normal TLS host with a fresh certificate and isolated DB.
		db := newFixtureDB(t)
		seed := make([]byte, ed25519.SeedSize)
		if _, err = rand.Read(seed); err != nil {
			t.Fatal(err)
		}
		cert, pin, err := hostCertificate(seed)
		clear(seed)
		if err != nil {
			t.Fatal(err)
		}
		h := &Host{store: openFixtureStore(t, boltBackend{db.db}, time.Now), db: db.db, path: db.path, pin: pin, tls: hostTLSConfig(cert)}
		host = h
		defer h.Close()
		invite, err = h.IssueCode()
		if err != nil {
			t.Fatal(err)
		}
		ln = h.Protect(ln, func(admit func() string) string { return admit() })
	default:
		t.Fatal("unknown qualification route")
	}
	expectedInput := bytes.Repeat([]byte{0, 32}, 967)
	committed := make(chan bool, 1)
	stopped := make(chan struct{})
	var serverErr error
	go func() {
		defer close(stopped)
		serverErr = voice.Serve(ctx, ln, func(ctx context.Context, pcm []byte) ([]byte, error) {
			select {
			case committed <- bytes.Equal(pcm, expectedInput):
			case <-ctx.Done():
				return nil, ctx.Err()
			}
			return voice.DeterministicReply(ctx, pcm)
		})
	}()
	defer func() {
		cancel()
		ln.Close()
		select {
		case <-stopped:
			if serverErr != nil {
				t.Error(serverErr)
			}
		case <-time.After(3 * time.Second):
			t.Error("Rio failed to stop")
		}
	}()

	cmd := exec.CommandContext(ctx, worker, "--exact", "client_transport::client_transport_offline_peer_driver::offline_native_peer_driver", "--ignored", "--nocapture")
	scratch := t.TempDir()
	cmd.Dir = scratch
	cmd.Env = append(os.Environ(), "KIKI_NATIVE_ENDPOINT="+filepath.Join(scratch, "fixture"), "KIKI_RIO_CLIENT_ENDPOINT=tcp+v3://"+ln.Addr().String())
	stdin, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	var diagnostic bytes.Buffer
	cmd.Stderr = &diagnostic
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	waited := false
	waitWorker := func() {
		waited = true
		stdin.Close()
		if err := cmd.Wait(); err != nil {
			t.Errorf("Rust worker: %v: %s", err, diagnostic.String())
		}
	}
	defer func() {
		if !waited {
			cancel()
			waitWorker()
		}
	}()
	if invite != "" {
		if _, err = fmt.Fprintln(stdin, invite); err != nil {
			t.Fatal(err)
		}
	}
	scan := bufio.NewScanner(stdout)
	scan.Buffer(make([]byte, 4096), 1<<20)
	type reply struct {
		Event    string
		Snapshot struct {
			Authorized   bool
			Conversation string `json:"shared_conversation_id"`
			Role         string `json:"shared_voice_role"`
			Pressed      bool   `json:"ptt_pressed"`
			Active       bool   `json:"operation_active"`
			Generation   uint64 `json:"operation_generation"`
		}
		Media struct {
			Active  bool `json:"output_active"`
			Done    bool `json:"output_done"`
			Samples int  `json:"output_samples"`
			Live    struct {
				Completed bool `json:"completed"`
				Played    int  `json:"played"`
			} `json:"live"`
		}
	}
	read := func(event string) reply {
		t.Helper()
		for scan.Scan() {
			var r reply
			if json.Unmarshal(scan.Bytes(), &r) == nil && r.Event != "" {
				if r.Event != event {
					t.Fatalf("received %s awaiting %s", r.Event, event)
				}
				return r
			}
		}
		t.Fatalf("worker exited awaiting %s", event)
		return reply{}
	}
	request := func(event string, args map[string]any) reply {
		t.Helper()
		if args == nil {
			args = map[string]any{}
		}
		args["op"] = event
		if err := json.NewEncoder(stdin).Encode(args); err != nil {
			t.Fatal(err)
		}
		return read(event)
	}
	if !read("ready").Snapshot.Authorized {
		t.Fatal("voice attachment unavailable")
	}
	first := request("start", nil)
	if !first.Snapshot.Active {
		t.Fatal("Start did not activate voice")
	}
	request("press", nil)
	request("samples", map[string]any{"count": 967})
	request("release", nil)
	select {
	case ok := <-committed:
		if !ok {
			t.Fatal("unexpected captured PCM")
		}
	case <-ctx.Done():
		t.Fatal("missing voice input")
	}
	for {
		m := request("media", nil).Media
		if m.Done {
			expected, _ := voice.DeterministicReply(ctx, nil)
			if 2*m.Samples != len(expected) {
				t.Fatalf("unexpected reply length: %d samples", m.Samples)
			}
			request("drain", map[string]any{"frames": 1920})
			break
		}
		time.Sleep(10 * time.Millisecond)
	}
	for {
		m := request("media", nil).Media
		if !m.Active {
			expected, _ := voice.DeterministicReply(ctx, nil)
			if !m.Live.Completed || 2*m.Live.Played != len(expected) {
				t.Fatalf("incomplete device playback: completed=%t played=%d", m.Live.Completed, m.Live.Played)
			}
			break
		}
		time.Sleep(10 * time.Millisecond)
	}
	// The End acknowledgement precedes publication of the shared idle state.
	// Require both, on the original authorized attachment, before a fresh Start.
	endAndObserveIdle := func(start reply) {
		t.Helper()
		state := request("end", nil).Snapshot
		deadline := time.Now().Add(2 * time.Second)
		for {
			if !state.Authorized || state.Pressed || state.Generation != start.Snapshot.Generation ||
				state.Conversation != start.Snapshot.Conversation {
				t.Fatal("End lost attachment identity, generation or local PTT retirement")
			}
			if time.Now().After(deadline) {
				t.Fatal("End shared state convergence deadline exceeded")
			}
			if route == "protected" && state.Conversation == "" {
				t.Fatal("protected End missing shared conversation identity")
			}
			if !state.Active {
				return
			}
			if route != "protected" {
				t.Fatal("End acknowledged but voice did not become idle")
			}
			time.Sleep(10 * time.Millisecond)
			state = request("snapshot", nil).Snapshot
		}
	}
	endAndObserveIdle(first)
	next := request("start", nil)
	if !next.Snapshot.Active || next.Snapshot.Generation <= first.Snapshot.Generation {
		t.Fatal("fresh Start did not advance generation")
	}
	endAndObserveIdle(next)
	request("quit", nil)
	waitWorker()
	// The first Frontend has exited. Require another independent attachment
	// to become Ready on the same still-serving listener before cleanup.
	probeCtx, stopProbe := context.WithTimeout(ctx, 15*time.Second)
	defer stopProbe()
	probe := exec.CommandContext(probeCtx, worker, cmd.Args[1:]...)
	probe.Dir, probe.Env = t.TempDir(), cmd.Env
	var input bytes.Buffer
	if host != nil {
		code, err := host.IssueCode()
		if err != nil {
			t.Fatal("post-Quit fixture invitation failed")
		}
		probe.Env = append(probe.Env, "KIKI_APPLE_SELECT_PAUSED_VOICE=1")
		fmt.Fprintln(&input, code)
		fmt.Fprintln(&input, "select")
	}
	fmt.Fprintln(&input, `{"op":"quit"}`)
	probe.Stdin = &input
	output, err := probe.Output()
	paused, consumed, submitted, selected, ready := false, false, false, false, false
	for _, line := range bytes.Split(output, []byte{'\n'}) {
		var r reply
		if json.Unmarshal(line, &r) != nil {
			continue
		}
		state := r.Snapshot
		if !state.Authorized || state.Active || state.Conversation != first.Snapshot.Conversation {
			continue
		}
		switch r.Event {
		case "paused":
			paused = state.Role == "paused"
		case "select_input":
			consumed = paused
		case "select_submitted":
			submitted = consumed
		case "selected":
			selected = submitted && state.Role == "owner"
		case "ready":
			ready = host == nil || (selected && state.Role == "owner")
		}
	}
	if err != nil || !ready {
		// Never print raw peer output, invitations or authentication diagnostics.
		t.Fatalf("post-Quit Ready failed: process=%v paused=%t consumed=%t submitted=%t selected=%t ready=%t", err, paused, consumed, submitted, selected, ready)
	}

	select {
	case <-stopped:
		t.Fatalf("independent Rio exited with Frontend: %v", serverErr)
	default:
	}
}
