package voice

import (
	"bufio"
	"bytes"
	"encoding/json"
	"io"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"
)

func TestNativeBaseDefinitionThroughRealtimeTool(t *testing.T) {
	testNativeDefinitionThroughRealtimeTool(t, false)
}

func TestNativeGeneralDefinitionThroughRealtimeTool(t *testing.T) {
	testNativeDefinitionThroughRealtimeTool(t, true)
}

func testNativeDefinitionThroughRealtimeTool(t *testing.T, general bool) {
	worker := os.Getenv("KIKI_TEST_BASE_DEFINITION_FRONTEND")
	if worker == "" {
		t.Skip("set KIKI_TEST_BASE_DEFINITION_FRONTEND to the built Windows desktop test executable")
	}
	if !filepath.IsAbs(worker) {
		t.Fatal("native worker must be an absolute build artifact")
	}
	host := incrementalFixtureHost(t)
	f := newRealtimeTransportFixture(t, func(ln net.Listener) net.Listener {
		return host.Protect(ln, func(admit func() string) string { return admit() })
	}, nil, nil, realtimeTestTransport{timeout: 25 * time.Second})
	code, err := host.IssueCode()
	if err != nil {
		t.Fatal(err)
	}
	root := filepath.Join(t.TempDir(), "A")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	for name, content := range map[string][]byte{"input.wav": incrementalFixtureWAV(), "file-audio-profile": []byte("native base definition fixture")} {
		if err := os.WriteFile(filepath.Join(root, name), content, 0600); err != nil {
			t.Fatal(err)
		}
	}
	cmd := exec.CommandContext(f.ctx, worker, "--exact", "client_transport::client_transport_file_audio_driver::file_audio_frontend_driver", "--ignored", "--nocapture")
	cmd.Env = append(os.Environ(), "KIKI_FILE_AUDIO_FRONTEND="+root, "KIKI_FILE_AUDIO_PCM="+filepath.Join(root, "output.pcm"),
		"KIKI_FILE_AUDIO_ADDRESS="+f.ln.Addr().String(), "KIKI_FILE_AUDIO_LABEL=A")
	if general {
		cmd.Env = append(cmd.Env, "KIKI_FILE_AUDIO_GENERAL_PREFS=1")
	}
	input, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	output, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	var stderr bytes.Buffer
	cmd.Stderr = &stderr
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() {
		input.Close()
		if err := cmd.Wait(); err != nil {
			t.Errorf("native worker: %v (%s)", err, stderr.String())
		}
	}()
	reader := bufio.NewScanner(output)
	read := func(kind string) object {
		t.Helper()
		for reader.Scan() {
			var event object
			if json.Unmarshal(reader.Bytes(), &event) == nil && event["event"] == kind {
				return event
			}
		}
		t.Fatalf("native worker did not report %s: %v", kind, reader.Err())
		return nil
	}
	send := func(command string) {
		t.Helper()
		if _, err := io.WriteString(input, command+"\n"); err != nil {
			t.Fatal("cannot send native fixture command")
		}
	}
	request := func(command, event string) object {
		t.Helper()
		send(command)
		frame := read(event)
		if frame["ok"] != true {
			t.Fatalf("native command %s failed: %v", command, frame)
		}
		return frame
	}
	read("profile")
	send(code)
	read("enrolled")
	for {
		view := request("snapshot", "snapshot")["snapshot"].(object)
		if view["authorized"] == true && view["input_ready"] == true && view["output_ready"] == true {
			break
		}
		time.Sleep(15 * time.Millisecond)
	}
	if frame := request("base status", "base")["result"].(object); frame["result"] != "definition_required" {
		t.Fatal(frame)
	}
	alias := "workspace_status"
	if general {
		alias = "get_kiki_status"
	} else {
		request("base empty", "base")
	}
	request("start", "start")
	f.watch(f.peers)
	if !general {
		request("base replace-a", "base")
	}
	request("press", "press")
	if general {
		status := request("base status", "base")["result"].(object)
		if status["incarnation"] == nil || status["revision"] == nil {
			t.Fatalf("ordinary native Start did not author General: %v", status)
		}
		request("base general-b", "base")
	} else {
		request("base replace-b", "base")
	}
	send("release")
readInput:
	for {
		select {
		case frame := <-f.commands:
			if frame["type"] == "session.update" {
				break readInput
			}
			if frame["type"] != "input_audio_buffer.append" {
				t.Fatalf("unexpected provider input: %v", frame)
			}
		case <-f.ctx.Done():
			t.Fatal("the captured input never reached the provider")
		}
	}
	f.wsCommand("input_audio_buffer.commit")
	f.provider(f.committed("native-base-input"))
	if frame := read("release"); frame["ok"] != true {
		t.Fatal(frame)
	}
	response := f.wsCommand("response.create")["response"].(object)
	tools := response["tools"].([]any)
	instructions, _ := response["instructions"].(string)
	wantInstructions := "Read the demo workspace state for replace-a."
	if general {
		wantInstructions = "You are Kiki, a general conversation companion."
	}
	if !strings.HasPrefix(instructions, wantInstructions) || strings.Contains(instructions, "Snapshot B") ||
		general && !strings.Contains(instructions, "Snapshot A prefers brief answers.") ||
		!slices.ContainsFunc(tools, func(entry any) bool { return entry.(object)["name"] == alias }) {
		t.Fatalf("unexpected admitted provider definition: %v", response)
	}
	turn := response["metadata"].(object)["turn"].(string)
	f.provider(responseCreated("native-base-response", turn))
	f.provider(object{"type": "response.done", "response": object{"id": "native-base-response", "status": "completed", "output": []object{
		{"id": "native-base-tool", "type": "function_call", "status": "completed", "call_id": "native-base-call", "name": alias, "arguments": "{}"},
	}}})
	item := f.wsCommand("conversation.item.create")["item"].(object)
	var result object
	if item["call_id"] != "native-base-call" || json.Unmarshal([]byte(item["output"].(string)), &result) != nil || result["voice_ready"] != true {
		t.Fatalf("native definition's tool did not settle: %v", item)
	}
	continuation := f.wsCommand("response.create")["response"].(object)
	f.provider(object{"type": "response.created", "response": object{"id": "native-base-playback", "metadata": continuation["metadata"]}})
	f.provider(responsePCM("native-base-playback", testPCM(1500, 1)))
	f.provider(responsePartDone("native-base-playback"))
	f.provider(responseTerminal("native-base-playback"))
	for {
		frame := request("snapshot", "snapshot")
		if frame["media"].(object)["played_samples"] == float64(1500) {
			break
		}
		time.Sleep(15 * time.Millisecond)
	}
	send("base observations")
	facts := read("base")["observations"].([]any)
	if len(facts) != 1 {
		t.Fatalf("expected exactly one native admission: %v", facts)
	}
	snapshot := facts[0].(object)["source_snapshot"].(object)
	if general && snapshot["user_profile"] != "Snapshot A prefers brief answers." || !general && snapshot["version"] != "replace-a" {
		t.Fatalf("native provenance did not match the adapter's captured definition: %v", facts)
	}
	request("base retire", "base")
	t.Log("protected Rust input used the captured definition, invoked the status alias, played its response, and observed the matching source")
}
