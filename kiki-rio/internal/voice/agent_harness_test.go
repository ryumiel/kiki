package voice

import (
	"bufio"
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"os/exec"
	"runtime"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
)

// Build with go test -c. Only the explicitly selected test reads stdin.
func TestRioAgent(t *testing.T) {
	if os.Getenv("RIO_AGENT") != "1" {
		t.Skip("interactive agent only")
	}
	h := newAgent(t)
	h.serve(os.Stdin, os.Stdout)
}

type agentCommand struct {
	Command  string
	Provider string
	PCM      string
	Text     string
}

type agentHarness struct {
	t                        *testing.T
	primary, remote, profile string
	provider                 string
	budget                   atomic.Int32
	turns, starts            int
	*agentSession
}

type agentSession struct {
	net.Conn
	results          []object
	credits          chan struct{}
	cancel           context.CancelFunc
	stopped          chan error
	preamble         atomic.Bool
	state            atomic.Pointer[agentState]
	changed          chan struct{}
	mu               sync.Mutex
	frames           chan object
	op, conversation any
	request, input   int
	transcripts      []object
}

type agentState struct {
	Busy        bool
	Maintenance string
	SyncPending bool
}

// Use the local desktop voice. Only base64 data travels over stdin.
func (c agentCommand) audio(ctx context.Context) ([]byte, error) {
	if c.Text == "" {
		return base64.StdEncoding.DecodeString(c.PCM)
	}
	if runtime.GOOS != "windows" || len(c.Text) > 512 || c.PCM != "" {
		return nil, errors.New("provide PCM, or up to 512 bytes of text on Windows")
	}
	const synth = `$ErrorActionPreference="Stop"
 Add-Type -AssemblyName System.Speech
 $voice=New-Object System.Speech.Synthesis.SpeechSynthesizer
 $format=[System.Speech.AudioFormat.SpeechAudioFormatInfo]::new(24000,[System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen,[System.Speech.AudioFormat.AudioChannel]::Mono)
 $output=New-Object IO.MemoryStream
 $voice.SetOutputToAudioStream($output,$format)
 $voice.Speak([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String([Console]::ReadLine())))
 $voice.Dispose()
 $output.WriteTo([Console]::OpenStandardOutput())`
	cmd := exec.CommandContext(ctx, "powershell.exe", "-NoProfile", "-NonInteractive", "-Command", synth)
	cmd.Stdin = strings.NewReader(base64.StdEncoding.EncodeToString([]byte(c.Text)) + "\n")
	cmd.Env = []string{"SystemRoot=" + os.Getenv("SystemRoot"), "TEMP=" + os.TempDir(), "TMP=" + os.TempDir(), "USERPROFILE=" + os.Getenv("USERPROFILE")}
	pcm, err := cmd.Output()
	if err != nil {
		return nil, errors.New("local speech synthesis failed, provide PCM")
	}
	return pcm, nil
}

func newAgent(t *testing.T) *agentHarness {
	t.Helper()
	profile := t.TempDir()
	// Prevent fixture setup from inheriting a selected repository or user hooks.
	for _, key := range []string{"GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_CONFIG_PARAMETERS", "GIT_TEMPLATE_DIR"} {
		t.Setenv(key, "")
		if err := os.Unsetenv(key); err != nil {
			t.Fatal(err)
		}
	}
	t.Setenv("GIT_CONFIG_COUNT", "0")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_ALLOW_PROTOCOL", "file")
	// Initialize after clearing host settings. The shared Memory seed can include user templates.
	p, remote := freshChangeRepositories(t)
	t.Setenv("KIKI_RIO_MEMORY_SOURCES", memoryConfig(t, p))
	return agentWithPaths(t, p.Root, remote, profile)
}

func agentWithPaths(t *testing.T, primary, remote, profile string) *agentHarness {
	t.Helper()
	h := &agentHarness{t: t, primary: primary, remote: remote, profile: profile}
	h.budget.Store(48)
	t.Cleanup(func() {
		if err := h.shutdown(); err != nil {
			t.Error(err)
		}
	})
	return h
}

func (h *agentHarness) serve(in io.Reader, out io.Writer) {
	scan := bufio.NewScanner(in)
	scan.Buffer(nil, 2<<20)
	enc := json.NewEncoder(out)
	for scan.Scan() {
		var c agentCommand
		var err error
		reply := object{}
		if json.Unmarshal(scan.Bytes(), &c) != nil {
			err = errors.New("invalid JSON command")
		} else {
			err = h.execute(c, reply)
		}
		reply["ok"] = err == nil
		reply["command"] = c.Command
		reply["remaining_dispatches"] = h.budget.Load()
		if err != nil {
			reply["error"] = err.Error()
		}
		if enc.Encode(reply) != nil || c.Command == "stop" {
			return
		}
	}
	if err := scan.Err(); err != nil {
		h.t.Error(err)
	}
}

