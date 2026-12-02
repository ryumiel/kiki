package voice

import (
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"math/big"
	"net"
	"net/http"
	"net/http/httptest"
	"reflect"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
)

const fixtureAuthPath = "synthetic-source-location-816"
const fixtureEphemeral = "synthetic-temporary-816"

type setupFixtureOptions struct {
	configure       func(*serviceConfig)
	wrapListener    func(net.Listener) net.Listener
	lifecycle       *Lifecycle
	read            sourceReader
	now             func() time.Time
	timeout         time.Duration
	mintBody        string
	status          int
	mintLocation    bool
	mintRedirect    bool
	upgradeRedirect bool
	selection       []string
	mintReceived    chan struct{}
	mintRelease     <-chan struct{}
	mintFinished    chan struct{}
	lateUpgrade     func(*http.Response)
}

type setupFixture struct {
	t *testing.T
	*realtimeFixture
	setup        personalSetup
	stop         func()
	readCount    atomic.Int32
	mintCount    atomic.Int32
	upgradeCount atomic.Int32
	redirects    atomic.Int32
	deadlines    chan time.Time
}

// Alter only the response selection in negative tests; framing and TLS
// upgrade still run through the real WebSocket implementations.
type setupSelectionWriter struct {
	http.ResponseWriter
	selected []string
}

func (w setupSelectionWriter) Unwrap() http.ResponseWriter { return w.ResponseWriter }

func (w setupSelectionWriter) WriteHeader(code int) {
	if code == http.StatusSwitchingProtocols && w.selected != nil {
		w.Header().Del("Sec-WebSocket-Protocol")
		for _, selection := range w.selected {
			w.Header().Add("Sec-WebSocket-Protocol", selection)
		}
	}
	w.ResponseWriter.WriteHeader(code)
}

type observeSetupTransport struct {
	base        http.RoundTripper
	deadlines   chan<- time.Time
	lateUpgrade func(*http.Response)
}

func (o observeSetupTransport) RoundTrip(req *http.Request) (*http.Response, error) {
	deadline, _ := req.Context().Deadline()
	o.deadlines <- deadline
	resp, err := o.base.RoundTrip(req)
	if err == nil && resp.StatusCode == http.StatusSwitchingProtocols && o.lateUpgrade != nil {
		o.lateUpgrade(resp)
	}
	return resp, err
}

