package voice

import (
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"net"
	"strings"
	"testing"
	"time"
)

type manualProtectedTestConn struct{ net.Conn }

func (manualProtectedTestConn) PairingRevoked() bool         { return false }
func (manualProtectedTestConn) ClaimPairingAttachment() bool { return true }
func (manualProtectedTestConn) PairingAttachmentRetired()    {}

func authProof(t *testing.T, token, nonce string) string {
	t.Helper()
	raw, err := hex.DecodeString(nonce)
	if err != nil || len(raw) != 32 {
		t.Fatalf("invalid challenge: %q", nonce)
	}
	mac := hmac.New(sha256.New, []byte(token))
	_, _ = mac.Write([]byte(manualCoreAuthDomain))
	_, _ = mac.Write(raw)
	return hex.EncodeToString(mac.Sum(nil))
}

func TestManualCoreAuthOneUseAndConnectionBinding(t *testing.T) {
	const token = "fixture-secret-never-on-wire"
	service := &voiceService{config: serviceConfig{dcs: &DCSRoute{token: token}}}
	newPeer := func() (*voiceAttachment, *[]object, context.CancelFunc) {
		ctx, cancel := context.WithCancel(context.Background())
		frames := []object{}
		p := &voiceAttachment{manualAuthority: ctx, cancelManualAuthority: cancel}
		p.attachment = &attachment{session: &conversation{}, send: func(frame object) error {
			frames = append(frames, frame)
			return nil
		}}
		return p, &frames, cancel
	}
	begin := func(p *voiceAttachment, frames *[]object) string {
		t.Helper()
		if err := service.handleManualCoreAuth(p, command{kind: "manual_core_auth_begin", data: object{"request_id": float64(1)}}); err != nil {
			t.Fatal(err)
		}
		frame := (*frames)[len(*frames)-1]
		if frame["type"] != "manual_core_auth_challenge" {
			t.Fatalf("challenge missing: %v", frame)
		}
		return frame["nonce"].(string)
	}
	prove := func(p *voiceAttachment, frames *[]object, proof string) object {
		t.Helper()
		if err := service.handleManualCoreAuth(p, command{kind: "manual_core_auth_prove", data: object{"request_id": float64(2), "proof": proof}}); err != nil {
			t.Fatal(err)
		}
		return (*frames)[len(*frames)-1]
	}
	a, aFrames, cancelA := newPeer()
	defer cancelA()
	b, bFrames, cancelB := newPeer()
	defer cancelB()
	nonceA, nonceB := begin(a, aFrames), begin(b, bFrames)
	if nonceA == nonceB {
		t.Fatal("different connections received the same challenge")
	}
	if got := prove(b, bFrames, authProof(t, token, nonceA)); got["result"] != "invalid" || b.dcsActions {
		t.Fatalf("accepted proof bound to a different connection: %v", got)
	}
	if got := prove(b, bFrames, authProof(t, token, nonceB)); got["result"] != "invalid" {
		t.Fatalf("reused a consumed challenge: %v", got)
	}
	if got := prove(a, aFrames, authProof(t, "wrong-token", nonceA)); got["result"] != "invalid" || a.dcsActions {
		t.Fatalf("accepted an invalid secret: %v", got)
	}
	nonceA = begin(a, aFrames)
	proof := authProof(t, token, nonceA)
	if got := prove(a, aFrames, proof); got["result"] != "ok" || !a.dcsActions || !a.manualAuthenticated {
		t.Fatalf("valid proof not accepted: %v", got)
	}
	if got := prove(a, aFrames, proof); got["result"] != "invalid" {
		t.Fatalf("accepted a replay: %v", got)
	}
	encoded, err := json.Marshal(append(*aFrames, *bFrames...))
	if err != nil || strings.Contains(string(encoded), token) {
		t.Fatal("token appeared in an authentication response")
	}
	cancelA()
	if a.manualAuthority.Err() == nil || b.manualAuthority.Err() != nil {
		t.Fatal("disconnect authority was not isolated to its connection")
	}
}

