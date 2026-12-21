package voice

import (
	"context"
	"encoding/json"
	"fmt"
	"net"
	"os"
	"os/exec"
	"reflect"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
)

// This exercises the product CLI against an isolated simulated Core. It never
// connects to the user's DCS runtime. Set both paths to locally built binaries.
func TestCLIReadsAndActionOutcomesFromSimulatedCore(t *testing.T) {
	core := os.Getenv("KIKI_RIO_TEST_CORE")
	cli := os.Getenv("KIKI_TEST_CLI_BINARY")
	if core == "" || cli == "" {
		t.Skip("set KIKI_RIO_TEST_CORE and KIKI_TEST_CLI_BINARY")
	}

	for _, scenario := range []string{"ready", "stale"} {
		t.Run(scenario, func(t *testing.T) {
			route := nativeDCSFixture(t, core, scenario)
			_, httpPort, err := net.SplitHostPort(route.stateAddr)
			if err != nil {
				t.Fatal(err)
			}
			run := func(name string, args ...string) map[string]any {
				cmdArgs := []string{"--port", httpPort, "tool", "call", name}
				cmdArgs = append(cmdArgs, args...)
				cmd := exec.Command(cli, cmdArgs...)
				cmd.Env = append(os.Environ(), "KIKI_IPC_TOKEN="+fixtureToken)
				output, err := cmd.CombinedOutput()
				if err != nil {
					t.Fatalf("%s: %v: %s", name, err, output)
				}
				var result map[string]any
				if err := json.Unmarshal(output, &result); err != nil {
					t.Fatal(err)
				}
				return result
			}

			flight := run("query_flight_state")
			data := flight["data"].(object)
			if scenario == "stale" {
				if flight["status"] != "stale" || len(data) != 0 {
					t.Fatal(flight)
				}
				return
			}
			if _, present := data["summary"]; present {
				t.Fatalf("unverified summary: %v", data)
			}
			readings := data["readings"].(object)
			if flight["status"] != "partial" || len(readings["radios"].([]any)) != 1 {
				t.Fatal(flight)
			}

			before := run("query_f14_navigation_status")
			steeringBefore := before["data"].(object)["steering"]
			action := run("execute_jester", "--args", `{"intent":"JESTER.NAV_WPT_NEXT"}`)
			if action["outcome"] != "blocked" || action["blocked_reason"] != "NOT_IMPLEMENTED" {
				t.Fatal(action)
			}
			after := run("query_f14_navigation_status")
			if !reflect.DeepEqual(steeringBefore, after["data"].(object)["steering"]) {
				t.Fatal("blocked simulation changed observed steering")
			}
			steering, _ := after["data"].(object)["steering"].(object)
			if steering["destination"] != nil || steering["source"] != nil {
				t.Fatal("simulated fixture should not invent observed steering")
			}
			for _, phase := range []string{"start", "abort"} {
				result := run("execute_checklist", "--args", fmt.Sprintf(`{"intent":"CHK.STARTUP","action":"%s"}`, phase))
				if result["outcome"] != "blocked" || result["blocked_reason"] != "NOT_IMPLEMENTED" {
					t.Fatalf("simulation %s = %v", phase, result)
				}
			}
		})
	}
}

