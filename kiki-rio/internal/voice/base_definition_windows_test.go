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
	"reflect"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
)

func TestNativeBaseDefinitionThroughRealtimeTool(t *testing.T) {
	testNativeDefinitionThroughRealtimeTool(t, false, false, false)
}

func TestNativeGeneralDefinitionThroughRealtimeTool(t *testing.T) {
	for _, adapter := range []string{"OpenAI", "Grok"} {
		t.Run(adapter, func(t *testing.T) { testNativeDefinitionThroughRealtimeTool(t, true, false, adapter == "Grok") })
	}
}

func TestNativeGeneralReplacementPreservesRioSettings(t *testing.T) {
	testNativeDefinitionThroughRealtimeTool(t, true, true, false)
}

func nativeSettingsWorker(t *testing.T) string {
	worker := os.Getenv("KIKI_TEST_BASE_DEFINITION_FRONTEND")
	if worker == "" {
		t.Skip("set KIKI_TEST_BASE_DEFINITION_FRONTEND to the built Windows desktop test executable")
	}
	if !filepath.IsAbs(worker) {
		t.Fatal("native worker must be an absolute build artifact")
	}
	return worker
}

func TestNativeGeneralRestart(t *testing.T) {
	worker := nativeSettingsWorker(t)
	name := "fixture-stream-" + newConversationID()
	profile := incrementalFixtureProfile(t, name)
	root := t.TempDir()
	var saved object
	for _, step := range []string{"save", "restart", "separate"} {
		t.Run(step, func(t *testing.T) {
			if step == "restart" {
				if saved == nil {
					t.Fatal("first save failed")
				}
				exe, err := os.Executable()
				if err != nil {
					t.Fatal(err)
				}
				cmd := exec.Command(exe, "-test.run=^TestNativeGeneralReopenChild$", "-test.timeout=45s")
				cmd.Env = append(os.Environ(), "KIKI_REOPEN_PROFILE="+name, "KIKI_REOPEN_ROOT="+root, "KIKI_REOPEN_REVISION="+saved["revision"].(string))
				if out, err := cmd.CombinedOutput(); err != nil {
					t.Fatalf("restart: %v %s", err, out)
				}
				return
			}
			var host *pairing.Host
			parent := root
			if step == "separate" {
				host = incrementalFixtureHost(t)
				parent = t.TempDir()
			} else {
				host = openFixtureHost(t, profile)
			}
			f := newRealtimeTransportFixture(t, func(ln net.Listener) net.Listener {
				return host.Protect(ln, func(admit func() string) string { return admit() })
			}, nil, nil, realtimeTestTransport{timeout: 30 * time.Second})
			a := startSettingsPeer(t, f, host, worker, parent, "A", true)
			b := startSettingsPeer(t, f, host, worker, parent, "B", true)
			first, second := a.settings(t, nil), b.settings(t, nil)
			if !reflect.DeepEqual(first, second) {
				t.Fatal("paired clients disagree")
			}
			switch step {
			case "save":
				saved = b.settings(t, settingsEdit(second, "B", "detailed"))
				stale, _ := json.Marshal(settingsEdit(first, "stale", "brief"))
				if got := a.request("settings "+string(stale), "settings")["reply"].(object); got["result"] != "conflict" {
					t.Fatal(got)
				}
				if !reflect.DeepEqual(a.settings(t, nil), saved) {
					t.Fatal("committed values changed")
				}
			case "separate":
				if first["revision"] == saved["revision"] || !reflect.DeepEqual(first["settings"], object{"user_profile": "", "ai_persona": "", "response_detail": "brief"}) {
					t.Fatal("another Rio inherited settings")
				}
			}
		})
	}
}

