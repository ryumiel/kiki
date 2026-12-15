package voice

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/http"
	"net/netip"
	"os"
	"runtime"
	"strings"
	"sync/atomic"
	"time"

	"github.com/coder/websocket"
	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
	"github.com/ryumiel/kiki/kiki-rio/internal/corewire"
)

// These fixtures reproduce the old two-socket integration transport for
// transport and operation tests. Production Integration uses one verified
// voice connection and publishes Core capabilities through its relay.
const coreVersion = "0.1.0"

type DCSRoute struct {
	control, state, token  string
	controlAddr, stateAddr string
	supervised             bool
	client                 *http.Client
	streamClient           *http.Client
	readyAt                atomic.Int64
	controlGate            chan struct{}
	reconnect              <-chan struct{}
}

// NewDCSRoute pins the existing Core IPC endpoints to a loopback IP. Both
// listeners must belong to the same configured Integration.
func NewDCSRoute(control, state, token string) (*DCSRoute, error) {
	return newDCSRoute(control, state, token, false)
}

// NewSupervisedDCSRoute is used only with IntegrationDCSListener, which
// verifies each native Core socket before transmitting credentials.
func NewSupervisedDCSRoute(control, state string) (*DCSRoute, error) {
	return newDCSRoute(control, state, "", true)
}

func newDCSRoute(control, state, token string, supervised bool) (*DCSRoute, error) {
	ws, wsErr := coremodule.Endpoint(control, "ws", supervised)
	httpURL, httpErr := coremodule.Endpoint(state, "http", supervised)
	if wsErr != nil || httpErr != nil || ws.Hostname() != httpURL.Hostname() || (!supervised && strings.TrimSpace(token) == "") {
		if supervised {
			return nil, errors.New("supervised DCS requires explicit IPv4 Core endpoints on one host")
		}
		return nil, errors.New("DCS requires explicit loopback Core endpoints on one host and an IPC token")
	}
	client, stream := coremodule.HTTPClients(providerIOTimeout)
	if supervised {
		client.Transport = unverifiedCoreTransport{}
		stream.Transport = unverifiedCoreTransport{}
	}
	return &DCSRoute{control: ws.String(), state: strings.TrimSuffix(httpURL.String(), "/"), token: token,
		controlAddr: ws.Host, stateAddr: httpURL.Host, supervised: supervised, client: client, streamClient: stream, controlGate: make(chan struct{}, 1)}, nil
}

type unverifiedCoreTransport struct{}

func (unverifiedCoreTransport) RoundTrip(*http.Request) (*http.Response, error) {
	return nil, errors.New("supervised Core peer verification is unavailable")
}

func (d *DCSRoute) readCredential(ctx context.Context) (string, error) {
	if !d.supervised {
		return d.token, nil
	}
	attachment, _ := ctx.Value(coreAttachmentContextKey{}).(*integrationDCSConn)
	if attachment == nil || attachment.ctx == nil || attachment.token == "" || attachment.ctx.Err() != nil || ctx.Err() != nil {
		return "", errors.New("current DCS attachment is unavailable")
	}
	return attachment.token, nil
}

func (d *DCSRoute) readContext(ctx context.Context) (coreContext, error) {
	return corewire.ReadSnapshot(ctx, d.readJSON)
}
func (d *DCSRoute) readJSON(ctx context.Context, path string, request object, limit int64, result any) error {
	credential, err := d.readCredential(ctx)
	if err != nil {
		return err
	}
	return coremodule.ReadJSON(ctx, d.client, d.state, credential, path, request, limit, result)
}

func (d *DCSRoute) coreReadyAt() *atomic.Int64     { return &d.readyAt }
func (d *DCSRoute) coreControlGate() chan struct{} { return d.controlGate }
func (d *DCSRoute) manualProof() func([]byte, string) bool {
	if d.supervised || strings.TrimSpace(d.token) == "" {
		return nil
	}
	return coremodule.ProofVerifier(d.token)
}

func (d *DCSRoute) openContextStream(ctx context.Context) (*http.Response, error) {
	credential, err := d.readCredential(ctx)
	if err != nil {
		return nil, err
	}
	return coremodule.OpenContextStream(ctx, d.streamClient, d.state, credential)
}

func (d *DCSRoute) connect(ctx context.Context, attachment *integrationDCSConn) (*websocket.Conn, error) {
	return coremodule.RetryConnect(ctx, func(ctx context.Context) (*websocket.Conn, error) {
		if attachment == nil {
			return d.connectOnce(ctx)
		}
		return d.connectAuthorized(ctx, attachment.token, attachment.client)
	})
}

func (d *DCSRoute) connectOnce(ctx context.Context) (*websocket.Conn, error) {
	if d.supervised {
		return nil, errors.New("current DCS attachment is required for Core control")
	}
	return d.connectAuthorized(ctx, d.token, d.client)
}

func (d *DCSRoute) connectAuthorized(ctx context.Context, token string, client *http.Client) (*websocket.Conn, error) {
	return coremodule.Connect(ctx, client, d.control, token, maxLine)
}

