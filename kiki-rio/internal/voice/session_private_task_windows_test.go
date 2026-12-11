package voice

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestNativeSessionPrivateTaskDuringPublicPlayback(t *testing.T) {
	worker := os.Getenv("KIKI_TEST_PRIVATE_TASK_FRONTEND")
	if worker == "" {
		t.Skip("set KIKI_TEST_PRIVATE_TASK_FRONTEND to the built Windows desktop test executable")
	}
	if !filepath.IsAbs(worker) {
		t.Fatal("native worker must be an absolute build artifact")
	}
	host := incrementalFixtureHost(t)
	started := make(chan string, 4)
	retired := make(chan struct{})
	releaseLate := make(chan struct{}, 1)
	defer func() {
		select {
		case releaseLate <- struct{}{}:
		default:
		}
	}()
	f := newRealtimeTransportFixture(t, func(ln net.Listener) net.Listener {
		return host.Protect(ln, func(admit func() string) string { return admit() })
	}, nil, func(cfg *serviceConfig) {
		cfg.privateTaskModel = func(ctx context.Context, _, snapshot string) (string, error) {
			started <- snapshot
			if snapshot == "Garden inventory" {
				return "Private inventory result", nil
			}
			<-ctx.Done()
			if snapshot == "Finish after replacement" {
				close(retired)
				<-releaseLate
				return "Discarded original result", nil
			}
			return "", ctx.Err()
		}
	}, realtimeTestTransport{timeout: 25 * time.Second})
	code, err := host.IssueCode()
	if err != nil {
		t.Fatal(err)
	}
	root := filepath.Join(t.TempDir(), "A")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	for name, data := range map[string][]byte{"input.wav": incrementalFixtureWAV(), "file-audio-profile": []byte("session-private model fixture")} {
		if err := os.WriteFile(filepath.Join(root, name), data, 0600); err != nil {
			t.Fatal(err)
		}
	}
	cmd := exec.CommandContext(f.ctx, worker, "--exact", "client_transport::client_transport_file_audio_driver::file_audio_frontend_driver", "--ignored", "--nocapture")
	cmd.Env = append(os.Environ(), "KIKI_FILE_AUDIO_FRONTEND="+root, "KIKI_FILE_AUDIO_PCM="+filepath.Join(root, "output.pcm"),
		"KIKI_FILE_AUDIO_ADDRESS="+f.ln.Addr().String(), "KIKI_FILE_AUDIO_LABEL=A")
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
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() {
		input.Close()
		if err := cmd.Wait(); err != nil {
			t.Errorf("native worker: %v (%s)", err, stderr.String())
		}
	}()
	reader := bufio.NewScanner(output)
	event := func(kind string) object {
		t.Helper()
		for reader.Scan() {
			var frame object
			if json.Unmarshal(reader.Bytes(), &frame) == nil && frame["event"] == kind {
				return frame
			}
		}
		t.Fatalf("native worker did not report %s: %v", kind, reader.Err())
		return nil
	}
	send := func(command string) {
		t.Helper()
		if _, err := io.WriteString(input, command+"\n"); err != nil {
			t.Fatal(err)
		}
	}
	request := func(command string) object {
		t.Helper()
		send(command)
		frame := event(strings.Fields(command)[0])
		if frame["ok"] != true {
			t.Fatalf("native command %s failed: %v", command, frame)
		}
		return frame
	}
	task := func(fields object) object {
		t.Helper()
		raw, err := json.Marshal(fields)
		if err != nil {
			t.Fatal(err)
		}
		return request("private-task " + string(raw))["result"].(object)
	}
	submit := func(seq, deadline int, snapshot string) {
		t.Helper()
		fields := privateTaskPayload(snapshot, deadline)
		fields["op"], fields["sequence"] = "submit", seq
		if r := task(fields); r["status"] != "pending" {
			t.Fatal(r)
		}
		select {
		case got := <-started:
			if got != snapshot {
				t.Fatalf("read snapshot %q", got)
			}
		case <-f.ctx.Done():
			t.Fatal("private model did not dispatch")
		}
	}
	await := func(seq int, status string) object {
		t.Helper()
		for f.ctx.Err() == nil {
			r := task(object{"op": "status", "sequence": seq})
			if r["status"] == status {
				return r
			}
			if r["status"] != "pending" {
				t.Fatal(r)
			}
			time.Sleep(10 * time.Millisecond)
		}
		t.Fatal("private task did not reach " + status)
		return nil
	}
	event("profile")
	send(code)
	event("enrolled")
	for {
		view := request("snapshot")["snapshot"].(object)
		if view["authorized"] == true && view["input_ready"] == true && view["output_ready"] == true {
			break
		}
		time.Sleep(15 * time.Millisecond)
	}

	submit(1, 5000, "Garden inventory")
	if r := await(1, "completed"); r["text"] != "Private inventory result" {
		t.Fatal(r)
	}
	submit(2, 18000, "Hold while public voice runs")
	request("start")
	f.watch(f.peers)
	request("press")
	send("release")
publicInput:
	for {
		select {
		case frame := <-f.commands:
			switch frame["type"] {
			case "input_audio_buffer.commit":
				break publicInput
			case "input_audio_buffer.append", "session.update":
			default:
				t.Fatalf("unexpected public provider input: %v", frame)
			}
		case <-f.ctx.Done():
			t.Fatal("public capture did not reach the provider")
		}
	}
	f.provider(f.committed("garden-voice-input"))
	if frame := event("release"); frame["ok"] != true {
		t.Fatal(frame)
	}
	response := f.wsCommand("response.create")["response"].(object)
	turn := response["metadata"].(object)["turn"].(string)
	f.provider(responseCreated("garden-voice-response", turn))
	if r := task(object{"op": "status", "sequence": 2}); r["status"] != "pending" || r["dispatch"] != "claimed" {
		t.Fatal(r)
	}
	f.provider(responsePCM("garden-voice-response", testPCM(1500, 1)))
	f.provider(responsePartDone("garden-voice-response"))
	f.provider(responseTerminal("garden-voice-response"))
	for {
		frame := request("snapshot")
		view, _ := json.Marshal(frame["snapshot"])
		if bytes.Contains(view, []byte("Private inventory result")) {
			t.Fatal("private result reached public state")
		}
		if frame["media"].(object)["played_samples"] == float64(1500) {
			break
		}
		time.Sleep(15 * time.Millisecond)
	}
	if r := task(object{"op": "status", "sequence": 2}); r["status"] != "pending" || r["dispatch"] != "claimed" {
		t.Fatalf("public playback did not finish while the private task was still running: %v", r)
	}
	if r := task(object{"op": "cancel", "sequence": 2}); r["status"] != "cancelled" || r["dispatch"] != "claimed" {
		t.Fatal(r)
	}
	busyDeadline := time.Now().Add(2 * time.Second)
retryBusy:
	for {
		fields := privateTaskPayload("Allow the task to time out", 200)
		fields["op"], fields["sequence"] = "submit", 3
		switch r := task(fields); r["status"] {
		case "pending":
			break retryBusy
		case "busy":
			if time.Now().After(busyDeadline) {
				t.Fatal(r)
			}
			time.Sleep(time.Millisecond)
		default:
			t.Fatal(r)
		}
	}
	select {
	case got := <-started:
		if got != "Allow the task to time out" {
			t.Fatalf("unexpected timeout task input %q", got)
		}
	case <-f.ctx.Done():
		t.Fatal("timeout task did not dispatch")
	}
	await(3, "timeout")
	if frame := request("snapshot"); frame["snapshot"].(object)["operation_active"] != true {
		t.Fatal("private cancellation or timeout ended the public operation")
	}
	submit(4, 5000, "Finish after replacement")
	request("private-task-recover")
	select {
	case <-retired:
	case <-f.ctx.Done():
		t.Fatal("private worker was not cancelled after protected reconnect")
	}
	if r := task(object{"op": "status", "sequence": 1}); r["status"] != "unknown" {
		t.Fatal(r)
	}
	releaseLate <- struct{}{}
	settleDeadline := time.Now().Add(2 * time.Second)
settle:
	for {
		payload := privateTaskPayload("Garden inventory", 2000)
		payload["op"], payload["sequence"] = "submit", 1
		switch r := task(payload); r["status"] {
		case "pending":
			break settle
		case "busy":
			if time.Now().After(settleDeadline) {
				t.Fatal(r)
			}
			time.Sleep(time.Millisecond)
		default:
			t.Fatal(r)
		}
	}
	if r := await(1, "completed"); r["text"] != "Private inventory result" {
		t.Fatal(r)
	}
	if r := task(object{"op": "status", "sequence": 4}); r["status"] != "unknown" {
		t.Fatal(r)
	}
	t.Log("protected Rust client received a private result, played public audio with a private task still pending, and fenced a late result after reconnect")
}
