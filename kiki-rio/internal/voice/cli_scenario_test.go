package voice

import (
	"encoding/json"
	"fmt"
	"net"
	"os"
	"os/exec"
	"reflect"
	"testing"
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
			summary := flight["summary"].(map[string]any)
			for _, field := range []string{"power_state", "airborne", "phase", "phase_confidence"} {
				if value, exists := summary[field]; !exists || value != nil {
					t.Fatalf("%s: missing evidence must be null, got %v", field, value)
				}
			}
			readings := flight["readings"].(map[string]any)
			if scenario == "stale" {
				if flight["status"] != "unavailable" || len(readings) != 0 {
					t.Fatal(flight)
				}
				return
			}
			if flight["status"] != "current" || len(readings["radios"].([]any)) != 1 {
				t.Fatal(flight)
			}

			before := run("query_f14_navigation_status")
			steeringBefore := before["steering"]
			action := run("execute_jester", "--args", `{"intent":"JESTER.NAV_WPT_NEXT"}`)
			if action["outcome"] != "blocked" || action["blocked_reason"] != "NOT_IMPLEMENTED" {
				t.Fatal(action)
			}
			after := run("query_f14_navigation_status")
			if !reflect.DeepEqual(steeringBefore, after["steering"]) {
				t.Fatal("blocked simulation changed observed steering")
			}
			steering := after["steering"].(map[string]any)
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