func coreRead(ctx context.Context, conn *websocket.Conn) (object, error) {
	kind, raw, err := conn.Read(ctx)
	if err != nil {
		return nil, err
	}
	var message object
	if kind != websocket.MessageText || json.Unmarshal(raw, &message) != nil || message == nil {
		return nil, errors.New("invalid Core message")
	}
	return message, nil
}

const dcsAttachmentPrefix = "integration-dcs:"
const dcsAttachmentSize = len(dcsAttachmentPrefix) + 32

// Both the incoming voice socket and outgoing Core socket are checked against
// the retained launcher. The Core independently confirms its attachment grant.
func IntegrationDCSListener(ctxForLaunch context.Context, ln net.Listener, route *DCSRoute, ownsVoice func(net.Conn) bool, ownsCore func(context.Context, net.Conn) bool) net.Listener {
	transport := http.DefaultTransport.(*http.Transport).Clone()
	transport.Proxy = nil
	transport.DisableKeepAlives = true
	transport.ResponseHeaderTimeout = providerIOTimeout
	dial := transport.DialContext
	transport.DialContext = func(request context.Context, network, addr string) (net.Conn, error) {
		if addr != route.controlAddr && addr != route.stateAddr {
			return nil, errors.New("unexpected Core endpoint")
		}
		// net/http detaches the dial from the request deadline. Bound native
		// peer discovery separately and cancel it when this launch retires.
		ctx, cancel := context.WithTimeout(request, dcsCorePeerTimeout)
		defer cancel()
		stop := context.AfterFunc(ctxForLaunch, cancel)
		defer stop()
		if err := ctxForLaunch.Err(); err != nil {
			return nil, err
		}
		conn, err := dial(ctx, network, addr)
		if err != nil {
			return nil, err
		}
		if !sameHostCoreSocket(conn, addr) {
			conn.Close()
			return nil, errors.New("Core connection is outside the configured local endpoint")
		}
		// The fixture reports ownership once the peer has accepted this
		// connection. A negative result is final for this socket.
		if !ownsCore(ctx, conn) {
			conn.Close()
			return nil, errors.New("Core connection is outside the supervised launch")
		}
		if err := ctx.Err(); err != nil {
			conn.Close()
			return nil, err
		}
		return conn, nil
	}
	// Snapshot, query and context-stream clients carry the general Core IPC
	// credential. They must verify the HTTP listener independently of WS.
	route.client.Transport = transport
	route.streamClient.Transport = transport
	return &integrationDCSListener{Listener: ln, ctx: ctxForLaunch, route: route, owns: ownsVoice}
}

func sameHostCoreSocket(conn net.Conn, expected string) bool {
	address, err := netip.ParseAddrPort(expected)
	local, localOK := conn.LocalAddr().(*net.TCPAddr)
	peer, peerOK := conn.RemoteAddr().(*net.TCPAddr)
	if err != nil || !address.Addr().Is4() || !localOK || !peerOK || address.Port() == 0 {
		return false
	}
	l, p := local.AddrPort(), peer.AddrPort()
	localMatches := l.Addr().Unmap() == address.Addr() || (address.Addr().IsLoopback() && l.Addr().Unmap().IsLoopback())
	return localMatches && p.Addr().Unmap() == address.Addr() &&
		l.Port() != 0 && l.Port() != p.Port() && p.Port() == address.Port()
}

type integrationDCSListener struct {
	net.Listener
	ctx   context.Context
	route *DCSRoute
	owns  func(net.Conn) bool
}

func (l *integrationDCSListener) Accept() (net.Conn, error) {
	for {
		conn, err := l.Listener.Accept()
		if err != nil {
			return nil, err
		}
		if l.owns(conn) {
			if attachment := l.authorize(conn); attachment != nil {
				return attachment, nil
			}
		}
		conn.Close()
	}
}

func (l *integrationDCSListener) authorize(conn net.Conn) *integrationDCSConn {
	ctx, cancel := context.WithTimeout(l.ctx, time.Second)
	defer cancel()
	deadline, _ := ctx.Deadline()
	if conn.SetReadDeadline(deadline) != nil {
		return nil
	}
	var preface [dcsAttachmentSize + 1]byte
	if _, err := io.ReadFull(conn, preface[:]); err != nil || preface[dcsAttachmentSize] != '\n' {
		return nil
	}
	token := string(preface[:dcsAttachmentSize])
	if !strings.HasPrefix(token, dcsAttachmentPrefix) {
		return nil
	}
	probe, err := l.route.connectAuthorized(ctx, token, l.route.client)
	if err != nil {
		return nil
	}
	probe.CloseNow()
	if ctx.Err() != nil || conn.SetReadDeadline(time.Time{}) != nil {
		return nil
	}
	lifetime, retire := context.WithCancel(l.ctx)
	return &integrationDCSConn{Conn: conn, token: token, client: l.route.client, ctx: lifetime, cancel: retire}
}
func (t *dcsTurn) callCoreTool(ctx, settlement context.Context, call calls.Call, args object, baseline coreContext, pending **dcsObservation) object {
	return fixtureCoreTurn(t).Call(ctx, t.route.readJSON, t.writePermit(settlement), t.invocation(call), args, baseline, pending)
}