func newSetupFixture(t *testing.T, options setupFixtureOptions) *setupFixture {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 6*time.Second)
	t.Cleanup(cancel)
	peers := make(chan *websocket.Conn, 4)
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	if options.wrapListener != nil {
		ln = options.wrapListener(ln)
	}
	f := &setupFixture{
		t: t, deadlines: make(chan time.Time, 16),
		realtimeFixture: &realtimeFixture{t: t, ctx: ctx, ln: ln, commands: make(chan object, 32), peers: peers},
	}
	now := options.now
	if now == nil {
		now = time.Now
	}
	server := httptest.NewUnstartedServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/v1/realtime/client_secrets":
			f.mintCount.Add(1)
			var request object
			if r.Method != http.MethodPost || r.Host != "api.openai.com" ||
				r.Header.Get("Authorization") != "Bearer "+syntheticPersonalToken ||
				r.Header.Get("Content-Type") != "application/json" ||
				json.NewDecoder(r.Body).Decode(&request) != nil ||
				!reflect.DeepEqual(request, object{"session": object{"type": "realtime", "model": personalModel}}) {
				t.Error("mint request differed from the personal route")
			}
			if options.mintReceived != nil {
				close(options.mintReceived)
				defer close(options.mintFinished)
				select {
				case <-options.mintRelease:
				case <-ctx.Done():
					return
				}
			}
			if options.mintRedirect {
				http.Redirect(w, r, "https://redirect.invalid/redirect-target", http.StatusTemporaryRedirect)
				return
			}
			if options.mintLocation {
				w.Header().Set("Location", "https://redirect.invalid/redirect-target")
			}
			if options.status != 0 {
				w.WriteHeader(options.status)
			}
			if options.mintBody != "" {
				fmt.Fprint(w, options.mintBody)
			} else {
				json.NewEncoder(w).Encode(ephemeralCredential{Value: fixtureEphemeral, Expires: float64(now().Add(time.Minute).Unix())})
			}
		case "/v1/realtime":
			f.upgradeCount.Add(1)
			offered := strings.Split(r.Header.Get("Sec-WebSocket-Protocol"), ",")
			exactOffer := len(offered) == 2 && strings.TrimSpace(offered[0]) == "realtime" &&
				strings.TrimSpace(offered[1]) == "openai-insecure-api-key."+fixtureEphemeral
			if r.Method != http.MethodGet || r.Host != "api.openai.com" ||
				r.URL.RawQuery != "model="+personalModel || !exactOffer ||
				r.Header.Get("Authorization") != "" || r.Header.Get("Sec-WebSocket-Extensions") != "" {
				t.Error("upgrade request differed from the personal route")
			}
			if options.upgradeRedirect {
				http.Redirect(w, r, "https://redirect.invalid/redirect-target", http.StatusTemporaryRedirect)
				return
			}
			ws, err := websocket.Accept(setupSelectionWriter{w, options.selection}, r,
				&websocket.AcceptOptions{Subprotocols: []string{"realtime"}})
			if err != nil {
				t.Error("could not accept local WSS upgrade")
				return
			}
			select {
			case peers <- ws:
			case <-ctx.Done():
				ws.CloseNow()
			}
		case "/redirect-target":
			f.redirects.Add(1)
			t.Error("redirect target unexpectedly contacted")
		default:
			t.Error("unexpected local provider request")
			w.WriteHeader(http.StatusBadRequest)
		}
	}))
	// TLS and hostname verification still run against the logical provider host.
	// Only the socket address is routed to localhost in this test transport.
	privateKey, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	cert := &x509.Certificate{
		SerialNumber: big.NewInt(1), DNSNames: []string{"api.openai.com", "redirect.invalid"},
		NotBefore: time.Now().Add(-time.Hour), NotAfter: time.Now().Add(time.Hour),
		BasicConstraintsValid: true, IsCA: true, KeyUsage: x509.KeyUsageDigitalSignature | x509.KeyUsageCertSign,
		ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth},
	}
	der, err := x509.CreateCertificate(rand.Reader, cert, cert, &privateKey.PublicKey, privateKey)
	if err != nil {
		t.Fatal(err)
	}
	trusted, err := x509.ParseCertificate(der)
	if err != nil {
		t.Fatal(err)
	}
	roots := x509.NewCertPool()
	roots.AddCert(trusted)
	server.TLS = &tls.Config{Certificates: []tls.Certificate{{Certificate: [][]byte{der}, PrivateKey: privateKey}}}
	server.StartTLS()
	t.Cleanup(server.Close)
	address := server.Listener.Addr().String()
	transport := &http.Transport{
		TLSClientConfig:   &tls.Config{RootCAs: roots},
		DisableKeepAlives: true,
		DialContext: func(ctx context.Context, network, addressRequested string) (net.Conn, error) {
			if addressRequested != "api.openai.com:443" && addressRequested != "redirect.invalid:443" {
				return nil, errors.New("non-fixture address")
			}
			return (&net.Dialer{}).DialContext(ctx, network, address)
		},
	}
	t.Cleanup(transport.CloseIdleConnections)
	read := func(ctx context.Context, path string) (string, error) {
		f.readCount.Add(1)
		if path != fixtureAuthPath {
			t.Error("source was not the explicit synthetic path")
		}
		if options.read != nil {
			return options.read(ctx, path)
		}
		return syntheticPersonalToken, nil
	}
	f.setup = newPersonalSetup(fixtureAuthPath, read, observeSetupTransport{
		base: transport, deadlines: f.deadlines, lateUpgrade: options.lateUpgrade,
	}, now)
	f.stop = sync.OnceFunc(startTestVoice(t, ctx, func(ctx context.Context) error {
		cfg := f.setup.serviceConfig(nil, options.lifecycle)
		if options.timeout > 0 {
			cfg.setupTimeout = options.timeout
		}
		if options.configure != nil {
			options.configure(&cfg)
		}
		return serveVoice(ctx, ln, cfg)
	}))
	t.Cleanup(f.stop)
	return f
}