// All paths use one authenticated simulated Core. Forward its observed response
// through the shared relay and compare the provider payload after unwrapping once.
func TestNativeQueryPathParity(t *testing.T) {
	core, cli := os.Getenv("KIKI_RIO_TEST_CORE"), os.Getenv("KIKI_TEST_CLI_BINARY")
	if core == "" || cli == "" {
		t.Skip("set KIKI_RIO_TEST_CORE and KIKI_TEST_CLI_BINARY")
	}
	route := nativeDCSFixture(t, core, "ready")
	_, port, err := net.SplitHostPort(route.stateAddr)
	if err != nil {
		t.Fatal(err)
	}
	route.supervised = true
	attachment := &integrationDCSConn{ctx: t.Context(), token: fixtureToken}
	ctx := context.WithValue(t.Context(), coreAttachmentContextKey{}, attachment)
	var catalog object
	if err := route.readJSON(ctx, "/v1/tools", nil, 128<<10, &catalog); err != nil {
		t.Fatal(err)
	}
	inputs := map[string]string{
		"query_cockpit":       `{"select":{"search":"sample","seat":null}}`,
		"query_navigation":    `{"select":"ownship","reference_ids":[]}`,
		"query_mission":       `{"section":"summary","cursor":null}`,
		"query_radio_history": "{}", "query_flight_state": "{}", "query_checklist_status": "{}", "query_mission_time": "{}",
		"query_f14_navigation_status": "{}", "list_f14_navigation_points": "{}", "query_f14_display_status": "{}",
		"query_f14_stores": "{}",
	}
	for _, raw := range catalog["tools"].([]any) {
		desc := raw.(object)
		if desc["readOnly"] != true {
			continue
		}
		name := desc["id"].(string)
		args, ok := inputs[name]
		if !ok {
			t.Fatal(name)
		}
		delete(inputs, name)
		t.Run(name, func(t *testing.T) {
			baseline, err := route.readContext(ctx)
			if err != nil || !baseline.Usable() {
				t.Fatal(err)
			}
			turn := &dcsTurn{core: &fixtureDirectTurn{}, ctx: ctx, route: route, attachment: attachment}
			fixtureCoreTurn(turn).Baseline.Store(&baseline)
			if _, err := turn.verifyBinding(); err != nil {
				t.Fatal(err)
			}
			call := calls.Call{Name: name, Arguments: args, CallID: "parity"}
			supervised := turn.currentResult(call, turn.handle(ctx, call))
			cmd := exec.CommandContext(ctx, cli, "--port", port, "tool", "call", name, "--args", args)
			cmd.Env = append(os.Environ(), "KIKI_IPC_TOKEN="+fixtureToken)
			out, err := cmd.CombinedOutput()
			var direct object
			if err != nil || json.Unmarshal(out, &direct) != nil {
				t.Fatalf("cli %v %s", err, out)
			}
			if direct["status"] == nil || !reflect.DeepEqual(supervised, direct) {
				t.Fatalf("supervised %v CLI %v", supervised, direct)
			}
			// scopedFixture translates only JSON objects at the shared wire boundary.
			var binding object
			b, err := json.Marshal(baseline.Binding)
			if err != nil {
				t.Fatal(err)
			}
			if err := json.Unmarshal(b, &binding); err != nil {
				t.Fatal(err)
			}
			f, p, initial, _, _, token := startSharedQueryTurn(t, object{"type": coreRelayPublish, "context": object{}, "request_id": 2,
				"core_instance_id": baseline.Binding.Instance, "capabilities": []object{desc}, "mission_state": object{"status": "current", "binding": binding}, "observation_validity": baseline.ObservationValidity})
			f.provider(pilotFinal("next-waypoint", "Read current status."))
			expectSharedEvent(p, "conversation_event", initial, "2", "transcript")
			proposeDCSTool(f, token, "parity", name, args)
			read := fixtureReadUntil(p, "core_relay_invoke", nil)
			var want object
			if json.Unmarshal([]byte(args), &want) != nil || read["capability_id"] != name || read["read_only"] != true || !reflect.DeepEqual(read["arguments"], want) {
				t.Fatal(read)
			}
			var output object
			request := object{"name": name, "arguments": read["arguments"], "binding": catalog["binding"], "include_observation": true}
			if err := route.readJSON(ctx, "/v1/tools/call", request, 128<<10, &output); err != nil {
				t.Fatal(err)
			}
			proof, ok := output["observation"].(object)
			if !ok || !reflect.DeepEqual(proof["binding"], binding) {
				t.Fatalf("observation escaped the original binding: %v", proof)
			}
			p.send(object{"type": coreRelayResult, "provider_id": read["provider_id"], "publication_id": read["publication_id"], "call_id": read["call_id"], "conversation_id": read["conversation_id"], "result": "executed", "output": output})
			item := f.wsCommand("conversation.item.create")["item"].(object)
			var shared object
			if json.Unmarshal([]byte(item["output"].(string)), &shared) != nil || !reflect.DeepEqual(shared["data"], direct) {
				t.Fatalf("shared %v CLI %v", shared, direct)
			}
		})
	}
	if len(inputs) != 0 {
		t.Fatal(inputs)
	}
}
