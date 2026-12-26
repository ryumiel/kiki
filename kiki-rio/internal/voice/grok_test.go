package voice

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"

	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
)

func newGrokFixture(t *testing.T, configure func(*serviceConfig), changeSession func(object), prelude ...string) *realtimeFixture {
	t.Helper()
	return newGrokFixtureWithListener(t, configure, changeSession, nil, nil, prelude...)
}

func newGrokFixtureWithListener(t *testing.T, configure func(*serviceConfig), changeSession func(object), wrapListener func(net.Listener) net.Listener, lifecycle *Lifecycle, prelude ...string) *realtimeFixture {
	t.Helper()
	return newGrokFixtureWithOptions(t, defaultGrokOptions(), configure, changeSession, wrapListener, lifecycle, prelude...)
}

func newGrokFixtureWithOptions(t *testing.T, options grokOptions, configure func(*serviceConfig), changeSession func(object), wrapListener func(net.Listener) net.Listener, lifecycle *Lifecycle, prelude ...string) *realtimeFixture {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 6*time.Second)
	t.Cleanup(cancel)
	peers := make(chan *websocket.Conn, 2)
	const key = "synthetic-grok-key"
	server := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer "+key || r.URL.Query().Get("model") != options.model {
			t.Error("unexpected Grok handshake")
			http.Error(w, "invalid handshake", http.StatusUnauthorized)
			return
		}
		ws, err := websocket.Accept(w, r, nil)
		if err != nil {
			t.Error(err)
			return
		}
		defer func() {
			if ws != nil {
				ws.CloseNow()
			}
		}()
		for _, kind := range []string{"conversation.created", "session.created"} {
			if err := writeRealtime(ctx, ws, object{"type": kind}); err != nil {
				t.Error(err)
				return
			}
		}
		_, raw, err := ws.Read(ctx)
		if err != nil {
			t.Error(err)
			return
		}
		var update struct {
			Type    string `json:"type"`
			Session object `json:"session"`
		}
		if json.Unmarshal(raw, &update) != nil || update.Type != "session.update" || update.Session["voice"] != options.voice {
			t.Error("invalid Grok session update")
			return
		}
		update.Session["model"] = options.model
		if !matchesGrokSession(update.Session, "", options) {
			t.Error("Grok session update must request manual PCM24 without tools")
			return
		}
		if changeSession != nil {
			changeSession(update.Session)
		}
		for _, kind := range prelude {
			if err := writeRealtime(ctx, ws, object{"type": kind}); err != nil {
				// A rejected prelude can close the peer before a later write.
				return
			}
		}
		if err := writeRealtime(ctx, ws, object{"type": "session.updated", "session": update.Session}); err != nil {
			if len(prelude) == 0 {
				t.Error(err)
			}
			return
		}
		peers <- ws
		ws = nil
	}))
	t.Cleanup(server.Close)
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	if wrapListener != nil {
		ln = wrapListener(ln)
	}
	f := &realtimeFixture{t: t, ctx: ctx, ln: ln, peers: peers, commands: make(chan object, 32)}
	setup := grokSetup{key: key, url: "wss" + strings.TrimPrefix(server.URL, "https"), client: server.Client(), options: options}
	cfg := setup.serviceConfig(lifecycle)
	cfg.afterVoiceStep = f.observeStep
	cfg.turnPolicy = kikiapp.GeneralPolicy()
	if configure != nil {
		configure(&cfg)
	}
	t.Cleanup(startTestVoice(t, ctx, func(ctx context.Context) error {
		ctx = interaction.WithPolicy(ctx, cfg.turnPolicy)
		cfg.turnPolicy = interaction.Policy{}
		return serveTestVoice(ctx, ln, cfg)
	}))
	return f
}

func TestDCSGrokSettingsAdmission(t *testing.T) {
	root := t.TempDir()
	config := filepath.Join(root, "config")
	if got, err := readDCSGrokOptions(root); err != nil || got != defaultGrokOptions() {
		t.Fatalf("absent settings: %+v, %v", got, err)
	}
	if err := os.Mkdir(config, 0o700); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(config, "settings.json")
	for _, test := range []struct{ value, want string }{
		{`{"version":1}`, "initialization of v3"},
		{`{"version":2}`, "initialization of v3"},
		{`{"xai":{"voice":"Ara"}}`, "initialization of v3"},
		{`{"version":4}`, "expected v3"},
		{`{"version":3`, "invalid settings.json"},
		{`{"version":3,"xai":null}`, "invalid settings.json xai"},
		{`{"version":3,"xai":{"voice":5}}`, "invalid xai.voice"},
		{`{"version":3,"xai":{"model":[]}}`, "invalid xai.model"},
		{`{"version":3,"xai":{"reasoning_effort":null}}`, "invalid xai.reasoning_effort"},
	} {
		if err := os.WriteFile(path, []byte(test.value), 0o600); err != nil {
			t.Fatal(err)
		}
		got, err := readDCSGrokOptions(root)
		if err == nil || !strings.Contains(err.Error(), test.want) || got != (grokOptions{}) {
			t.Fatalf("read %s: %+v, %v", test.value, got, err)
		}
	}
	if err := os.Rename(path, filepath.Join(config, "settings.legacy-recovery.json")); err != nil {
		t.Fatal(err)
	}
	if _, err := readDCSGrokOptions(root); err == nil {
		t.Fatal("ignored orphan recovery")
	}
	if err := os.Mkdir(path, 0o700); err != nil {
		t.Fatal(err)
	}
	if _, err := readDCSGrokOptions(root); err == nil {
		t.Fatal("ignored unreadable settings")
	}
}