func (h *agentHarness) execute(c agentCommand, out object) error {
	var err error
	switch c.Command {
	case "stop":
		return h.shutdown()
	case "start", "switch-provider", "restart":
		if (h.agentSession == nil) != (c.Command == "start") {
			return errors.New("invalid session state")
		}
		if c.Command == "restart" {
			c.Provider = h.provider
		}
		if c.Provider == "" && c.Command == "start" {
			c.Provider = "fixture"
		}
		err = h.start(c.Provider)
	default:
		if h.agentSession == nil {
			return errors.New("start required")
		}
		ctx, cancel := context.WithTimeout(h.t.Context(), 75*time.Second)
		defer cancel()
		if err = h.SetWriteDeadline(time.Now().Add(75 * time.Second)); err != nil {
			return err
		}
		switch c.Command {
		case "status":
			// Return the last observation without waiting for maintenance.
		case "wait-idle":
			err = h.idle(ctx)
		case "new-conversation":
			if h.starts >= 6 {
				return errors.New("start budget exhausted")
			}
			h.starts++
			var m object
			m, err = h.call(ctx, object{"type": "conversation_restart", "conversation_id": h.conversation})
			if err == nil {
				h.conversation = m["conversation_id"]
				h.op = nil
				h.input = 0
				err = h.begin(ctx)
			}
		case "say":
			pcm, e := c.audio(ctx)
			if e != nil {
				return e
			}
			if len(pcm) == 0 || len(pcm)%2 != 0 || len(pcm) > 2*maxUtterance {
				return errors.New("expected 1-480000 PCM16 samples")
			}
			if h.turns >= 16 || h.budget.Load() <= 0 {
				return errors.New("session budget exhausted")
			}
			if h.op == nil {
				if h.starts >= 6 {
					return errors.New("start budget exhausted")
				}
				h.starts++
				h.input = 0
				if err = h.begin(ctx); err != nil {
					break
				}
			}
			h.turns++
			out["input_samples"] = len(pcm) / 2
			err = h.say(ctx, pcm, out)
		default:
			return errors.New("unknown command")
		}
	}
	if s := h.agentSession; s != nil {
		out["provider"] = h.provider
		out["primary"] = h.primary
		out["remote"] = h.remote
		out["conversation"] = s.conversation
		out["state"] = s.snapshot()
		s.mu.Lock()
		out["transcripts"] = s.transcripts
		out["tools"] = s.results
		// A scoped withdrawal ends the operation with a host receipt instead
		// of sending the old passage back to the model for a spoken answer.
		if c.Command == "say" && errors.Is(err, errAgentOperationEnded) && len(s.results) > 0 {
			last := s.results[len(s.results)-1]
			if last["name"] == "memory_change" && last["status"] == memory.Committed {
				out["operation_ended"] = true
				s.op = nil
				err = nil
			}
		}
		s.results = nil
		s.transcripts = nil
		s.mu.Unlock()
		if err != nil && (c.Command == "say" || c.Command == "new-conversation" || c.Command == "wait-idle") {
			_ = h.shutdown()
		}
	}
	return err
}

func (h *agentHarness) shutdown() error {
	s := h.agentSession
	if s == nil {
		return nil
	}
	h.agentSession = nil
	s.cancel()
	s.Close()
	return <-s.stopped
}

func (h *agentHarness) charge() bool {
	for n := h.budget.Load(); n > 0; n = h.budget.Load() {
		if h.budget.CompareAndSwap(n, n-1) {
			return true
		}
	}
	return false
}

// Expose only the HTTP status. Neither request headers nor provider bodies
// belong in test diagnostics.
type agentTransport struct {
	http.RoundTripper
	status *atomic.Int32
}

func (a agentTransport) RoundTrip(r *http.Request) (*http.Response, error) {
	resp, err := a.RoundTripper.RoundTrip(r)
	if resp != nil {
		a.status.Store(int32(resp.StatusCode))
	}
	return resp, err
}