// Run in a fresh process so neither the service nor either client can reuse memory.
func TestNativeGeneralReopenChild(t *testing.T) {
	name := os.Getenv("KIKI_REOPEN_PROFILE")
	if name == "" {
		return
	}
	root := os.Getenv("KIKI_REOPEN_ROOT")
	if !strings.HasPrefix(name, "fixture-stream-") || !filepath.IsAbs(root) {
		t.Fatal("expected isolated restart profile")
	}
	profile, err := pairing.OpenProfile(name)
	if err != nil {
		t.Fatal(err)
	}
	host := openFixtureHost(t, profile)
	f := newRealtimeTransportFixture(t, func(ln net.Listener) net.Listener {
		return host.Protect(ln, func(admit func() string) string { return admit() })
	}, nil, nil, realtimeTestTransport{timeout: 30 * time.Second})
	var frontend nativeSettingsPeer
	for _, label := range []string{"A", "B"} {
		client := startSettingsPeer(t, f, host, nativeSettingsWorker(t), root, label, true)
		if label == "A" {
			frontend = client
		}
		got := client.settings(t, nil)
		if got["revision"] != os.Getenv("KIKI_REOPEN_REVISION") || !reflect.DeepEqual(got["settings"], settingsEdit(got, "B", "detailed")["settings"]) {
			t.Fatal("server or client restart lost General")
		}
	}
	frontend.request("start", "start")
	f.watch(f.peers)
	nextNativeTurn(t, f, frontend, false, "after-restart", "B", "detailed", nil)
}