func TestSavedDCSGrokOptionsReachExplicitStart(t *testing.T) {
	root := t.TempDir()
	config := filepath.Join(root, "config")
	if err := os.Mkdir(config, 0o700); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(config, "settings.json")
	write := func(value string) {
		t.Helper()
		if err := os.WriteFile(path, []byte(value), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	write(`{"version":3,"xai":{"model":"grok-2-realtime","voice":" "}}`)
	if got, err := readDCSGrokOptions(root); err != nil || got != defaultGrokOptions() {
		t.Fatalf("legacy defaults: %+v, %v", got, err)
	}
	write(`{"version":3,"xai":{"reasoning_effort":"low"}}`)
	if _, err := readDCSGrokOptions(root); err == nil {
		t.Fatal("invalid reasoning effort was accepted")
	}
	t.Setenv("KIKI_DATA_DIR", root)
	for _, test := range []struct {
		name, marker      string
		serve             func(context.Context, net.Listener) error
		wantSettingsError bool
	}{
		{"unmarked DCS", "", func(ctx context.Context, ln net.Listener) error {
			provider, err := SupervisedRelayGrok("", false)
			if err != nil {
				return err
			}
			defer provider.Close()
			return serveVoice(ctx, ln, provider.config)
		}, false},
		{"marked DCS without credential diagnostics", "1", func(ctx context.Context, ln net.Listener) error {
			provider, err := SupervisedRelayGrok("", false)
			if err != nil {
				return err
			}
			defer provider.Close()
			return serveVoice(ctx, ln, provider.config)
		}, runtime.GOOS == "windows" || runtime.GOOS == "darwin"},
		{"marked General", "1", func(ctx context.Context, ln net.Listener) error {
			provider := Grok("", nil)
			defer provider.Close()
			return serveVoice(ctx, ln, provider.config)
		}, false},
		{"marked managed", "1", func(ctx context.Context, ln net.Listener) error {
			provider := Grok("", &Lifecycle{})
			defer provider.Close()
			return serveVoice(ctx, ln, provider.config)
		}, false},
	} {
		t.Run(test.name, func(t *testing.T) {
			t.Setenv("KIKI_RIO_DCS_PROFILE_OPTIONS", test.marker)
			listener, err := net.Listen("tcp", "127.0.0.1:0")
			if err != nil {
				t.Fatal(err)
			}
			defer listener.Close()
			ctx, cancel := context.WithCancel(context.Background())
			cancel()
			err = test.serve(ctx, listener)
			if test.wantSettingsError {
				if err == nil || !strings.Contains(err.Error(), "xai.reasoning_effort") {
					t.Fatalf("DCS did not read the current profile: %v", err)
				}
			} else if err != nil {
				t.Fatalf("route should ignore the current profile: %v", err)
			}
		})
	}
	write(`{"version":3,"xai":{"model":"grok-voice-3.0&override"}}`)
	if _, err := readDCSGrokOptions(root); err == nil {
		t.Fatal("invalid model was accepted")
	}
	write(`{"version":3,"xai":{"model":" grok-fixture-voice ","voice":" Ara ","reasoning_effort":"none"}}`)
	saved := grokOptions{model: "grok-fixture-voice", voice: "Ara", reasoning: "none"}
	for _, test := range []struct {
		platform, marker string
		want             grokOptions
	}{
		{"windows", "1", saved},
		{"windows", "", defaultGrokOptions()},
		{"darwin", "1", saved},
		{"darwin", "", defaultGrokOptions()},
		{"darwin", "true", defaultGrokOptions()},
		{"linux", "1", defaultGrokOptions()},
	} {
		lookup := func(key string) string {
			switch key {
			case "KIKI_DATA_DIR":
				return root
			case "KIKI_RIO_DCS_PROFILE_OPTIONS":
				return test.marker
			default:
				t.Fatalf("unexpected lookup %q", key)
				return ""
			}
		}
		if got, err := dcsGrokOptions(test.platform, lookup); err != nil || got != test.want {
			t.Fatalf("%s marker %q: options %+v, error %v", test.platform, test.marker, got, err)
		}
	}
	options, err := dcsGrokOptions("darwin", func(key string) string {
		return map[string]string{"KIKI_DATA_DIR": root, "KIKI_RIO_DCS_PROFILE_OPTIONS": "1"}[key]
	})
	if err != nil {
		t.Fatal(err)
	}
	f := newGrokFixtureWithOptions(t, options, nil, nil, nil, nil)
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	select {
	case <-f.peers:
		t.Fatal("provider connected before explicit Start")
	default:
	}
	p.send(object{"type": "start", "request_id": 3})
	if reply := p.read("reply"); reply["result"] != "ok" {
		t.Fatalf("Start did not admit the configured provider: %v", reply)
	}
}

func grokRequest(f *realtimeFixture, pcm []byte, user string) {
	f.t.Helper()
	f.commit(pcm)
	f.provider(object{"type": "input_audio_buffer.committed", "item_id": user})
}

func grokAudio(f *realtimeFixture, response string, index int) []byte {
	f.t.Helper()
	pcm := testPCM(72, 23)
	f.provider(object{"type": "response.audio.delta", "response_id": response, "item_id": "assistant-" + response,
		"content_index": index, "delta": base64.StdEncoding.EncodeToString(pcm)})
	return pcm
}

func grokPlayback(p peer, op any, pcm []byte) any {
	p.t.Helper()
	p.status(op, false, true)
	audio := p.read("output_audio")
	if !bytes.Equal(outputBytes(p.t, audio), pcm) {
		p.t.Fatalf("reply PCM differs: %v", audio)
	}
	return audio["output_id"]
}

func grokTerminal(f *realtimeFixture, response, status string) {
	f.t.Helper()
	f.provider(object{"type": "response.done", "response_id": response, "response": object{"status": status}})
}

func TestGrokV3InterruptionAndLateReceipt(t *testing.T) {
	t.Run("acknowledged delete", func(t *testing.T) { testGrokV3Interruption(t, false) })
	t.Run("late delete receipt", func(t *testing.T) { testGrokV3Interruption(t, true) })
}

func TestGrokStreamMessageLimits(t *testing.T) {
	t.Run("large audio reaches bounded app frames", func(t *testing.T) {
		f := newGrokFixture(t, nil, nil)
		p := realPeer(t, f.ln)
		op := beginOperation(p)
		f.watch(f.peers)
		input := testPCM(17, 3)
		sendTurn(p, op, 4, 1, input)
		grokRequest(f, input, "pilot")
		f.provider(object{"type": "response.created", "response": object{"id": "reading"}})
		p.reply(5)
		pcm := testPCM(36000, 23)
		f.provider(object{"type": "response.audio.delta", "response_id": "reading", "item_id": "assistant-reading", "content_index": 0, "delta": base64.StdEncoding.EncodeToString(pcm)})
		p.status(op, false, true)
		for offset := 0; offset < len(pcm); offset += maxFrame * 2 {
			frame := p.read("output_audio")
			end := min(offset+maxFrame*2, len(pcm))
			if frame["start_sample"] != float64(offset/2) || !bytes.Equal(outputBytes(t, frame), pcm[offset:end]) {
				t.Fatalf("incorrect output frame at sample %d", offset/2)
			}
		}
		f.provider(object{"type": "response.audio.done", "response_id": "reading"})
		grokTerminal(f, "reading", "completed")
		if done := p.read("output_done"); done["final_samples"] != float64(len(pcm)/2) {
			t.Fatal(done)
		}
	})
	t.Run("over limit ends operation", func(t *testing.T) {
		f := newGrokFixture(t, nil, nil)
		p := realPeer(t, f.ln)
		beginOperation(p)
		f.watch(f.peers)
		f.provider(object{"type": "notice", "padding": strings.Repeat("a", grokStreamReadLimit)})
		if status := p.read("status"); status["operation_id"] != nil || status["reason"] != "provider_lost" {
			t.Fatal(status)
		}
	})
}

func testGrokV3Interruption(t *testing.T, lateDelete bool) {
	clock := newInterruptionClock()
	observations := make(chan correctionObservation, 32)
	f := newGrokFixture(t, func(cfg *serviceConfig) {
		clock.configure(cfg)
		cfg.observeCorrection = func(v correctionObservation) { observations <- v }
	}, nil)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)

	input := testPCM(17, 3)
	sendTurn(p, op, 4, 1, input)
	f.commit(input)
	firstACK := object{"type": "input_audio_buffer.committed", "event_id": "receipt-1", "item_id": "pilot-1"}
	f.provider(firstACK)
	f.provider(firstACK)
	f.provider(object{"type": "input_audio_buffer.committed", "event_id": "repeat-1", "item_id": "pilot-1"})
	f.provider(object{"type": "response.created", "response": object{"id": "r1"}})
	f.provider(assistantItem("r1", "assistant-r1"))
	p.reply(5)
	first := grokPlayback(p, op, grokAudio(f, "r1", 1))
	direct := turnPTTContext("TX4", "SystemAgent")
	stopAndStartWithContext(p, op, 6, 2, estimatedStop(first, 49), direct)
	p.status(op, false, false)
	cancel := f.wsCommand("response.cancel")
	if cancel["response_id"] != "r1" {
		t.Fatal(cancel)
	}
	f.wsBarrier()
	heartbeat(p)
	f.noCreate()
	retiring := responsePCM("r1", testPCM(48, 9))
	retiring["response"] = object{"id": "unrelated"}
	f.provider(retiring)
	sendRawGrokDelta(f, `"response_id":"r1","response_id":"unrelated"`, "assistant-r1", testPCM(48, 9))
	f.provider(object{"type": "response.audio.done", "response_id": "r1"})
	grokAudio(f, "r1", 1) // A late chunk during cancellation must stay fenced.
	grokTerminal(f, "r1", "cancelled")
	edit := f.wsCommand("conversation.item.truncate")
	if edit["item_id"] != "assistant-r1" || edit["content_index"] != float64(1) || edit["audio_end_ms"] != float64(2) {
		t.Fatal(edit)
	}
	f.provider(object{"type": "conversation.item.truncated", "item_id": "assistant-r1", "content_index": 1, "audio_end_ms": 3})
	f.wsBarrier()
	heartbeat(p)
	f.noCreate()
	f.provider(object{"type": "conversation.item.truncated", "item_id": "assistant-r1", "content_index": 1, "audio_end_ms": 2})
	awaitCorrection(f, observations, func(v correctionObservation) bool { return v.confirmed })

	p.reply(6)
	p.status(op, true, false)
	sendInputFrame(p, op, 2, 0, input)
	endInput(p, op, 7, 2, len(input)/2)
	grokRequest(f, input, "pilot-2")
	f.provider(object{"type": "response.created", "response": object{"id": "r1"}})
	grokAudio(f, "r1", 1) // An old create and its PCM cannot bind this request.
	f.provider(object{"type": "response.created", "response": object{"id": "r2"}})
	p.reply(7)
	second := grokPlayback(p, op, grokAudio(f, "r2", 0))
	f.provider(object{"type": "response.audio.done", "response_id": "r2"})
	grokTerminal(f, "r2", "completed")
	p.read("output_done")
	stopAndStartWithContext(p, op, 8, 3, object{"kind": "position_unavailable", "output_id": second}, direct)
	p.status(op, false, false)
	edit = f.wsCommand("conversation.item.delete")
	if edit["item_id"] != "assistant-r2" {
		t.Fatal(edit)
	}

	heartbeat(p)
	deleted := object{"type": "conversation.item.deleted", "item_id": "assistant-r2"}
	if lateDelete {
		clock.expire(true)
	} else {
		f.provider(deleted)
		awaitCorrection(f, observations, func(v correctionObservation) bool { return v.confirmed && v.output == int(second.(float64)) })
	}
	p.reply(8)
	p.status(op, true, false)
	sendInputFrame(p, op, 3, 0, input)
	endInput(p, op, 9, 3, len(input)/2)
	if lateDelete {
		f.provider(deleted)
		awaitCorrection(f, observations, func(v correctionObservation) bool { return v.confirmedLate })
	}
	grokRequest(f, input, "pilot-3")
	f.provider(object{"type": "response.created", "response": object{"id": "r3"}})
	p.reply(9)
	f.wsBarrier()
	heartbeat(p)
	f.noCreate()
	third := grokPlayback(p, op, grokAudio(f, "r3", 0))
	f.provider(object{"type": "response.output_audio_transcript.done", "response_id": "r3", "text": "synthetic reply"})
	f.provider(object{"type": "response.output_audio.done", "response_id": "r3"})
	grokTerminal(f, "r3", "completed")
	if transcript := p.read("transcript"); transcript["text"] != "synthetic reply" {
		t.Fatal(transcript)
	}
	if done := p.read("output_done"); done["output_id"] != third || done["final_samples"] != float64(72) {
		t.Fatal(done)
	}
}

func TestGrokV3RejectsUnusableSetup(t *testing.T) {
	f := newGrokFixture(t, nil, func(session object) {
		session["turn_detection"] = object{"type": "server_vad"}
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	if reply := p.read("reply"); reply["result"] != "not_ready" || reply["reason"] != "provider_unavailable" {
		t.Fatal(reply)
	}
	p.status(nil, false, false)
	ws := awaitTestValue(t, f.ctx, f.peers)
	ws.CloseNow()
}

func TestGrokV3ReconnectAndProviderLoss(t *testing.T) {
	f := newGrokFixture(t, nil, nil)
	old := realPeer(t, f.ln)
	op := beginOperation(old)
	f.watch(f.peers)

	first := testPCM(23, 3)
	sendTurn(old, op, 4, 1, first)
	grokRequest(f, first, "pilot-1")
	f.provider(object{"type": "response.created", "response": object{"id": "r1"}})
	old.reply(5)
	old.c.Close()
	if cancel := f.wsCommand("response.cancel"); cancel["response_id"] != "r1" {
		t.Fatal(cancel)
	}
	f.provider(responsePartDone("r1"))
	f.provider(object{"type": "response.done", "response": object{"id": "r1", "status": "cancelled",
		"output": []object{{"id": "assistant-r1", "type": "message", "role": "assistant",
			"content": []object{{"type": "audio"}}}}}})
	f.wsBarrier()

	current := realPeer(t, f.ln)
	readyPeer(current, op)
	heartbeat(current)
	f.noCreate()

	next := testPCM(25, 7)
	sendTurn(current, op, 6, 2, next)
	grokRequest(f, next, "pilot-2")
	f.provider(object{"type": "response.created", "response": object{"id": "r2"}})
	current.reply(7)
	f.wire.CloseNow()
	if status := current.read("status"); status["operation_id"] != nil || status["reason"] != "provider_lost" {
		t.Fatal(status)
	}
	stopAndStart(current, op, 8, 3, noStopReport())
	if reply := current.read("reply"); reply["result"] == "ok" {
		t.Fatal("lost operation admitted another utterance")
	}
	select {
	case <-f.peers:
		t.Fatal("provider loss automatically opened a new Grok session")
	default:
	}
}

func TestGrokV3BoundedSetupPrelude(t *testing.T) {
	for _, tc := range []struct {
		name    string
		prelude []string
		ready   bool
	}{
		{name: "optional_notices", prelude: []string{"rate_limits.updated", "provider.notice"}, ready: true},
		{name: "too_many", prelude: []string{"provider.notice", "provider.notice", "provider.notice",
			"provider.notice", "provider.notice", "provider.notice", "provider.notice", "provider.notice", "provider.notice"}},
		{name: "explicit_error", prelude: []string{"error"}},
		{name: "untyped", prelude: []string{""}},
		{name: "pre_ack_media", prelude: []string{"response.output_audio.delta"}},
		{name: "pre_ack_item", prelude: []string{"conversation.item.created"}},
		{name: "pre_ack_conversation_activity", prelude: []string{"conversation.updated"}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newGrokFixture(t, nil, nil, tc.prelude...)
			p := realPeer(t, f.ln)
			readyPeer(p, nil)
			p.send(object{"type": "start", "request_id": 3})
			if tc.ready {
				op := p.reply(3)["operation_id"]
				p.status(op, false, false)
				f.watch(f.peers)
				return
			}
			if got := p.read("reply"); got["result"] != "not_ready" || got["reason"] != "provider_unavailable" {
				t.Fatal(got)
			}
			p.status(nil, false, false)
		})
	}
}

func TestGrokV3RejectsUnownedResponse(t *testing.T) {
	t.Run("before_commit_ack", func(t *testing.T) {
		f := newGrokFixture(t, nil, nil)
		p := realPeer(t, f.ln)
		op := beginOperation(p)
		f.watch(f.peers)
		pcm := testPCM(17, 3)
		sendTurn(p, op, 4, 1, pcm)
		f.commit(pcm)
		f.provider(object{"type": "response.created", "response": object{"id": "unowned"}})
		expectInputReply(p, 5, "not_ready")
		p.status(nil, false, false)
		f.expectClosed()
	})
	t.Run("second_response_for_one_commit", func(t *testing.T) {
		f := newGrokFixture(t, nil, nil)
		p := realPeer(t, f.ln)
		op := beginOperation(p)
		f.watch(f.peers)
		pcm := testPCM(17, 3)
		sendTurn(p, op, 4, 1, pcm)
		grokRequest(f, pcm, "pilot")
		f.provider(object{"type": "response.created", "response": object{"id": "owned"}})
		p.reply(5)
		f.provider(object{"type": "response.created", "response": object{"id": "competing"}})
		p.status(nil, false, false)
		f.expectClosed()
	})
	for _, tt := range []struct {
		name  string
		first string
		next  string
	}{
		{name: "second_item_without_ack_id"},
		{name: "second_item_with_new_ack_id", first: "first-ack", next: "second-ack"},
		{name: "second_item_reusing_ack_id", first: "same-ack", next: "same-ack"},
	} {
		t.Run(tt.name, func(t *testing.T) {
			f := newGrokFixture(t, nil, nil)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			pcm := testPCM(17, 3)
			sendTurn(p, op, 4, 1, pcm)
			f.commit(pcm)
			f.provider(object{"type": "input_audio_buffer.committed", "event_id": tt.first, "item_id": "first-pilot"})
			p.reply(5)
			f.provider(object{"type": "input_audio_buffer.committed", "event_id": tt.next, "item_id": "competing-pilot"})
			// The provider may already be sending the unrelated reply while
			// the service closes. None of its PCM may reach the Voice v4 peer.
			_ = writeRealtime(f.ctx, f.wire, object{"type": "response.created", "response": object{"id": "competing"}})
			_ = writeRealtime(f.ctx, f.wire, responsePCM("competing", pcm))
			p.status(nil, false, false)
			f.expectClosed()
		})
	}
}

func TestGrokV3CancelsCommitAcknowledgedAfterDetach(t *testing.T) {
	writerSettled := make(chan net.Conn, 2)
	f := newGrokFixture(t, func(cfg *serviceConfig) {
		cfg.writerSettled = func(conn net.Conn) { writerSettled <- conn }
	}, nil)
	old := realPeer(t, f.ln)
	op := beginOperation(old)
	f.watch(f.peers)
	pcm := testPCM(17, 3)
	sendTurn(old, op, 4, 1, pcm)
	f.commit(pcm)
	old.c.Close()
	awaitTestValue(t, f.ctx, writerSettled)
	f.provider(object{"type": "input_audio_buffer.committed", "item_id": "detached-pilot"})
	f.provider(object{"type": "response.created", "response": object{"id": "detached-reply"}})
	if cancel := f.wsCommand("response.cancel"); cancel["response_id"] != "detached-reply" {
		t.Fatal(cancel)
	}
	grokAudio(f, "detached-reply", 0)
	grokTerminal(f, "detached-reply", "cancelled")
	f.wsBarrier()
	next := realPeer(t, f.ln)
	readyPeer(next, op)
	heartbeat(next)
	f.noCreate()
	sendTurn(next, op, 6, 2, pcm)
	f.commitAfterDeletes(pcm, "detached-pilot", "assistant-detached-reply")
	f.provider(object{"type": "input_audio_buffer.committed", "item_id": "next-pilot"})
	f.provider(object{"type": "response.created", "response": object{"id": "next-reply"}})
	next.reply(7)
	grokPlayback(next, op, grokAudio(f, "next-reply", 0))
	f.wsBarrier()
	f.noCreate()
}

func TestGrokV3CompletedResponseWithoutPCM(t *testing.T) {
	for _, tc := range []struct {
		name        string
		output      []object
		audioDone   bool
		wantSuccess bool
	}{
		{name: "audio_done_without_pcm", audioDone: true},
		{name: "audio_done_with_empty_terminal", audioDone: true, output: []object{}},
		{name: "implicit_empty_terminal"},
		{name: "explicit_empty_terminal", output: []object{}, wantSuccess: true},
		{name: "explicit_text_terminal", output: []object{
			{"id": "assistant-reply", "type": "message", "role": "assistant",
				"content": []object{{"type": "output_text", "text": "synthetic"}}},
		}, wantSuccess: true},
		{name: "text_without_content", output: []object{
			{"id": "assistant-reply", "type": "message", "role": "assistant"},
		}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newGrokFixture(t, nil, nil)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			pcm := testPCM(17, 3)
			sendTurn(p, op, 4, 1, pcm)
			grokRequest(f, pcm, "pilot")
			f.provider(object{"type": "response.created", "response": object{"id": "reply"}})
			p.reply(5)
			if tc.audioDone {
				f.provider(responsePartDone("reply"))
			}
			response := object{"id": "reply", "status": "completed"}
			if tc.output != nil {
				response["output"] = tc.output
			}
			f.provider(object{"type": "response.done", "response": response})
			status := p.read("status")
			if tc.wantSuccess {
				if status["operation_id"] != op || status["reason"] != "response_completed" || status["output_active"] != false {
					t.Fatal(status)
				}
				return
			}
			if status["operation_id"] != nil || status["reason"] != "provider_lost" {
				t.Fatal(status)
			}
			f.expectClosed()
			heartbeat(p)
		})
	}
}

func TestGrokV3LateDeltaAfterAudioDoneBeforePCM(t *testing.T) {
	for _, tc := range []struct {
		name, terminal, badDelta string
		retired                  bool
	}{
		{name: "active_loses_provider"},
		{name: "retired_waits_for_matching_cancellation", retired: true, terminal: "cancelled"},
		{name: "retired_malformed_matching_terminal_loses_provider", retired: true, terminal: "unexpected"},
		{name: "retired_malformed_pcm_loses_provider", retired: true, badDelta: "pcm"},
		{name: "retired_pilot_owned_item_loses_provider", retired: true, badDelta: "pilot_item"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			writerSettled := make(chan net.Conn, 2)
			f := newGrokFixture(t, func(cfg *serviceConfig) {
				cfg.writerSettled = func(conn net.Conn) { writerSettled <- conn }
			}, nil)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			input := testPCM(17, 3)
			sendTurn(p, op, 4, 1, input)
			grokRequest(f, input, "pilot")
			f.provider(object{"type": "response.created", "response": object{"id": "first"}})
			p.reply(5)
			if tc.retired {
				p.c.Close()
				awaitTestValue(t, f.ctx, writerSettled)
				if cancel := f.wsCommand("response.cancel"); cancel["response_id"] != "first" {
					t.Fatal(cancel)
				}
				p = realPeer(t, f.ln)
				readyPeer(p, op)
			}
			f.provider(responsePartDone("first"))
			delta := responsePCM("first", testPCM(72, 23))
			switch tc.badDelta {
			case "pcm":
				delta["delta"] = "!"
			case "pilot_item":
				delta["item_id"] = "pilot"
			}
			f.provider(delta)
			if tc.retired && tc.badDelta != "" {
				// A valid terminal cannot turn an independent media fault into
				// successful settlement. Ignore a write racing provider closure.
				_ = writeRealtime(f.ctx, f.wire, object{"type": "response.done", "response_id": "first", "response": object{"status": "cancelled"}})
			}
			if tc.retired && tc.badDelta == "" {
				grokTerminal(f, "wrong-response", "cancelled")
				f.wsBarrier()
				requestTurn(p, op, 6, 2, true)
				f.noCreate()
				grokTerminal(f, "first", tc.terminal)
			}
			if tc.terminal != "cancelled" {
				if status := p.read("status"); status["operation_id"] != nil || status["reason"] != "provider_lost" {
					t.Fatal(status)
				}
				f.expectClosed()
				heartbeat(p)
				return
			}
			f.wsBarrier()
			next := testPCM(19, 7)
			sendTurn(p, op, 7, 2, next)
			grokRequest(f, next, "next-pilot")
			f.provider(object{"type": "response.created", "response": object{"id": "next"}})
			p.reply(8)
			output := grokPlayback(p, op, grokAudio(f, "next", 0))
			f.provider(responsePartDone("next"))
			grokTerminal(f, "next", "completed")
			if done := p.read("output_done"); done["operation_id"] != op || done["output_id"] != output || done["final_samples"] != float64(72) {
				t.Fatal(done)
			}
			f.wsBarrier()
			f.noCreate()
		})
	}
}

