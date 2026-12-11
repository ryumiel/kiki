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
	"reflect"
	"strings"
	"sync/atomic"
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
	beforeClaim, resumeClaim := make(chan struct{}, 1), make(chan struct{})
	finishTraining := make(chan struct{})
	var holdClaim atomic.Bool
	var modelCalls atomic.Int32
	defer func() {
		select {
		case releaseLate <- struct{}{}:
		default:
		}
	}()
	f := newRealtimeTransportFixture(t, func(ln net.Listener) net.Listener {
		return host.Protect(ln, func(admit func() string) string { return admit() })
	}, nil, func(cfg *serviceConfig) {
		cfg.beforePrivateTaskClaim = func(ctx context.Context) {
			if holdClaim.Load() {
				beforeClaim <- struct{}{}
				select {
				case <-resumeClaim:
				case <-t.Context().Done():
				}
			}
		}
		cfg.activityModel = func(context.Context, int, string, string, object, func(string) bool) (object, error) {
			t.Error("private summary used the activity model")
			return nil, context.Canceled
		}
		cfg.activitySpeech = func(context.Context, string, bool) ([]byte, error) {
			t.Error("private summary used activity speech")
			return nil, context.Canceled
		}
		cfg.activityAudio = func(context.Context) (activityAudioSession, error) {
			t.Error("private summary requested activity audio")
			return nil, context.Canceled
		}
		cfg.privateTaskModel = func(ctx context.Context, _, snapshot string) (string, error) {
			modelCalls.Add(1)
			started <- snapshot
			if snapshot == "Garden inventory" {
				return "Private inventory result", nil
			}
			if snapshot == "Training inventory" {
				select {
				case <-finishTraining:
					return "Private Training result", nil
				case <-ctx.Done():
					return "", ctx.Err()
				}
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
	repository := t.TempDir()
	git := func(args ...string) string {
		t.Helper()
		cmd := exec.CommandContext(f.ctx, "git", append([]string{"-C", repository}, args...)...)
		out, err := cmd.CombinedOutput()
		if err != nil {
			t.Fatalf("synthetic Git %v: %v: %s", args, err, out)
		}
		return strings.TrimSpace(string(out))
	}
	commit := func(path, content string) {
		t.Helper()
		if err := os.WriteFile(filepath.Join(repository, path), []byte(content), 0600); err != nil {
			t.Fatal(err)
		}
		git("add", "--", path)
		git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.test", "commit", "--no-gpg-sign", "-m", "Synthetic fixture")
	}
	git("init", "--initial-branch=main")
	commit("garden.md", "Garden inventory")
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
	markdown := func(fields object) object {
		t.Helper()
		raw, err := json.Marshal(fields)
		if err != nil {
			t.Fatal(err)
		}
		return request("markdown " + string(raw))["result"].(object)
	}
	inspect := func() object { return markdown(object{"op": "inspect"}) }
	grant := func() object {
		return markdown(object{"op": "grant", "source": object{
			"alias": "Garden", "repository": repository, "branch": "main", "path": "garden.md",
		}})
	}
	waitStarted := func(snapshot string) {
		t.Helper()
		select {
		case got := <-started:
			if got != snapshot {
				t.Fatalf("read snapshot %q", got)
			}
		case <-f.ctx.Done():
			t.Fatal("private model did not dispatch")
		}
	}
	submit := func(seq, deadline int, snapshot string) {
		t.Helper()
		fields := privateTaskPayload(snapshot, deadline)
		fields["op"], fields["sequence"] = "submit", seq
		if r := task(fields); r["status"] != "pending" {
			t.Fatal(r)
		}
		waitStarted(snapshot)
	}
	summarize := func(snapshot string) {
		t.Helper()
		for f.ctx.Err() == nil {
			view := markdown(object{"op": "summarize"})
			switch view["result"].(object)["status"] {
			case "pending":
				waitStarted(snapshot)
				return
			case "busy":
				time.Sleep(15 * time.Millisecond)
			default:
				t.Fatal(view)
			}
		}
		t.Fatal("native Markdown task did not dispatch")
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

	if view := request("snapshot")["snapshot"].(object); view["operation_active"] != false || view["shared_activity"].(object)["selection"] != nil {
		t.Fatalf("expected a conversation without selected activity or media: %v", view)
	}
	snapshot := grant()["snapshot"].(object)
	// The model must receive the committed blob even when a dirty working
	// tree contains different bytes.
	if err := os.WriteFile(filepath.Join(repository, "garden.md"), []byte("Uncommitted text"), 0600); err != nil {
		t.Fatal(err)
	}
	summarize("Garden inventory")
	if r := await(1, "completed"); r["text"] != "Private inventory result" {
		t.Fatal(r)
	}
	if r := inspect()["result"].(object); r["text"] != "Private inventory result" || r["old_snapshot"] != false {
		t.Fatal(r)
	}
	commit("unrelated.md", "Unrelated commit")
	view := markdown(object{"op": "refresh"})
	if view["snapshot"].(object)["commit"] == snapshot["commit"] || view["result"].(object)["old_snapshot"] != false {
		t.Fatal(view)
	}
	commit("garden.md", "Hold while public voice runs")
	view = markdown(object{"op": "refresh"})
	if view["result"].(object)["old_snapshot"] != true || modelCalls.Load() != 1 {
		t.Fatal(view)
	}
	summarize("Hold while public voice runs")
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
	if view := markdown(object{"op": "revoke"}); view["snapshot"] != nil || view["result"] != nil || view["revocation"] != "cancelled_after_dispatch" {
		t.Fatal(view)
	}
	if frame := request("snapshot"); frame["snapshot"].(object)["operation_active"] != true {
		t.Fatal("private revocation ended the public operation")
	}
	request("end")
	commit("garden.md", "Training inventory")
	grant()
	request("workspace training-start")
	selected := request("snapshot")["snapshot"].(object)["shared_activity"].(object)
	if selected["selection"] == nil {
		t.Fatal("native Training was not selected")
	}
	summarize("Training inventory")
	if got := request("snapshot")["snapshot"].(object)["shared_activity"]; !reflect.DeepEqual(got, selected) {
		t.Fatalf("summary changed selected Training: %v vs %v", got, selected)
	}
	request("workspace training-end")
	if r := inspect()["result"].(object); r["status"] != "pending" {
		t.Fatal(r)
	}
	close(finishTraining)
	for {
		r := inspect()["result"].(object)
		if r["status"] == "completed" && r["text"] == "Private Training result" {
			break
		}
		if r["status"] != "pending" || f.ctx.Err() != nil {
			t.Fatal(r)
		}
		time.Sleep(15 * time.Millisecond)
	}
	markdown(object{"op": "revoke"})
	grant()
	holdClaim.Store(true)
	for f.ctx.Err() == nil {
		view := markdown(object{"op": "summarize"})
		if view["result"].(object)["status"] == "pending" {
			break
		}
		if view["result"].(object)["status"] != "busy" {
			t.Fatal(view)
		}
		time.Sleep(15 * time.Millisecond)
	}
	select {
	case <-beforeClaim:
	case <-f.ctx.Done():
		t.Fatal("the native Markdown task did not reach dispatch claim")
	}
	calls := modelCalls.Load()
	if view := markdown(object{"op": "revoke"}); view["result"] != nil || view["revocation"] != "cancelled_before_dispatch" {
		t.Fatal(view)
	}
	holdClaim.Store(false)
	close(resumeClaim)
	select {
	case unexpected := <-started:
		t.Fatalf("revoked snapshot reached the private model: %q", unexpected)
	case <-time.After(100 * time.Millisecond):
	}
	if view := inspect(); view["result"] != nil || modelCalls.Load() != calls {
		t.Fatal(view)
	}
	request("start")
	busyDeadline := time.Now().Add(2 * time.Second)
retryBusy:
	for {
		fields := privateTaskPayload("Allow the task to time out", 200)
		fields["op"], fields["sequence"] = "submit", 100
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
	await(100, "timeout")
	if frame := request("snapshot"); frame["snapshot"].(object)["operation_active"] != true {
		t.Fatal("private cancellation or timeout ended the public operation")
	}
	submit(101, 5000, "Finish after replacement")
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
	waitStarted("Garden inventory")
	if r := await(1, "completed"); r["text"] != "Private inventory result" {
		t.Fatal(r)
	}
	if r := task(object{"op": "status", "sequence": 101}); r["status"] != "unknown" {
		t.Fatal(r)
	}
	commit("garden.md", "Hold for owner retirement")
	grant()
	summarize("Hold for owner retirement")
	request("private-task-recover")
	request("markdown-stale")
	if view := inspect(); view["result"] != nil {
		t.Fatal(view)
	}
	markdown(object{"op": "revoke"})

	rejectGrant := func(path, expected string) {
		t.Helper()
		raw, err := json.Marshal(object{"op": "grant", "source": object{
			"alias": "Bad source", "repository": repository, "branch": "main", "path": path,
		}})
		if err != nil {
			t.Fatal(err)
		}
		send("markdown " + string(raw))
		if frame := event("markdown"); frame["ok"] != false || !strings.Contains(frame["error"].(string), expected) {
			t.Fatal(frame)
		}
	}
	commit("huge.md", strings.Repeat("x", 12_001))
	commit("bad.md", string([]byte{0xff}))
	commit("embedded-null.md", "Markdown with a NUL\x00 byte")
	rejectGrant("huge.md", "12,000-byte")
	rejectGrant("bad.md", "UTF-8")
	calls = modelCalls.Load()
	rejectGrant("embedded-null.md", "NUL byte")
	if view := inspect(); view["snapshot"] != nil || view["result"] != nil || modelCalls.Load() != calls {
		t.Fatalf("rejected Markdown changed the inspector or called the model: %v", view)
	}
	rejectGrant("../garden.md", "literal Markdown path")
	blob := git("hash-object", "-w", "garden.md")
	git("update-index", "--add", "--cacheinfo", "120000,"+blob+",linked.md")
	git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.test", "commit", "--no-gpg-sign", "-m", "Synthetic symlink")
	rejectGrant("linked.md", "regular committed file")
	if err := os.WriteFile(filepath.Join(repository, ".git", "commondir"), []byte("..\n"), 0600); err != nil {
		t.Fatal(err)
	}
	rejectGrant("garden.md", "own refs and objects")
	t.Log("protected Rust inspector used committed Git blobs, distinguished path staleness, ran during public playback and Training, and confirmed revocation before and after dispatch")
}