func (f *setupFixture) expectCounts(source, mint, upgrade int32) {
	f.t.Helper()
	if f.readCount.Load() != source || f.mintCount.Load() != mint ||
		f.upgradeCount.Load() != upgrade || f.redirects.Load() != 0 {
		f.t.Fatalf("provider phase counts read=%d mint=%d upgrade=%d redirect=%d",
			f.readCount.Load(), f.mintCount.Load(), f.upgradeCount.Load(), f.redirects.Load())
	}
}

func (f *setupFixture) expectEffectiveUpdate(expected object) {
	f.t.Helper()
	update := f.wsCommand("session.update")
	if !reflect.DeepEqual(update["session"], fixtureGeneralSession(expected)) {
		f.t.Fatal("effective setup request did not match the General profile")
	}
}

func (f *setupFixture) confirm(prompts object) {
	f.t.Helper()
	f.provider(object{"type": "session.updated", "session": fixtureGeneralSession(prompts)})
}

// The peer owns its contract fixture independently of the connector. In
// particular, building the reply with the client's builder would hide an
// outgoing prompt, rate or profile regression from both peer assertions.
func fixtureGeneralSession(prompts object) object {
	text := "You are Kiki, a general conversation companion.\n" +
		"Keep responses brief and use English for push-to-talk conversation.\n" +
		"You cannot act on external systems or access live cockpit state.\n" +
		"Do not claim to perform external actions or access live systems.\n" +
		"When explicitly asked for real-world time, use a timestamp from this request's device clock result and identify it as the capturing device's local time.\n" +
		"If there is no device clock result yet and the device clock function is offered, call it.\n" +
		"If the function is not offered or the result has no timestamp, say the capturing device's clock is unavailable and do not substitute another clock."
	if value, ok := prompts["user_profile"].(string); ok && value != "" {
		text = fmt.Sprintf("%s\n\nUser profile:\n%s", text, value)
	}
	if value, ok := prompts["ai_persona"].(string); ok && value != "" {
		text = fmt.Sprintf("%s\n\nAI persona:\n%s", text, value)
	}
	return object{
		"type": "realtime", "model": "gpt-realtime-2.1", "instructions": text, "tools": []any{},
		"audio": object{
			"input": object{
				"format":         object{"type": "audio/pcm", "rate": float64(24000)},
				"turn_detection": nil, "transcription": object{"model": "gpt-4o-mini-transcribe"},
			},
			"output": object{"format": object{"type": "audio/pcm", "rate": float64(24000)}, "voice": "marin"},
		},
	}
}

func TestPersonalSetupTLSRoundTrip(t *testing.T) {
	f := newSetupFixture(t, setupFixtureOptions{})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	heartbeat(p)
	f.expectCounts(0, 0, 0)
	prompts := object{"user_profile": "synthetic profile", "ai_persona": "synthetic persona"}
	p.send(object{"type": "start", "request_id": 3, "prompts": prompts})
	f.watch(f.peers)
	f.expectEffectiveUpdate(prompts)
	f.provider(object{"type": "session.created"})
	f.wsBarrier()
	heartbeat(p)
	f.confirm(prompts)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	f.expectCounts(1, 1, 1)
	a, b := <-f.deadlines, <-f.deadlines
	if a.IsZero() || !a.Equal(b) {
		t.Fatal("mint and upgrade did not share one absolute deadline")
	}

	input, output := testPCM(19, 13), testPCM(21, 17)
	sendTurn(p, op, 4, 1, input)
	token := f.create(input)
	p.reply(5)
	f.provider(responseCreated("setup-response", token))
	f.provider(responsePCM("setup-response", output))
	p.status(op, false, true)
	m := p.read("output_audio")
	if m["pcm_base64"] != base64.StdEncoding.EncodeToString(output) {
		t.Fatal("unexpected output PCM")
	}
	f.provider(responsePartDone("setup-response"))
	f.provider(responseTerminal("setup-response"))
	p.read("output_done")
	p.send(object{"type": "playback", "operation_id": op, "output_id": m["output_id"], "state": "complete", "played_samples": len(output) / 2})
	p.status(op, false, false)
	p.send(object{"type": "start", "request_id": 6})
	expectInputReply(p, 6, "busy")
	p.c.Close()
	next := replacementPeer(t, f.ln, f.ctx)
	readyPeer(next, op)
	f.expectCounts(1, 1, 1)
	next.send(object{"type": "end", "request_id": 4, "operation_id": op})
	next.reply(4)
	next.status(nil, false, false)
	f.expectClosed()
}