func TestManualCoreAuthExpiresAndCannotUpgradeActiveOperation(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	var reply object
	p := &voiceAttachment{manualAuthority: ctx}
	p.attachment = &attachment{session: &conversation{}, send: func(frame object) error { reply = frame; return nil }}
	s := &voiceService{config: serviceConfig{dcs: &DCSRoute{token: "fixture"}}}
	if err := s.handleManualCoreAuth(p, command{kind: "manual_core_auth_begin", data: object{"request_id": float64(1)}}); err != nil {
		t.Fatal(err)
	}
	proof := authProof(t, "fixture", reply["nonce"].(string))
	p.manualChallengeDeadline = time.Now().Add(-time.Second)
	if err := s.handleManualCoreAuth(p, command{kind: "manual_core_auth_prove", data: object{"request_id": float64(2), "proof": proof}}); err != nil {
		t.Fatal(err)
	}
	if reply["result"] != "invalid" || p.dcsActions {
		t.Fatalf("expired challenge granted authority: %v", reply)
	}
	s.operation = &voiceOperation{}
	if err := s.handleManualCoreAuth(p, command{kind: "manual_core_auth_begin", data: object{"request_id": float64(3)}}); err != nil {
		t.Fatal(err)
	}
	if reply["result"] != "busy" || p.dcsActions {
		t.Fatalf("active operation could acquire authority: %v", reply)
	}
}

func TestManualCoreAuthRejectsOtherRoutes(t *testing.T) {
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer listener.Close()
	client, err := net.Dial("tcp", listener.Addr().String())
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	server, err := listener.Accept()
	if err != nil {
		t.Fatal(err)
	}
	defer server.Close()
	route := &DCSRoute{token: "fixture"}
	if !manualCoreEligible(route, server, false) || manualCoreEligible(route, server, true) ||
		manualCoreEligible(&DCSRoute{token: "fixture", supervised: true}, server, false) ||
		manualCoreEligible(&DCSRoute{}, server, false) ||
		manualCoreEligible(route, manualProtectedTestConn{server}, false) {
		t.Fatal("manual authority route check returned wrong result")
	}
	a, b := net.Pipe()
	defer a.Close()
	defer b.Close()
	if manualCoreEligible(route, a, false) {
		t.Fatal("accepted a non-TCP peer")
	}
}

func TestManualCoreAuthOutcomeRetentionRequiresVerifiedPeer(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	origin := &voiceAttachment{manualAuthority: ctx, manualAuthenticated: true}
	operation := &voiceOperation{origin: origin, state: conversation{id: "prior-operation"}}
	service := &voiceService{}
	command := command{data: object{"operation_id": "prior-operation", "request_id": float64(1)}}
	settle := func(trace string) {
		service.settleDCSOutcome(dcsToolResult{operation: operation, result: object{
			"trace_id": trace, "intent": "JESTER.NAV_WPT_NEXT", "outcome": "unknown", "reason": "core_response_unconfirmed",
		}})
	}
	// An operation may already have ended before its owner disconnects.
	settle("before-disconnect")
	cancel()
	// A dispatched request may settle after the old connection has retired.
	settle("after-disconnect")
	unauthenticated := service.outcomeSnapshot(command, false)
	if records := unauthenticated["records"].([]object); len(records) != 0 || unauthenticated["retention"] != "not_retained" {
		t.Fatalf("unverified peer received protected outcomes: %v", unauthenticated)
	}
	authenticated := service.outcomeSnapshot(command, true)
	records := authenticated["records"].([]object)
	if len(records) != 2 || records[0]["trace_id"] != "before-disconnect" || records[1]["trace_id"] != "after-disconnect" {
		t.Fatalf("verified peer lost retained outcomes: %v", authenticated)
	}
}

func TestManualCoreAuthWireRejectsMalformedMessages(t *testing.T) {
	for _, line := range []string{
		`{"type":"manual_core_auth_begin","request_id":1,"extra":true}`,
		`{"type":"manual_core_auth_prove","request_id":1,"proof":"00"}`,
		`{"type":"manual_core_auth_prove","request_id":1,"proof":"000000000000000000000000000000000000000000000000000000000000000A"}`,
		`{"type":"manual_core_auth_prove","request_id":1,"request_id":2,"proof":"0000000000000000000000000000000000000000000000000000000000000000"}`,
	} {
		if _, err := decode([]byte(line)); err == nil {
			t.Fatalf("accepted malformed authentication message: %s", line)
		}
	}
	if _, err := decodeShared([]byte(`{"type":"manual_core_auth_begin","request_id":1}`), true); err == nil {
		t.Fatal("shared route accepted manual authentication")
	}
}
