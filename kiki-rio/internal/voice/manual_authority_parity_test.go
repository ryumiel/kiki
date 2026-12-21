package voice

import (
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"os/exec"
	"reflect"
	"strings"
	"sync/atomic"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
)

func TestNewManualVoiceAttachmentDoesNotInheritCoreAuthority(t *testing.T) {
	binary := os.Getenv("KIKI_RIO_TEST_CORE")
	if binary == "" {
		t.Skip("set KIKI_RIO_TEST_CORE to native fixture")
	}
	route := nativeDCSFixture(t, binary, "ready")
	f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) { c.mode = "dcs"; c.dcs = route })
	first := realPeer(t, f.ln)
	readyPeer(first, nil)
	authenticateManualCore(t, first, fixtureToken)
	if err := first.c.Close(); err != nil {
		t.Fatal(err)
	}

	next := f.replacementPeer()
	op := beginOperation(next)
	f.watch(f.peers)
	create := dcsTestTurn(f, next, op, 4, 1, nil)
	for _, item := range create["tools"].([]any) {
		name := item.(object)["name"].(string)
		if strings.HasPrefix(name, "execute_") {
			t.Fatalf("new attachment inherited action authority: %s", name)
		}
	}
	call := `{"intent":"COMMS.TANKER_REQUEST_REFUEL","recipient":"Texaco"}`
	proposeDCSTool(f, create["metadata"].(object)["turn"].(string), "unauthorized", "execute_comm", call)
	result := settleDCSTool(f, next, op, "unauthorized", "Request unavailable.")
	if result["outcome"] != "rejected" || result["reason"] != "client_action_unavailable" || result["trace_id"] != nil {
		t.Fatalf("new attachment acquired action authority: %v", result)
	}
}

func TestAuthenticatedManualNativeOtherActionsMatchCLI(t *testing.T) {
	coreBinary, cli := os.Getenv("KIKI_RIO_TEST_CORE"), os.Getenv("KIKI_TEST_CLI_BINARY")
	if coreBinary == "" || cli == "" {
		t.Skip("set native Core and CLI fixture binary paths")
	}
	for _, tc := range []struct {
		name, tool, args string
	}{
		{"checklist", "execute_checklist", `{"intent":"CHK.STARTUP","action":"start"}`},
		{"jester_navigation", "execute_jester", `{"intent":"JESTER.NAV_WPT_NEXT"}`},
		{"jester_clock", "execute_jester", `{"intent":"JESTER.RADAR_AZIMUTH_DEGREES","clock_hour":11}`},
		{"jester_clsn", "execute_jester", `{"intent":"JESTER.RADAR_CLSN_TOGGLE"}`},
		{"jester_bit", "execute_jester", `{"intent":"JESTER.RWR_BIT"}`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			route := nativeDCSFixture(t, coreBinary, "ready")
			cliRoute := nativeDCSFixture(t, coreBinary, "ready")
			cliURL, err := url.Parse(cliRoute.state)
			if err != nil {
				t.Fatal(err)
			}
			f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) { c.mode = "dcs"; c.dcs = route })
			p := realPeer(t, f.ln)
			readyPeer(p, nil)
			authenticateManualCore(t, p, fixtureToken)
			p.send(object{"type": "start", "request_id": 3})
			op := p.reply(3)["operation_id"]
			p.status(op, false, false)
			f.watch(f.peers)
			create := dcsTestTurn(f, p, op, 4, 1, nil)
			proposeDCSTool(f, create["metadata"].(object)["turn"].(string), tc.name, tc.tool, tc.args)
			outcome := p.read("outcome")["record"].(object)
			result := settleDCSTool(f, p, op, tc.name, "Core reported the result.")
			cmd := exec.Command(cli, "--port", cliURL.Port(), "tool", "call", tc.tool, "--args", tc.args)
			cmd.Env = append(os.Environ(), "KIKI_IPC_TOKEN="+fixtureToken)
			raw, err := cmd.CombinedOutput()
			if err != nil {
				t.Fatalf("CLI: %v: %s", err, raw)
			}
			var expected object
			if err := json.Unmarshal(raw, &expected); err != nil {
				t.Fatal(err)
			}
			delete(result, "trace_id")
			delete(expected, "trace_id")
			if !reflect.DeepEqual(result, expected) {
				t.Fatalf("manual=%v CLI=%v", result, expected)
			}
			reason := "NOT_IMPLEMENTED"
			if tc.name == "jester_clock" {
				reason = "RWS_OR_TWS_MAN_REQUIRED"
			}
			if result["outcome"] != "blocked" || result["blocked_reason"] != reason || outcome["result"] != "rejected" {
				t.Fatalf("simulated boundary unexpectedly reported execution: %v / %v", result, outcome)
			}
		})
	}
}