func TestGrokV3BlocksSuccessorUntilPrimarySettles(t *testing.T) {
	f := newGrokFixture(t, nil, nil)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	pcm := testPCM(17, 3)
	sendTurn(p, op, 4, 1, pcm)
	grokRequest(f, pcm, "first-pilot")
	p.reply(5)
	requestTurn(p, op, 6, 2, true)
	f.wsBarrier()
	heartbeat(p)
	f.noCreate()

	f.provider(object{"type": "response.created", "response": object{"id": "first-reply"}})
	first := grokPlayback(p, op, grokAudio(f, "first-reply", 0))
	f.provider(responsePartDone("first-reply"))
	grokTerminal(f, "first-reply", "completed")
	done := p.read("output_done")
	p.send(object{"type": "playback", "operation_id": op, "output_id": first,
		"played_samples": done["final_samples"], "state": "complete"})
	p.status(op, false, false)

	sendTurn(p, op, 7, 2, pcm)
	grokRequest(f, pcm, "second-pilot")
	f.provider(object{"type": "response.created", "response": object{"id": "first-reply"}})
	f.provider(object{"type": "response.created", "response": object{"id": "second-reply"}})
	p.reply(8)
	grokPlayback(p, op, grokAudio(f, "second-reply", 0))
	retired := responsePCM("first-reply", testPCM(48, 11))
	retired["response"] = object{"id": "unrelated-reply"}
	f.provider(retired)
	f.provider(object{"type": "response.done", "response": object{"id": "first-reply", "status": object{"unexpected": true}}})
	f.provider(responsePartDone("second-reply"))
	grokTerminal(f, "second-reply", "completed")
	if done := p.read("output_done"); done["final_samples"] != float64(72) {
		t.Fatal(done)
	}
	f.wsBarrier()
	f.noCreate()
}