func testNativeDefinitionThroughRealtimeTool(t *testing.T, general, replace, grok bool) {
	worker := nativeSettingsWorker(t)
	host := incrementalFixtureHost(t)
	wrap := func(ln net.Listener) net.Listener {
		return host.Protect(ln, func(admit func() string) string { return admit() })
	}
	var f *realtimeFixture
	if grok {
		f = newGrokFixtureWithListener(t, nil, nil, wrap, nil)
	} else {
		f = newRealtimeTransportFixture(t, wrap, nil, nil, realtimeTestTransport{timeout: 60 * time.Second})
	}
	root := t.TempDir()
	frontend := startSettingsPeer(t, f, host, worker, root, "A", general)
	send, read, request := frontend.send, frontend.read, frontend.request
	var integration nativeSettingsPeer
	if general {
		initial := frontend.settings(t, nil)
		if initial["settings"].(object)["response_detail"] != "brief" {
			t.Fatal(initial)
		}
		saved := frontend.settings(t, settingsEdit(initial, "A", "brief"))
		integration = startSettingsPeer(t, f, host, worker, root, "B", true)
		if got := integration.settings(t, nil); got["revision"] != saved["revision"] {
			t.Fatal(got)
		}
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
		current := integration.settings(t, nil)
		saved := integration.settings(t, settingsEdit(current, "B", "detailed"))
		after := request("base status", "base")["result"].(object)
		if status["incarnation"] != after["incarnation"] || status["revision"] != after["revision"] {
			t.Fatal("settings edit changed author or definition")
		}
		if got := frontend.settings(t, nil); got["revision"] != saved["revision"] {
			t.Fatal(got)
		}
		if replace {
			request("base general-b", "base")
			if got := frontend.settings(t, nil); got["revision"] != saved["revision"] {
				t.Fatal(got)
			}
		}
	} else {
		request("base replace-b", "base")
	}
	send("release")
	var response object
readInput:
	for {
		select {
		case frame := <-f.commands:
			if frame["type"] == "session.update" {
				response = frame["session"].(object)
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
	if grok {
		f.provider(object{"type": "input_audio_buffer.committed", "item_id": "native-base-input"})
	} else {
		f.provider(f.committed("native-base-input"))
		response = f.wsCommand("response.create")["response"].(object)
	}
	if frame := read("release"); frame["ok"] != true {
		t.Fatal(frame)
	}

	tools := response["tools"].([]any)
	instructions, _ := response["instructions"].(string)
	if general {
		checkPinned(t, response, "A", "brief")
		if strings.Contains(instructions, "Snapshot A") {
			t.Fatal("client preferences leaked")
		}
	}
	if !slices.ContainsFunc(tools, func(entry any) bool { return entry.(object)["name"] == alias }) {
		t.Fatal(tools)
	}
	if grok {
		f.provider(object{"type": "response.created", "response": object{"id": "native-base-response"}})
		f.provider(object{"type": "response.function_call_arguments.done", "response_id": "native-base-response", "name": alias, "call_id": "native-base-call", "arguments": "{}"})
	} else {
		turn := response["metadata"].(object)["turn"].(string)
		f.provider(responseCreated("native-base-response", turn))
	}
	f.provider(pilotFinal("native-base-input", "What is Kiki status?"))
	f.provider(object{"type": "response.done", "response": object{"id": "native-base-response", "status": "completed", "output": []object{
		{"id": "native-base-tool", "type": "function_call", "status": "completed", "call_id": "native-base-call", "name": alias, "arguments": "{}"},
	}}})
	if grok {
		checkPinned(t, f.wsCommand("session.update")["session"].(object), "A", "brief")
	}
	item := f.wsCommand("conversation.item.create")["item"].(object)
	var result object
	if item["call_id"] != "native-base-call" || json.Unmarshal([]byte(item["output"].(string)), &result) != nil || result["voice_ready"] != true {
		t.Fatalf("native definition's tool did not settle: %v", item)
	}
	continuation, _ := f.wsCommand("response.create")["response"].(object)
	if general && !grok {
		checkPinned(t, continuation, "A", "brief")
	}
	f.provider(object{"type": "response.created", "response": object{"id": "native-base-playback", "metadata": continuation["metadata"]}})
	samples := float64(1500)
	if grok {
		samples = float64(len(grokAudio(f, "native-base-playback", 0)) / 2)
		f.provider(object{"type": "response.audio.done", "response_id": "native-base-playback"})
		grokTerminal(f, "native-base-playback", "completed")
	} else {
		f.provider(responsePCM("native-base-playback", testPCM(1500, 1)))
		f.provider(responsePartDone("native-base-playback"))
		f.provider(responseTerminal("native-base-playback"))
	}
	for {
		frame := request("observe", "observe")
		if frame["media"].(object)["played_samples"] == samples {
			break
		}
	}
	send("base observations")
	facts := read("base")["observations"].([]any)
	if len(facts) != 0 {
		t.Fatal("Rio-owned General cannot expose local preference tokens")
	}
	if general {
		// B applies to the next Frontend grant. Then hand voice to Integration
		// and change the record from the non-speaking Frontend while B is held.
		nextNativeTurn(t, f, frontend, grok, "second", "B", "detailed", nil)
		integration.request("select", "select")
		integration.settings(t, nil)
		nextNativeTurn(t, f, integration, grok, "third", "B", "detailed", func() {
			latest := frontend.settings(t, nil)
			frontend.settings(t, settingsEdit(latest, "C", "brief"))
		})
		frontend.request("select", "select")
		for {
			view := frontend.request("observe", "observe")["snapshot"].(object)
			if view["input_ready"] == true && view["output_ready"] == true && view["provider_ready"] == true {
				break
			}
		}
		nextNativeTurn(t, f, frontend, grok, "fourth", "C", "brief", nil)
	}
}

func nextNativeTurn(t *testing.T, f *realtimeFixture, speaker nativeSettingsPeer, grok bool, id, marker, detail string, during func()) {
	t.Helper()
	speaker.request("press", "press")
	if during != nil {
		during()
	}
	speaker.send("release")
	for {
		select {
		case m := <-f.commands:
			switch m["type"] {
			case "input_audio_buffer.append":
			case "conversation.item.delete":
				f.provider(object{"type": "conversation.item.deleted", "item_id": m["item_id"]})
			case "session.update":
				f.wsCommand("input_audio_buffer.commit")
				response := m["session"].(object)
				if grok {
					f.provider(object{"type": "input_audio_buffer.committed", "item_id": id})
					f.provider(object{"type": "response.created", "response": object{"id": id}})
				} else {
					f.provider(f.committed(id))
					response = f.wsCommand("response.create")["response"].(object)
					f.provider(responseCreated(id, response["metadata"].(object)["turn"].(string)))
				}
				if speaker.read("release")["ok"] != true {
					t.Fatal("release failed")
				}
				checkPinned(t, response, marker, detail)
				f.provider(object{"type": "response.done", "response": object{"id": id, "status": "completed", "output": []object{}}})
				f.awaitState(f.ctx, "completed native turn", func(s fixtureState) bool { return s.admitted })
				return
			default:
				t.Fatal(m)
			}
		case <-f.ctx.Done():
			t.Fatal("native input did not arrive")
		}
	}
}

type nativeSettingsPeer struct {
	send    func(string)
	read    func(string) object
	request func(string, string) object
}

func settingsEdit(previous object, marker, detail string) object {
	return object{"expected_revision": previous["revision"], "settings": object{"user_profile": "profile-" + marker, "ai_persona": "persona-" + marker, "response_detail": detail}}
}

func (p nativeSettingsPeer) settings(t *testing.T, update object) object {
	t.Helper()
	payload, err := json.Marshal(update)
	if err != nil {
		t.Fatal(err)
	}
	reply := p.request("settings "+string(payload), "settings")["reply"].(object)
	if reply["result"] != "ok" {
		t.Fatal(reply)
	}
	return reply
}

func startSettingsPeer(t *testing.T, f *realtimeFixture, host *pairing.Host, worker, parent, label string, general bool) nativeSettingsPeer {
	t.Helper()
	code, err := host.IssueCode()
	if err != nil {
		t.Fatal(err)
	}
	root := filepath.Join(parent, label)

	if err := os.MkdirAll(root, 0700); err != nil {
		t.Fatal(err)
	}
	for name, content := range map[string][]byte{"input.wav": incrementalFixtureWAV(), "file-audio-profile": []byte("native base definition fixture")} {
		if err := os.WriteFile(filepath.Join(root, name), content, 0600); err != nil {
			t.Fatal(err)
		}
	}
	cmd := exec.CommandContext(f.ctx, worker, "--exact", "client_transport::client_transport_file_audio_driver::file_audio_frontend_driver", "--ignored", "--nocapture")
	childEnv := slices.DeleteFunc(os.Environ(), func(entry string) bool {
		key, _, _ := strings.Cut(entry, "=")
		return strings.EqualFold(key, "KIKI_FIXTURE_PREFERENCE_MEMORY_CONFIG")
	})
	cmd.Env = append(childEnv, "KIKI_FILE_AUDIO_FRONTEND="+root, "KIKI_FILE_AUDIO_PCM="+filepath.Join(root, newConversationID()+".pcm"),
		"KIKI_FILE_AUDIO_ADDRESS="+f.ln.Addr().String(), "KIKI_FILE_AUDIO_LABEL="+label)
	if label == "B" {
		cmd.Env = append(cmd.Env, "KIKI_FILE_AUDIO_INTEGRATION=1")
	}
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
	t.Cleanup(func() {
		input.Close()
		if err := cmd.Wait(); err != nil {
			t.Errorf("native worker: %v (%s)", err, stderr.String())
		}
	})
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
	if read("profile")["reuse"] != true {
		if os.Getenv("KIKI_REOPEN_PROFILE") != "" {
			t.Fatal("worker lost pairing")
		}
		send(code)
		read("enrolled")
	}
	if label == "B" {
		return nativeSettingsPeer{send, read, request}
	}
	for {
		view := request("observe", "observe")["snapshot"].(object)
		if view["authorized"] == true && view["input_ready"] == true && view["output_ready"] == true {
			break
		}
	}
	return nativeSettingsPeer{send, read, request}
}