func authenticateManualCore(t *testing.T, p peer, token string) {
	t.Helper()
	p.send(object{"type": "manual_core_auth_begin", "request_id": 40})
	challenge := p.read("manual_core_auth_challenge")
	nonce, err := hex.DecodeString(challenge["nonce"].(string))
	if err != nil || len(nonce) != 32 || challenge["request_id"] != float64(40) {
		t.Fatalf("invalid challenge: %v", challenge)
	}
	mac := hmac.New(sha256.New, []byte(token))
	_, _ = mac.Write(append([]byte("kiki-rio/manual-core-auth/v1\x00"), nonce...))
	p.send(object{"type": "manual_core_auth_prove", "request_id": 41, "proof": hex.EncodeToString(mac.Sum(nil))})
	if reply := p.reply(41); reply["result"] != "ok" {
		t.Fatalf("authentication rejected: %v", reply)
	}
}

func TestAuthenticatedManualNativeCatalogAndMutationMatchesCLI(t *testing.T) {
	coreBinary, cli := os.Getenv("KIKI_RIO_TEST_CORE"), os.Getenv("KIKI_TEST_CLI_BINARY")
	if coreBinary == "" || cli == "" {
		t.Skip("set native Core and CLI fixture binary paths")
	}
	route := nativeDCSFixture(t, coreBinary, "ready")
	cliRoute := nativeDCSFixture(t, coreBinary, "ready")
	portURL, err := url.Parse(cliRoute.state)
	if err != nil {
		t.Fatal(err)
	}
	cliCall := func(args ...string) object {
		t.Helper()
		cmd := exec.Command(cli, append([]string{"--port", portURL.Port()}, args...)...)
		cmd.Env = append(os.Environ(), "KIKI_IPC_TOKEN="+fixtureToken)
		raw, err := cmd.CombinedOutput()
		if err != nil {
			t.Fatalf("CLI failed: %v: %s", err, raw)
		}
		var result object
		if err := json.Unmarshal(raw, &result); err != nil {
			t.Fatal(err)
		}
		return result
	}
	cliCatalog := cliCall("tool", "list")
	f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) { c.mode = "dcs"; c.dcs = route })
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	authenticateManualCore(t, p, fixtureToken)
	p.send(object{"type": "start", "request_id": 3})
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	f.watch(f.peers)
	create := dcsTestTurn(f, p, op, 4, 1, nil)
	offered, ok := create["tools"].([]any)
	if !ok {
		t.Fatalf("manual catalog unavailable: %v", create)
	}
	expected := cliCatalog["tools"].([]any)
	byName := map[string]object{}
	for _, item := range withoutRioReminders(offered) {
		tool := item.(object)
		byName[tool["name"].(string)] = tool
	}
	for _, item := range expected {
		descriptor := item.(object)
		name := descriptor["id"].(string)
		if !reflect.DeepEqual(byName[name], descriptor["tool"]) {
			t.Fatalf("manual/CLI schema mismatch for %s: %v / %v", name, byName[name], descriptor["tool"])
		}
	}
	if len(byName) != len(expected) {
		t.Fatalf("manual tool count %d, CLI count %d", len(byName), len(expected))
	}
	token := create["metadata"].(object)["turn"].(string)
	args := `{"intent":"COMMS.TANKER_REQUEST_REFUEL","recipient":"Texaco"}`
	proposeDCSTool(f, token, "manual-parity", "execute_comm", args)
	outcome := p.read("outcome")["record"].(object)
	result := settleDCSTool(f, p, op, "manual-parity", "Request sent.")
	cliResult := cliCall("tool", "call", "execute_comm", "--args", args)
	if outcome["result"] != "executed" || result["outcome"] != "executed" {
		t.Fatalf("manual action failed: %v / %v", outcome, result)
	}
	delete(result, "trace_id")
	delete(cliResult, "trace_id")
	if !reflect.DeepEqual(result, cliResult) {
		t.Fatalf("manual=%v CLI=%v", result, cliResult)
	}
	next := dcsTestTurn(f, p, op, 6, 2, nil)
	const invalid = `{"intent":"COMMS.TANKER_REQUEST_REFUEL","recipient":42}`
	proposeDCSTool(f, next["metadata"].(object)["turn"].(string), "manual-rejected", "execute_comm", invalid)
	rejectedOutcome := p.read("outcome")["record"].(object)
	rejected := settleDCSTool(f, p, op, "manual-rejected", "Request rejected.")
	cmd := exec.Command(cli, "--port", portURL.Port(), "tool", "call", "execute_comm", "--args", invalid)
	cmd.Env = append(os.Environ(), "KIKI_IPC_TOKEN="+fixtureToken)
	raw, cliErr := cmd.CombinedOutput()
	if cliErr == nil || !strings.Contains(string(raw), "TOOL_REJECTED") {
		t.Fatalf("CLI did not preserve Core rejection: %v: %s", cliErr, raw)
	}
	if rejected["outcome"] != "rejected" || rejected["reason"] != "tool_rejected" ||
		rejected["trace_id"] == nil || rejectedOutcome["result"] != "rejected" {
		t.Fatalf("manual did not preserve the same Core rejection: %v / %v", rejectedOutcome, rejected)
	}
	next = dcsTestTurn(f, p, op, 8, 3, nil)
	const malformed = `{"intent":`
	proposeDCSTool(f, next["metadata"].(object)["turn"].(string), "manual-malformed", "execute_comm", malformed)
	rejected = settleDCSTool(f, p, op, "manual-malformed", "Invalid request.")
	cmd = exec.Command(cli, "--port", portURL.Port(), "tool", "call", "execute_comm", "--args", malformed)
	cmd.Env = append(os.Environ(), "KIKI_IPC_TOKEN="+fixtureToken)
	raw, cliErr = cmd.CombinedOutput()
	if cliErr == nil || !strings.Contains(string(raw), "--args must be a JSON object") {
		t.Fatalf("CLI accepted malformed JSON: %v: %s", cliErr, raw)
	}
	if rejected["outcome"] != "rejected" || rejected["reason"] != "invalid_arguments" || rejected["trace_id"] != nil {
		t.Fatalf("manual accepted malformed JSON: %v", rejected)
	}
}