func (h *agentHarness) start(provider string) error {
	if h.starts >= 6 {
		return errors.New("start budget exhausted")
	}
	if provider != "fixture" {
		if os.Getenv("RIO_AGENT_LIVE") != "1" {
			return errors.New("live mode disabled")
		}
		switch provider {
		case "openai":
			if os.Getenv("RIO_CODEX_AUTH_PATH") == "" || !personalSourceSupported {
				return errors.New("OpenAI unavailable")
			}
			if CheckOpenAICredential(h.t.Context(), os.Getenv("RIO_CODEX_AUTH_PATH")) != nil {
				return errors.New("Rio OpenAI private source check failed")
			}
		case "grok":
			if os.Getenv("XAI_API_KEY") == "" {
				return errors.New("Grok unavailable")
			}
		default:
			return errors.New("unknown provider")
		}
	}
	if err := h.shutdown(); err != nil {
		return err
	}
	h.starts++
	ctx, cancel := context.WithCancel(context.WithValue(h.t.Context(), memory.FixtureOriginKey{}, h.remote))
	client, server := net.Pipe()
	ln := &pipeListener{conn: make(chan net.Conn, 1), closed: make(chan struct{})}
	ln.conn <- sharedFixtureConn{Conn: server}
	s := &agentSession{Conn: client, cancel: cancel, stopped: make(chan error, 1), frames: make(chan object, 64), changed: make(chan struct{}, 1)}
	s.state.Store(&agentState{Busy: true})
	h.agentSession = s
	h.provider = provider
	var status atomic.Int32
	go func() {
		defer server.Close()
		cfg := serviceConfig{immediate: &responderProvider{respond: DeterministicReply, slot: make(chan struct{}, 1)}}
		switch provider {
		case "openai":
			transport := personalHTTPTransport()
			defer transport.CloseIdleConnections()
			setup := newPersonalSetup(os.Getenv("RIO_CODEX_AUTH_PATH"), readPlatformPersonalSource, agentTransport{transport, &status}, time.Now)
			cfg = setup.serviceConfig(nil)
			setup.installPrivateTaskModel(&cfg)
		case "grok":
			s.stopped <- serveGrok(ctx, ln, os.Getenv("XAI_API_KEY"), defaultGrokOptions(), func(setup grokSetup) serviceConfig { return h.configure(s, setup.serviceConfig(nil)) })
			return
		}
		s.stopped <- serveVoice(ctx, ln, h.configure(s, cfg))
	}()
	go s.receive(ctx)
	setupCtx, stop := context.WithTimeout(ctx, 45*time.Second)
	defer stop()
	_ = client.SetWriteDeadline(time.Now().Add(45 * time.Second))
	if err := s.connect(setupCtx); err != nil {
		_ = h.shutdown()
		if code := status.Load(); code != 0 {
			return fmt.Errorf("%w (last provider HTTP %d)", err, code)
		}
		return err
	}
	return nil
}

func (h *agentHarness) configure(s *agentSession, cfg serviceConfig) serviceConfig {
	cfg.turnPolicy = kikiapp.GeneralPolicy()
	cfg.observeMemoryResult = func(name, status string) {
		s.mu.Lock()
		defer s.mu.Unlock()
		s.results = append(s.results, object{"name": name, "status": status})
	}
	if cfg.setup != nil {
		// Do not let fast synthetic input consume the provider's settlement reserve.
		credits := make(chan struct{}, providerQueueSize/2)
		s.credits = credits
		cfg.afterProviderWrite = func(id providerActionID, _ bool) {
			if id.kind == providerAppend {
				<-credits
			}
		}
	}
	cfg.feedbackDir = h.profile
	cfg.noteStoreDir = h.profile
	cfg.beforeProviderWrite = func(_ context.Context, id providerActionID) bool {
		return !(id.kind == providerCreate || cfg.respondsOnCommit && id.kind == providerCommit) || h.charge()
	}
	if model := cfg.textModel; model != nil {
		cfg.textModel = func(ctx context.Context, r textRequest) (object, error) {
			if !h.charge() {
				return nil, errTextInvalid
			}
			return model(ctx, r)
		}
	}
	var last string
	cfg.observePreamble = s.preamble.Store
	cfg.observeVoiceStep = func(busy, pending bool, result string) {
		if result != "" {
			last = result
		}
		st := agentState{Busy: busy, SyncPending: pending, Maintenance: last}
		if s.snapshot() == st {
			return
		}
		s.state.Store(&st)
		select {
		case s.changed <- struct{}{}:
		default:
		}
	}
	return cfg
}

func (s *agentSession) snapshot() agentState { return *s.state.Load() }

