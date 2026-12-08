package voice

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"strings"
	"sync/atomic"
	"time"

	"github.com/coder/websocket"
)

const coreVersion = "0.1.0"

type DCSRoute struct {
	control, state, token  string
	controlAddr, stateAddr string
	supervised             bool
	client                 *http.Client
	streamClient           *http.Client
	readyAt                atomic.Int64
	controlGate            chan struct{}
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
	ws, wsErr := coreEndpoint(control, "ws", supervised)
	httpURL, httpErr := coreEndpoint(state, "http", supervised)
	if wsErr != nil || httpErr != nil || ws.Hostname() != httpURL.Hostname() || (!supervised && strings.TrimSpace(token) == "") {
		if supervised {
			return nil, errors.New("supervised DCS requires explicit IPv4 Core endpoints on one host")
		}
		return nil, errors.New("DCS requires explicit loopback Core endpoints on one host and an IPC token")
	}
	client := &http.Client{
		Timeout: providerIOTimeout,
		CheckRedirect: func(*http.Request, []*http.Request) error {
			return http.ErrUseLastResponse
		},
	}
	stream := *client
	stream.Timeout = 0
	transport := http.DefaultTransport.(*http.Transport).Clone()
	transport.ResponseHeaderTimeout = providerIOTimeout
	stream.Transport = transport
	if supervised {
		client.Transport = unverifiedCoreTransport{}
		stream.Transport = unverifiedCoreTransport{}
	}
	return &DCSRoute{control: ws.String(), state: strings.TrimSuffix(httpURL.String(), "/"), token: token,
		controlAddr: ws.Host, stateAddr: httpURL.Host, supervised: supervised, client: client, streamClient: &stream, controlGate: make(chan struct{}, 1)}, nil
}

type unverifiedCoreTransport struct{}

func (unverifiedCoreTransport) RoundTrip(*http.Request) (*http.Response, error) {
	return nil, errors.New("supervised Core peer verification is unavailable")
}

type coreAttachmentContextKey struct{}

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

func coreEndpoint(raw, scheme string, supervised bool) (*url.URL, error) {
	u, err := url.Parse(raw)
	if err != nil || u.Scheme != scheme || u.Port() == "" ||
		u.User != nil || u.RawQuery != "" || u.Fragment != "" || (u.Path != "" && u.Path != "/") {
		return nil, errors.New("invalid Core endpoint")
	}
	ip := net.ParseIP(u.Hostname())
	valid := ip.IsLoopback()
	if supervised {
		valid = !strings.Contains(u.Hostname(), ":") && ip.To4() != nil && (valid || ip.IsGlobalUnicast() || ip.IsLinkLocalUnicast())
	}
	if !valid {
		return nil, errors.New("invalid Core endpoint address")
	}
	return u, nil
}

type coreBinding struct {
	Instance string  `json:"core_instance_id"`
	Mission  *string `json:"mission_id"`
	Revision uint64  `json:"player_revision"`
	Sequence uint64  `json:"generation"`
}

func (b coreBinding) matches(current coreBinding) bool {
	return b.Instance != "" && b.Instance == current.Instance && b.Mission != nil && current.Mission != nil &&
		*b.Mission != "" && *b.Mission == *current.Mission && b.Revision == current.Revision && b.Sequence == current.Sequence
}

type coreContext struct {
	PilotAlertObservation   *pilotAlertObservation `json:"pilot_alert_observation"`
	MissionTimerCompletions []string               `json:"mission_timer_completions"`
	Observation             string                 `json:"observation_id"`
	ObservationValidity     map[string]string      `json:"observation_validity"`
	ReferenceRevision       uint64                 `json:"reference_revision"`
	Binding                 coreBinding            `json:"binding"`
	Aircraft                *struct {
		ID      string `json:"id"`
		Profile string `json:"profile_revision"`
	} `json:"aircraft"`
	Lifecycle struct {
		Status string `json:"status"`
	} `json:"lifecycle"`
	Sources []struct {
		ID        string `json:"source_id"`
		Connected bool   `json:"connected"`
		Stale     bool   `json:"stale"`
	} `json:"sources"`
}

func (c coreContext) fresh(source string) bool {
	for _, candidate := range c.Sources {
		if candidate.ID == source {
			return candidate.Connected && !candidate.Stale
		}
	}
	return false
}

func (d *DCSRoute) readContext(ctx context.Context) (coreContext, error) {
	var result coreContext
	err := d.readJSON(ctx, "/v1/context/snapshot", nil, 65536, &result)
	return result, err
}
func (d *DCSRoute) readJSON(ctx context.Context, path string, request object, limit int64, result any) error {
	method := http.MethodGet
	var body io.Reader
	if request != nil {
		raw, err := json.Marshal(request)
		if err != nil {
			return err
		}
		body = bytes.NewReader(raw)
		method = http.MethodPost
	}
	req, err := http.NewRequestWithContext(ctx, method, d.state+path, body)
	if err != nil {
		return err
	}
	credential, err := d.readCredential(ctx)
	if err != nil {
		return err
	}
	req.Header.Set("Authorization", "Bearer "+credential)
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	response, err := d.client.Do(req)
	if err != nil {
		return err
	}
	defer response.Body.Close()
	if response.StatusCode != http.StatusOK {
		var envelope struct {
			Error struct {
				Code string `json:"code"`
			} `json:"error"`
		}
		_ = json.NewDecoder(io.LimitReader(response.Body, 8192)).Decode(&envelope)
		return coreHTTPError{status: coreHTTPStatus(response.StatusCode), code: envelope.Error.Code}
	}
	data, err := io.ReadAll(io.LimitReader(response.Body, limit+1))
	if err != nil || int64(len(data)) > limit || json.Unmarshal(data, result) != nil {
		return errors.New("invalid Core state")
	}
	return nil
}