func TestGrokV3ScopesConflictingMediaIDs(t *testing.T) {
	for _, tc := range []struct {
		name   string
		top    any
		nested any
		fail   bool
		play   bool
	}{
		{name: "active_envelope_conflicts", top: "active", nested: "different", fail: true},
		{name: "active_nested_conflicts", top: "different", nested: "active", fail: true},
		{name: "active_envelope_with_malformed_nested", top: "active", nested: 12, fail: true},
		{name: "active_nested_with_malformed_envelope", top: 12, nested: "active", fail: true},
		{name: "active_envelope_with_empty_nested", top: "active", nested: "", fail: true},
		{name: "active_nested_with_empty_envelope", top: "", nested: "active", fail: true},
		{name: "active_envelope_with_null_nested", top: "active", nested: nil, fail: true},
		{name: "active_nested_with_null_envelope", top: nil, nested: "active", fail: true},
		{name: "unrelated_conflict_fenced", top: "other", nested: "different"},
		{name: "unrelated_malformed_fenced", top: "other", nested: 12},
		{name: "normal_matching_ids", top: "active", nested: "active", play: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newGrokFixture(t, nil, nil)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			input := testPCM(17, 3)
			sendTurn(p, op, 4, 1, input)
			grokRequest(f, input, "pilot")
			f.provider(object{"type": "response.created", "response": object{"id": "active"}})
			p.reply(5)
			output := grokPlayback(p, op, grokAudio(f, "active", 0))

			second := testPCM(48, 17)
			event := responsePCM("active", second)
			event["response_id"], event["response"] = tc.top, object{"id": tc.nested}
			f.provider(event)
			if tc.fail {
				_ = writeRealtime(f.ctx, f.wire, responsePartDone("active"))
				_ = writeRealtime(f.ctx, f.wire, object{"type": "response.done", "response": object{"id": "active", "status": "completed"}})
				if abort := p.read("output_abort"); abort["output_id"] != output || abort["reason"] != "provider_lost" {
					t.Fatal(abort)
				}
				p.status(nil, false, false)
				f.expectClosed()
				heartbeat(p)
				return
			}

			finalSamples := float64(72)
			if tc.play {
				audio := p.read("output_audio")
				if audio["output_id"] != output || audio["start_sample"] != float64(72) ||
					!bytes.Equal(outputBytes(t, audio), second) {
					t.Fatal(audio)
				}
				finalSamples += 48
			}
			f.provider(responsePartDone("active"))
			grokTerminal(f, "active", "completed")
			if done := p.read("output_done"); done["output_id"] != output || done["final_samples"] != finalSamples {
				t.Fatal(done)
			}
			heartbeat(p)
		})
	}
}