func TestManualCoreAuthorityDoesNotReplayUnknownOrStaleMutation(t *testing.T) {
	for _, tc := range []struct {
		name        string
		stale, drop bool
	}{
		{"response_lost", false, true},
		{"binding_changed", true, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			mission := "mission-1"
			baseline := coreContext{Binding: coreBinding{Instance: "core-1", Mission: &mission, Sequence: 7, Revision: 3}}
			baseline.Lifecycle.Status = "active"
			binding := object{"instance": "core-1", "mission": object{"mission": mission, "generation": 7, "player_revision": 3}}
			var posts atomic.Int32
			var accepted atomic.Int32
			core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.Header.Get("Authorization") != "Bearer "+fixtureToken {
					http.Error(w, "unauthorized", 401)
					return
				}
				switch r.URL.Path {
				case "/v1/tools":
					_ = json.NewEncoder(w).Encode(object{"binding": binding, "tools": []object{{"id": "execute_comm", "readOnly": false, "tool": coremodule.ActionToolDescriptors[0]}}})
				case "/v1/tools/call":
					posts.Add(1)
					var request object
					if err := json.NewDecoder(r.Body).Decode(&request); err != nil || request["name"] != "execute_comm" {
						t.Errorf("invalid mutation request: %v, %v", request, err)
						http.Error(w, "invalid request", http.StatusBadRequest)
						return
					}
					requestBinding, _ := request["binding"].(map[string]any)
					requestMission, _ := requestBinding["mission"].(map[string]any)
					if requestBinding["instance"] != "core-1" || requestMission["player_revision"] != float64(3) {
						t.Errorf("original player binding not sent: %v", requestBinding)
						http.Error(w, "invalid binding", http.StatusBadRequest)
						return
					}
					if tc.drop {
						// The fixture applies the command before the reply is lost.
						accepted.Add(1)
						conn, _, err := w.(http.Hijacker).Hijack()
						if err == nil {
							_ = conn.Close()
						}
						return
					}
					w.WriteHeader(http.StatusConflict)
					_ = json.NewEncoder(w).Encode(object{"error": object{"code": "BINDING_CHANGED"}})
				default:
					http.NotFound(w, r)
				}
			}))
			defer core.Close()
			route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
			if err != nil {
				t.Fatal(err)
			}
			turn := &dcsTurn{core: &fixtureDirectTurn{}, ctx: ctx, route: route, actions: true, manualAuthority: ctx}
			fixtureCoreTurn(turn).Baseline.Store(&baseline)
			if err := turn.loadCoreCatalog(ctx, baseline); err != nil {
				t.Fatal(err)
			}
			call := calls.Call{Name: "execute_comm", Arguments: `{"intent":"COMMS.TANKER_REQUEST_REFUEL","recipient":"Texaco"}`, CallID: "single"}
			got := turn.handle(ctx, call)
			if tc.drop && (got["outcome"] != "unknown" || got["reason"] != "core_response_unconfirmed") {
				t.Fatalf("lost reply: %v", got)
			}
			if tc.stale && (got["outcome"] != "rejected" || got["reason"] != "context_changed") {
				t.Fatalf("stale binding: %v", got)
			}
			if got["trace_id"] == nil || posts.Load() != 1 {
				t.Fatalf("request was not sent exactly once: %v, posts=%d", got, posts.Load())
			}
			wantAccepted := int32(0)
			if tc.drop {
				wantAccepted = 1
			}
			if accepted.Load() != wantAccepted {
				t.Fatalf("accepted actions = %d, want %d", accepted.Load(), wantAccepted)
			}
			repeated := turn.handle(ctx, call)
			if posts.Load() != 1 {
				t.Fatalf("duplicate provider call resent a mutation: %v, posts=%d", repeated, posts.Load())
			}
			if accepted.Load() != wantAccepted {
				t.Fatalf("duplicate provider call changed accepted actions: %d", accepted.Load())
			}
			if repeated["outcome"] != "rejected" || repeated["reason"] != "request_not_sent" {
				t.Fatalf("duplicate provider call was not rejected: %v", repeated)
			}
			// A separate attachment has no inherited proof or mutation grant.
			untrusted := &dcsTurn{core: &fixtureDirectTurn{}, ctx: ctx, route: route, actions: false}
			fixtureCoreTurn(untrusted).Baseline.Store(&baseline)
			if err := untrusted.loadCoreCatalog(ctx, baseline); err != nil {
				t.Fatal(err)
			}
			result := untrusted.handle(ctx, calls.Call{Name: "execute_comm", Arguments: call.Arguments, CallID: "other"})
			if result["outcome"] != "rejected" || posts.Load() != 1 {
				t.Fatalf("grant leaked to new attachment: %v, posts=%d", result, posts.Load())
			}
		})
	}
}