type coreHTTPStatus int

func (s coreHTTPStatus) Error() string { return fmt.Sprintf("Core returned HTTP %d", int(s)) }

type coreHTTPError struct {
	status coreHTTPStatus
	code   string
}

func (e coreHTTPError) Error() string        { return e.status.Error() }
func (e coreHTTPError) Is(target error) bool { return target == e.status }

func (d *DCSRoute) coreStatus() string {
	stamp := d.readyAt.Load()
	if stamp != 0 && time.Since(time.Unix(0, stamp)) < providerIOTimeout {
		return "ready"
	}
	return "unavailable"
}

func (d *DCSRoute) probeControl(ctx context.Context, attachment *integrationDCSConn) {
	control, err := d.connect(ctx, attachment)
	if err != nil {
		d.readyAt.Store(0)
		return
	}
	control.CloseNow()
	d.readyAt.Store(time.Now().UnixNano())
}

func (d *DCSRoute) probe(ctx context.Context, attachment *integrationDCSConn) {
	select {
	case d.controlGate <- struct{}{}:
		defer func() { <-d.controlGate }()
	default:
		// An action already owns the only control peer.
		return
	}
	ctx, cancel := context.WithTimeout(ctx, time.Second)
	defer cancel()
	if state, err := d.readContext(ctx); err == nil && state.usable() {
		d.probeControl(ctx, attachment)
	} else {
		d.readyAt.Store(0)
	}
}

func (d *DCSRoute) connect(ctx context.Context, attachment *integrationDCSConn) (*websocket.Conn, error) {
	// The offline owner admits one control connection. Its lease can still
	// be retiring while the next turn starts. Retry only connection setup.
	for attempt := 0; ; attempt++ {
		var control *websocket.Conn
		var err error
		if attachment == nil {
			control, err = d.connectOnce(ctx)
		} else {
			control, err = d.connectAuthorized(ctx, attachment.token, attachment.client)
		}
		if err == nil || attempt == 3 || ctx.Err() != nil {
			return control, err
		}
		delay := time.NewTimer(time.Duration(attempt+1) * 20 * time.Millisecond)
		select {
		case <-ctx.Done():
			delay.Stop()
			return nil, ctx.Err()
		case <-delay.C:
		}
	}
}

func (d *DCSRoute) connectOnce(ctx context.Context) (*websocket.Conn, error) {
	if d.supervised {
		return nil, errors.New("current DCS attachment is required for Core control")
	}
	return d.connectAuthorized(ctx, d.token, d.client)
}

func (d *DCSRoute) connectAuthorized(ctx context.Context, token string, client *http.Client) (*websocket.Conn, error) {
	conn, _, err := websocket.Dial(ctx, d.control, &websocket.DialOptions{HTTPClient: client})
	if err != nil {
		return nil, err
	}
	conn.SetReadLimit(maxLine)
	fail := func() (*websocket.Conn, error) {
		conn.CloseNow()
		return nil, errors.New("Core handshake unavailable")
	}
	if writeJSONMessage(ctx, conn, object{"type": "handshake", "version": coreVersion, "role": "rio", "auth_token": token}) != nil {
		return fail()
	}
	hello, err := coreRead(ctx, conn)
	if err != nil || hello["type"] != "handshake" || hello["role"] != "core" || hello["version"] != coreVersion {
		return fail()
	}
	probe := time.Now().UTC().Format(time.RFC3339Nano)
	if writeJSONMessage(ctx, conn, object{"type": "health", "timestamp": probe}) != nil {
		return fail()
	}
	for {
		ack, err := coreRead(ctx, conn)
		if err != nil || ack["type"] == "shutdown" {
			return fail()
		}
		if ack["type"] == "health_ack" && ack["timestamp"] == probe {
			return conn, nil
		}
	}
}

func dcsOutcome(outcome, reason string) object {
	return object{"outcome": outcome, "reason": reason}
}

func coreTrace() (string, error) {
	var id [16]byte
	if _, err := rand.Read(id[:]); err != nil {
		return "", err
	}
	id[6] = id[6]&0x0f | 0x40
	id[8] = id[8]&0x3f | 0x80
	return fmt.Sprintf("%x-%x-%x-%x-%x", id[:4], id[4:6], id[6:8], id[8:10], id[10:]), nil
}

func writeJSONMessage(ctx context.Context, conn *websocket.Conn, message object) error {
	raw, err := json.Marshal(message)
	if err != nil {
		return err
	}
	return conn.Write(ctx, websocket.MessageText, raw)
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