func TestPersonalSetupPendingReattach(t *testing.T) {
	now := func() time.Time { return time.Unix(1_770_000_000, 0) }
	f := newSetupFixture(t, setupFixtureOptions{
		now: now, mintBody: `{"client_secret":{"value":"synthetic-temporary-816","expires_at":1770000030}}`,
	})
	a := realPeer(t, f.ln)
	readyPeer(a, nil)
	prompts := object{"user_profile": "original synthetic profile"}
	a.send(object{"type": "start", "request_id": 7, "prompts": prompts})
	f.watch(f.peers)
	f.expectEffectiveUpdate(prompts)
	a.c.Close()
	b := replacementPeer(t, f.ln, f.ctx)
	heartbeat(b)
	f.expectCounts(1, 1, 1)
	f.confirm(prompts)
	status := b.read("status")
	op, ok := status["operation_id"].(string)
	if !ok || len(op) != 32 || status["provider"] != "ready" ||
		status["next_utterance_id"] != float64(1) {
		t.Fatal(status)
	}
	heartbeat(b)
	f.expectCounts(1, 1, 1)
	b.send(object{"type": "end", "request_id": 3, "operation_id": op})
	b.reply(3)
	b.status(nil, false, false)
	f.expectClosed()
}

func TestPersonalSetupPendingEndClosesSocket(t *testing.T) {
	f := newSetupFixture(t, setupFixtureOptions{})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	f.expectEffectiveUpdate(nil)
	p.send(object{"type": "end", "request_id": 4, "operation_id": nil})
	p.reply(4)
	p.status(nil, false, false)
	f.expectClosed()
	heartbeat(p)
	f.expectCounts(1, 1, 1)
}

func TestPersonalSetupRejectsBeforeReadiness(t *testing.T) {
	stableNow := time.Unix(1_770_000_000, 0)
	for _, tc := range []struct {
		name             string
		options          setupFixtureOptions
		wantMint, wantWS int32
		observePeer      bool
	}{
		{"source", setupFixtureOptions{read: func(context.Context, string) (string, error) {
			return "", errors.New("source unavailable: " + fixtureAuthPath + " " + syntheticPersonalToken)
		}}, 0, 0, false},
		{"mint-status", setupFixtureOptions{status: 401, mintBody: syntheticPersonalToken}, 1, 0, false},
		{"mint-redirect", setupFixtureOptions{mintRedirect: true}, 1, 0, false},
		{"mint-success-with-location", setupFixtureOptions{mintLocation: true}, 1, 0, false},
		{"mint-oversize", setupFixtureOptions{mintBody: strings.Repeat("x", maxLine+1)}, 1, 0, false},
		{"mint-malformed", setupFixtureOptions{mintBody: "{"}, 1, 0, false},
		{"mint-uppercase", setupFixtureOptions{now: func() time.Time { return stableNow }, mintBody: `{"VALUE":"synthetic-temporary-816","EXPIRES_AT":1770000030}`}, 1, 0, false},
		{"expiry-too-short", setupFixtureOptions{now: func() time.Time { return stableNow }, mintBody: `{"value":"synthetic-temporary-816","expires_at":1770000009}`}, 1, 0, false},
		{"expiry-wrong-unit", setupFixtureOptions{now: func() time.Time { return stableNow }, mintBody: `{"value":"synthetic-temporary-816","expires_at":1770000015000}`}, 1, 0, false},
		{"upgrade-redirect", setupFixtureOptions{upgradeRedirect: true}, 1, 1, false},
		{"selection-missing", setupFixtureOptions{selection: []string{}}, 1, 1, true},
		{"selection-case", setupFixtureOptions{selection: []string{"REALTIME"}}, 1, 1, true},
		{"selection-duplicate", setupFixtureOptions{selection: []string{"realtime", "realtime"}}, 1, 1, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newSetupFixture(t, tc.options)
			p := realPeer(t, f.ln)
			readyPeer(p, nil)
			p.send(object{"type": "start", "request_id": 3, "prompts": object{"ai_persona": "sensitive-synthetic-prompt"}})
			if tc.observePeer {
				f.watch(f.peers)
			}
			m := p.read("reply")
			if !reflect.DeepEqual(m, object{"type": "reply", "request_id": float64(3), "operation_id": nil, "result": "not_ready", "reason": "provider_unavailable"}) {
				t.Fatal("setup failure did not use the sanitized reply")
			}
			p.status(nil, false, false)
			if tc.observePeer {
				f.expectClosed()
			}
			heartbeat(p)
			f.expectCounts(1, tc.wantMint, tc.wantWS)
		})
	}
}

