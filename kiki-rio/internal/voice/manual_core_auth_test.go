package voice

import (
	"strings"
	"testing"
)

func TestManualCoreAuthUnavailableAfterHello(t *testing.T) {
	f := newRealtimeFixture(t, nil)
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	for _, frame := range []object{
		{"type": "manual_core_auth_begin", "request_id": 3},
		{"type": "manual_core_auth_prove", "request_id": 4, "proof": strings.Repeat("0", 64)},
	} {
		p.send(frame)
		reply := p.read("reply")
		if reply["request_id"] != float64(frame["request_id"].(int)) || reply["result"] != "not_ready" || reply["reason"] != "manual_auth_unavailable" || reply["operation_id"] != nil {
			t.Fatal(reply)
		}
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