func (t *dcsTurn) qualifyResult(ctx context.Context, call calls.Call, result object, pending *dcsObservation) object {
	if !t.readOnly(call.Name) || pending == nil {
		return result
	}
	return fixtureCoreTurn(t).QualifyResult(ctx, t.route.readJSON, result, pending)
}

func (d *DCSRoute) composeTurn(input coreTurnInput) *dcsTurn {
	return composeCoreTurn(d, input, &coremodule.Turn{})
}
func (t *dcsTurn) loadCoreCatalog(ctx context.Context, baseline coreContext) error {
	return fixtureCoreTurn(t).LoadCatalog(ctx, t.route.readJSON, baseline)
}

type ownedCoreCatalog = coremodule.Catalog

func fixtureCoreTurn(t *dcsTurn) *coremodule.Turn {
	if t.core == nil {
		t.core = &coremodule.Turn{}
	}
	return t.core.(*coremodule.Turn)
}

type fixtureDirectTurn = coremodule.Turn

func (d *DCSRoute) watchContext(ctx context.Context, start chan<- struct{}, emit func(*coreContext) bool, timer ...func(string, string) bool) {
	watchCoreContext(ctx, d, start, emit, timer...)
}

func watchCoreContext(ctx context.Context, route *DCSRoute, initialized chan<- struct{}, emit func(*coreContext) bool, timer ...func(string, string) bool) {
	first := true
	for ctx.Err() == nil {
		initial, stop := context.WithTimeout(ctx, time.Second)
		snapshot, err := route.readContext(initial)
		stop()
		ok := true
		if err == nil && snapshot.Valid() {
			ok = emit(&snapshot)
		}
		if first {
			close(initialized)
			first = false
		}
		if !ok || ctx.Err() != nil {
			break
		}
		streamCoreContext(ctx, route, emit, timer...)
		if ctx.Err() != nil || !emit(nil) {
			break
		}
		// Only the fixture that caused a disconnect may release a retry.
		// An unexpected transport failure cannot become a hot reconnect loop.
		select {
		case <-route.reconnect:
		case <-ctx.Done():
			return
		}
	}
	if first {
		close(initialized)
	}
}

func streamCoreContext(ctx context.Context, route *DCSRoute, emit func(*coreContext) bool, timer ...func(string, string) bool) {
	response, err := route.openContextStream(ctx)
	if err != nil {
		return
	}
	defer response.Body.Close()
	if response.StatusCode != http.StatusOK || !strings.HasPrefix(response.Header.Get("Content-Type"), "text/event-stream") {
		return
	}
	reader := bufio.NewScanner(response.Body)
	reader.Buffer(make([]byte, 4096), 4<<20)
	var sequence uint64
	var instance string
	for reader.Scan() {
		data, found := strings.CutPrefix(reader.Text(), "data:")
		if !found {
			continue
		}
		var frame struct {
			Type    string `json:"type"`
			Payload struct {
				Kind     string `json:"kind"`
				Version  int    `json:"version"`
				Instance string `json:"core_instance_id"`
				Sequence uint64 `json:"event_sequence"`
				Event    struct {
					Kind     string      `json:"kind"`
					Snapshot coreContext `json:"snapshot"`
					TimerID  string      `json:"timer_id"`
				} `json:"event"`
			} `json:"payload"`
		}
		if json.Unmarshal([]byte(data), &frame) != nil {
			return
		}
		event := frame.Payload
		if frame.Type == "status" && event.Kind == "resync_required" {
			return
		}
		if frame.Type != "event" || event.Kind != "context_event" {
			continue
		}
		if event.Version != 1 || event.Instance == "" {
			return
		}
		if instance == "" {
			if event.Event.Kind != "snapshot" {
				return
			}
		} else if instance != event.Instance || event.Sequence > sequence+1 {
			return
		} else if event.Sequence <= sequence {
			continue
		}
		instance, sequence = event.Instance, event.Sequence
		if event.Event.Kind == "snapshot" {
			snapshot := event.Event.Snapshot
			if !snapshot.Valid() || snapshot.Binding.Instance != instance || !emit(&snapshot) {
				return
			}
		} else if event.Event.Kind == "mission_timer_elapsed" && len(timer) > 0 {
			if event.Event.TimerID == "" || !timer[0](event.Instance, event.Event.TimerID) {
				return
			}
		}
	}
}

func serveCoreGrok(ctx context.Context, ln net.Listener, key string, route coreRoute, credentialDiagnostics bool) error {
	options, err := dcsGrokOptions(runtime.GOOS, os.Getenv)
	if err != nil {
		return err
	}
	return serveGrok(ctx, ln, key, options, func(setup grokSetup) serviceConfig {
		config := grokServiceConfig(setup.connect, nil)
		config.mode, config.dcs = "dcs", route
		config.credentialDiagnostics = credentialDiagnostics
		return config
	})
}