func TestPersonalSetupEffectiveConfigFailure(t *testing.T) {
	for _, scenario := range []string{"mismatch", "case-alias-model", "case-alias-nested", "invalid-frame", "provider-error", "timeout"} {
		t.Run(scenario, func(t *testing.T) {
			setupTimeout := 2500 * time.Millisecond
			if scenario == "timeout" {
				setupTimeout = 400 * time.Millisecond
			}
			f := newSetupFixture(t, setupFixtureOptions{timeout: setupTimeout})
			p := realPeer(t, f.ln)
			readyPeer(p, nil)
			p.send(object{"type": "start", "request_id": 3})
			f.watch(f.peers)
			f.expectEffectiveUpdate(nil)
			if scenario == "mismatch" {
				changed := fixtureGeneralSession(nil)
				changed["audio"].(object)["input"].(object)["transcription"] = object{"model": "synthetic-mismatch"}
				f.provider(object{"type": "session.updated", "session": changed})
			}
			if strings.HasPrefix(scenario, "case-alias") {
				raw, err := json.Marshal(fixtureGeneralSession(nil))
				if err != nil {
					t.Fatal(err)
				}
				from := `"model":"gpt-realtime-2.1"`
				to := `"model":"wrong","MODEL":"gpt-realtime-2.1"`
				if scenario == "case-alias-nested" {
					from = `"voice":"marin"`
					to = `"voice":"wrong","VOICE":"marin"`
				}
				bogus := strings.Replace(string(raw), from, to, 1)
				if bogus == string(raw) {
					t.Fatal("could not create effective alias fixture")
				}
				f.provider(object{"type": "session.updated", "session": json.RawMessage(bogus)})
			}
			if scenario == "invalid-frame" {
				if err := f.wire.Write(f.ctx, websocket.MessageText, []byte("{malformed-synthetic")); err != nil {
					t.Fatal("could not send synthetic malformed frame")
				}
			}
			if scenario == "provider-error" {
				f.provider(object{"type": "error", "error": object{"message": "synthetic-only-upstream-diagnostic"}})
			}
			if scenario != "timeout" {
				if err := p.c.SetReadDeadline(time.Now().Add(time.Second)); err != nil {
					t.Fatal(err)
				}
			}
			if m := p.read("reply"); !reflect.DeepEqual(m, object{
				"type": "reply", "request_id": float64(3), "operation_id": nil,
				"result": "not_ready", "reason": "provider_unavailable",
			}) {
				t.Fatal("setup failure did not use the sanitized reply")
			}
			p.status(nil, false, false)
			f.expectClosed()
			f.expectCounts(1, 1, 1)
		})
	}
}