func sendRawGrokDelta(f *realtimeFixture, addressing, item string, pcm []byte) {
	f.t.Helper()
	raw := fmt.Sprintf(`{"type":"response.audio.delta",%s,"item_id":%q,"content_index":0,"delta":%q}`,
		addressing, item, base64.StdEncoding.EncodeToString(pcm))
	if err := f.wire.Write(f.ctx, websocket.MessageText, []byte(raw)); err != nil {
		f.t.Fatal(err)
	}
}

func TestGrokV3ScopesRepeatedRawMediaIDs(t *testing.T) {
	for _, tc := range []struct {
		name, addressing     string
		fail, play, terminal bool
	}{
		{name: "envelope_active_first", addressing: `"response_id":"active","response_id":"other","response":{"id":"different"}`, fail: true},
		{name: "envelope_active_last", addressing: `"response_id":"other","response_id":"active","response":{"id":"active"}`, fail: true},
		{name: "nested_active_first", addressing: `"response_id":"different","response":{"id":"active","id":"other"}`, fail: true},
		{name: "nested_active_last", addressing: `"response_id":"active","response":{"id":"other","id":"active"}`, fail: true},
		{name: "repeated_wrapper", addressing: `"response":{"id":"active"},"response":{"id":"different"}`, fail: true},
		{name: "last_wrapper_contains_active", addressing: `"response":{"id":"other"},"response":{"id":"active"}`, fail: true},
		{name: "escaped_and_folded_keys", addressing: `"respon\u0073e_id":"active","RESPONſE_ID":"other","\u0052esponse":{"id":"different"}`, fail: true},
		{name: "escaped_wrapper_and_nested_id", addressing: `"response":{"\u0069d":"active","ID":"other"},"\u0072esponse":null`, fail: true},
		{name: "equal_repeated_member", addressing: `"response_id":"active","response_id":"active"`, fail: true},
		{name: "repeated_wrappers_without_ids", addressing: `"response_id":"active","response":{},"response":null`, fail: true},
		{name: "terminal_repeated_wrapper", addressing: `"response":{"id":"active","status":"completed"},"response":{"id":"other"}`, fail: true, terminal: true},
		{name: "unrelated_repeats_ignore_payload_ids", addressing: `"response_id":"other","response_id":"different","payload":{"response_id":"active","response":{"id":"active"}}`},
		{name: "normal_dual_ids_ignore_payload_ids", addressing: `"Response_ID":"active","response":{"\u0069d":"active"},"payload":{"id":"other","response_id":"different"}`, play: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newGrokFixture(t, nil, nil)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			input := testPCM(17, 3)
			sendTurn(p, op, 4, 1, input)
			grokRequest(f, input, "pilot")
			f.provider(object{"type": "response.created", "response": object{"id": "active"}})
			p.reply(5)
			output := grokPlayback(p, op, grokAudio(f, "active", 0))
			second := testPCM(48, 17)
			if tc.terminal {
				f.provider(responsePartDone("active"))
				raw := `{"type":"response.done",` + tc.addressing + `}`
				if err := f.wire.Write(f.ctx, websocket.MessageText, []byte(raw)); err != nil {
					t.Fatal(err)
				}
			} else {
				sendRawGrokDelta(f, tc.addressing, "assistant-active", second)
			}
			if tc.fail {
				_ = writeRealtime(f.ctx, f.wire, responsePartDone("active"))
				_ = writeRealtime(f.ctx, f.wire, object{"type": "response.done", "response": object{"id": "active", "status": "completed"}})
				if abort := p.read("output_abort"); abort["output_id"] != output || abort["reason"] != "provider_lost" {
					t.Fatal(abort)
				}
				p.status(nil, false, false)
				f.expectClosed()
				heartbeat(p)
				return
			}
			finalSamples := float64(72)
			if tc.play {
				if audio := p.read("output_audio"); audio["output_id"] != output || audio["start_sample"] != float64(72) ||
					!bytes.Equal(outputBytes(t, audio), second) {
					t.Fatal(audio)
				}
				finalSamples += 48
			}
			f.provider(responsePartDone("active"))
			grokTerminal(f, "active", "completed")
			if done := p.read("output_done"); done["output_id"] != output || done["final_samples"] != finalSamples {
				t.Fatal(done)
			}
			heartbeat(p)
		})
	}
}