func (s *agentSession) receive(ctx context.Context) {
	defer close(s.frames)
	r := bufio.NewReaderSize(s.Conn, maxLine)
	for {
		raw, err := readLine(r)
		var m object
		if err != nil || json.Unmarshal(raw, &m) != nil {
			return
		}
		if e, ok := m["event"].(object); ok && e["type"] == "transcript" {
			s.mu.Lock()
			s.transcripts = append(s.transcripts, e)
			s.mu.Unlock()
		}
		select {
		case s.frames <- m:
		case <-ctx.Done():
			return
		}
	}
}

func (s *agentSession) next(ctx context.Context) (object, error) {
	select {
	case <-ctx.Done():
		return nil, ctx.Err()
	case m, ok := <-s.frames:
		if !ok {
			return nil, io.ErrUnexpectedEOF
		}
		return m, nil
	}
}

var errAgentOperationEnded = errors.New("operation ended (operation_ended)")

func (s *agentSession) until(ctx context.Context, kind string) (object, error) {
	for {
		m, err := s.next(ctx)
		if err != nil {
			return nil, err
		}
		if m["type"] == kind {
			return m, nil
		}
		if m["type"] == "status" && s.op != nil && m["operation_id"] == nil && kind != "conversation_restart_reply" {
			if m["reason"] == "operation_ended" {
				return nil, errAgentOperationEnded
			}
			return nil, fmt.Errorf("operation ended (%v)", m["reason"])
		}
	}
}

func (s *agentSession) call(ctx context.Context, m object) (object, error) {
	s.request++
	m["request_id"] = s.request
	if err := encode(s.Conn, m); err != nil {
		return nil, err
	}
	kind := "reply"
	if m["type"] == "hello" || m["type"] == "conversation_restart" {
		kind = m["type"].(string) + "_reply"
	}
	reply, err := s.until(ctx, kind)
	if err != nil {
		return nil, err
	}
	if reply["request_id"] != float64(s.request) || reply["result"] != "ok" {
		return nil, fmt.Errorf("%s rejected (%v, %v)", m["type"], reply["result"], reply["reason"])
	}
	return reply, nil
}

func (s *agentSession) connect(ctx context.Context) error {
	if _, err := s.call(ctx, object{"type": "hello", "version": 3}); err != nil {
		return err
	}
	m, err := s.until(ctx, "conversation_ready")
	if err != nil {
		return err
	}
	s.conversation = m["conversation_id"]
	if _, err = s.call(ctx, object{"type": "media_ready", "ready": true}); err != nil {
		return err
	}
	if _, err = s.until(ctx, "status"); err != nil {
		return err
	}
	return s.begin(ctx)
}

func (s *agentSession) begin(ctx context.Context) error {
	m, err := s.call(ctx, object{"type": "start"})
	if err != nil {
		return err
	}
	s.op = m["operation_id"]
	_, err = s.until(ctx, "status")
	return err
}

func (s *agentSession) say(ctx context.Context, pcm []byte, out object) error {
	s.input++
	if _, err := s.call(ctx, object{"type": "utterance_start", "operation_id": s.op, "utterance_id": s.input, "interruption": object{"kind": "none"}}); err != nil {
		return err
	}
	for i := 0; i < len(pcm); i += maxFrame * 2 {
		if s.credits != nil {
			select {
			case s.credits <- struct{}{}:
			case <-ctx.Done():
				return ctx.Err()
			}
		}
		frame := pcm[i:min(i+maxFrame*2, len(pcm))]
		if err := encode(s.Conn, object{"type": "input_audio", "operation_id": s.op, "utterance_id": s.input, "start_sample": i / 2, "pcm_base64": base64.StdEncoding.EncodeToString(frame)}); err != nil {
			return err
		}
	}
	if _, err := s.call(ctx, object{"type": "utterance_end", "operation_id": s.op, "utterance_id": s.input, "final_samples": len(pcm) / 2}); err != nil {
		return err
	}
	var samples float64
	for {
		m, err := s.until(ctx, "output_done")
		if err != nil {
			return err
		}
		more := s.preamble.Load()
		samples += m["final_samples"].(float64)
		out["samples"] = samples
		if err := encode(s.Conn, object{"type": "playback", "operation_id": s.op, "output_id": m["output_id"], "played_samples": m["final_samples"], "state": "complete"}); err != nil {
			return err
		}
		for {
			st, err := s.until(ctx, "status")
			if err != nil {
				return err
			}
			if st["output_active"] == false {
				if more {
					break
				}
				return nil
			}
		}
	}

}
func (s *agentSession) idle(ctx context.Context) error {
	for s.snapshot().Busy {
		select {
		case <-ctx.Done():
			return ctx.Err()
		case <-s.changed:
		}
	}
	return nil
}