func TestPersonalSetupDiscardsLateMintResponse(t *testing.T) {
	received, release, finished := make(chan struct{}), make(chan struct{}), make(chan struct{})
	resume := sync.OnceFunc(func() { close(release) })
	f := newSetupFixture(t, setupFixtureOptions{
		timeout: 750 * time.Millisecond, mintReceived: received, mintRelease: release, mintFinished: finished,
	})
	t.Cleanup(resume)
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	select {
	case <-received:
	case <-f.ctx.Done():
		t.Fatal("local HTTPS mint did not reach the response barrier")
	}
	expectInputReply(p, 3, "not_ready")
	p.status(nil, false, false)
	resume()
	select {
	case <-finished:
	case <-f.ctx.Done():
		t.Fatal("late HTTPS mint did not finish")
	}
	heartbeat(p)
	f.expectCounts(1, 1, 0)
}

func TestPersonalSetupDisposesLateSuccessfulUpgrade(t *testing.T) {
	held, release := make(chan struct{}), make(chan struct{})
	resume := sync.OnceFunc(func() { close(release) })
	f := newSetupFixture(t, setupFixtureOptions{
		timeout: 750 * time.Millisecond,
		lateUpgrade: func(*http.Response) {
			close(held)
			<-release
		},
	})
	t.Cleanup(resume)
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	select {
	case <-held:
	case <-f.ctx.Done():
		t.Fatal("local TLS upgrade did not return a real 101")
	}
	f.watch(f.peers)
	expectInputReply(p, 3, "not_ready")
	p.status(nil, false, false)
	resume()
	f.expectClosed() // Any session.update would be unexpected.
	heartbeat(p)
	f.expectCounts(1, 1, 1)
}

func TestPersonalSetupShortensEligibilityBeforeUpgrade(t *testing.T) {
	stable := time.Unix(1_770_000_000, 0)
	var calls atomic.Int32
	now := func() time.Time {
		if calls.Add(1) == 1 {
			return stable
		}
		return stable.Add(6 * time.Second)
	}
	f := newSetupFixture(t, setupFixtureOptions{
		now: now, mintBody: `{"client_secret":{"value":"synthetic-temporary-816","expires_at":1770000015}}`,
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	expectInputReply(p, 3, "not_ready")
	p.status(nil, false, false)
	f.expectCounts(1, 1, 0)
}

func TestPersonalSetupDeadlineReleasesOwnerWhileSourceHeld(t *testing.T) {
	for _, shutDown := range []bool{false, true} {
		t.Run(fmt.Sprint(shutDown), func(t *testing.T) {
			entered, release := make(chan struct{}), make(chan struct{})
			releaseOnce := sync.OnceFunc(func() { close(release) })
			var calls atomic.Int32
			f := newSetupFixture(t, setupFixtureOptions{timeout: 500 * time.Millisecond, read: func(context.Context, string) (string, error) {
				if calls.Add(1) == 1 {
					close(entered)
					<-release // The synthetic native call deliberately ignores cancellation.
				}
				return syntheticPersonalToken, nil
			}})
			t.Cleanup(releaseOnce)
			p := realPeer(t, f.ln)
			readyPeer(p, nil)
			p.send(object{"type": "start", "request_id": 3})
			select {
			case <-entered:
			case <-f.ctx.Done():
				t.Fatal("source not entered")
			}
			expectInputReply(p, 3, "not_ready")
			p.status(nil, false, false)
			p.send(object{"type": "start", "request_id": 4})
			expectInputReply(p, 4, "not_ready")
			p.status(nil, false, false)
			f.expectCounts(1, 0, 0)
			if shutDown {
				f.stop()
				releaseOnce()
				return
			}
			releaseOnce()
			for len(f.setup.source.slot) != 0 {
				select {
				case <-f.ctx.Done():
					t.Fatal("native source slot remained held")
				case <-time.After(time.Millisecond):
				}
			}
			p.send(object{"type": "start", "request_id": 5})
			f.watch(f.peers)
			f.expectEffectiveUpdate(nil)
			f.confirm(nil)
			op := p.reply(5)["operation_id"]
			p.status(op, false, false)
			f.expectCounts(2, 1, 1)
		})
	}
}
