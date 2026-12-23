//go:build windows || (darwin && cgo && !rio_pairing_verification)

package main

import (
	"bufio"
	"bytes"
	"context"
	"encoding/binary"
	"encoding/json"
	"github.com/ryumiel/kiki/kiki-rio/internal/voicetest"
	"io"
	"maps"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/lifecycle"
	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
)

// This fixture uses the same protected client connection as the CLI pairing
// acceptance. Run with KIKI_TEST_RIO_PRODUCT set to exercise a product binary.
func runClientActivityJourney(t *testing.T, ctx context.Context, profile pairing.Profile) {
	t.Helper()
	conn, err := profile.ConnectSharedConversation(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if err := conn.SetDeadline(time.Now().Add(8 * time.Second)); err != nil {
		t.Fatal(err)
	}
	send := voicetest.Upgrade(t, conn)
	receive := send
	write := func(m map[string]any) {
		t.Helper()
		if err := send.Encode(m); err != nil {
			t.Fatal(err)
		}
	}
	read := func(kind string, request int) map[string]any {
		t.Helper()
		for {
			var m map[string]any
			if err := receive.Decode(&m); err != nil {
				t.Fatalf("waiting for %s/%d: %v", kind, request, err)
			}
			if m["type"] == kind && (request == 0 || m["request_id"] == float64(request)) {
				return m
			}
			if m["type"] == "output_audio" && kind != "output_done" {
				t.Fatalf("unexpected public output while waiting for %s: %v", kind, m["type"])
			}
		}
	}
	check := func(kind string, id int, want string) map[string]any {
		t.Helper()
		m := read(kind, id)
		if m["result"] != want {
			t.Fatalf("request %d: %v, want %s", id, m, want)
		}
		return m
	}
	write(map[string]any{"type": "hello", "request_id": 1, "version": 4,
		"optional_features": []string{"client-activity/1", "device-capabilities/2"}})
	hello := check("hello_reply", 1, "ok")
	if hello["mode"] != "general" || !slices.Contains(hello["optional_features"].([]any), any("client-activity/1")) {
		t.Fatalf("wrong startup negotiation: %v", hello)
	}
	conversation := read("conversation_ready", 0)["conversation_id"]
	write(map[string]any{"type": "capability_publish_v2", "request_id": 2, "context": map[string]any{},
		"capabilities": []map[string]any{{"id": "workspace-status", "readOnly": true, "activity_scoped": true, "tool": map[string]any{
			"type": "function", "name": "workspace_status", "description": "Read the workspace fixture status.",
			"parameters": map[string]any{"type": "object", "properties": map[string]any{}, "required": []string{}, "additionalProperties": false},
		}}}})
	publication := check("capability_publish_reply", 2, "ok")
	respond := func(invoke map[string]any, marker string) {
		t.Helper()
		if invoke["provider_id"] != publication["provider_id"] || invoke["publication_id"] != publication["publication_id"] ||
			invoke["conversation_id"] != conversation || invoke["capability_id"] != "workspace-status" {
			t.Fatalf("lost invocation identity: %v", invoke)
		}
		write(map[string]any{"type": "capability_result", "conversation_id": conversation,
			"provider_id": invoke["provider_id"], "publication_id": invoke["publication_id"],
			"call_id": invoke["call_id"], "result": "executed", "output": map[string]any{"status": marker}})
	}
	request := 3
	for _, activityID := range []string{"workspace-overview", "workspace-summary"} {
		base := map[string]any{"type": "client_activity_request", "conversation_id": conversation,
			"activity_id": activityID, "definition_revision": "1234567890abcdef1234567890abcdef"}
		issue := func(op string, fields map[string]any) int {
			m := maps.Clone(base)
			m["op"], m["request_id"] = op, request
			maps.Copy(m, fields)
			write(m)
			request++
			return request - 1
		}
		register := issue("register", map[string]any{"publication_id": publication["publication_id"],
			"instructions": "Report the published workspace status.", "capability_ids": []string{"workspace-status"}})
		revision := check("client_activity_reply", register, "ok")["activity_revision"]
		selectID := issue("select", map[string]any{"activity_revision": revision})
		revision = check("client_activity_reply", selectID, "ok")["activity_revision"]
		start := issue("start", map[string]any{"activity_revision": revision})
		base["incarnation"] = check("client_activity_reply", start, "ok")["incarnation"]
		contextID := issue("context", map[string]any{"scope_revision": "1", "detail": "clean workspace"})
		check("client_activity_reply", contextID, "ok")
		private := issue("private_task", map[string]any{"capability_id": "workspace-status", "arguments": map[string]any{}})
		privateCall := read("capability_invoke", 0)

		write(map[string]any{"type": "media_ready", "request_id": request, "ready": true})
		check("reply", request, "ok")
		request++
		write(map[string]any{"type": "start", "request_id": request})
		operation := check("reply", request, "ok")["operation_id"]
		request++
		write(map[string]any{"type": "utterance_start", "request_id": request, "operation_id": operation,
			"utterance_id": 1, "interruption": map[string]any{"kind": "none"}})
		check("reply", request, "ok")
		request++
		if err := send.Input(operation.(string), 1, 0, []byte{1, 2}); err != nil {
			t.Fatal(err)
		}
		write(map[string]any{"type": "utterance_end", "request_id": request, "operation_id": operation,
			"utterance_id": 1, "final_samples": 1})
		publicCall := read("capability_invoke", 0)
		if publicCall["call_id"] == privateCall["call_id"] {
			t.Fatal("private and public calls reused an identity")
		}
		respond(publicCall, "public fixture result")
		check("reply", request, "ok")
		request++
		audio := read("output_audio", 0)
		done := read("output_done", 0)
		if audio["output_id"] != done["output_id"] || audio["operation_id"] != operation || done["operation_id"] != operation {
			t.Fatal("output identity changed")
		}
		write(map[string]any{"type": "playback", "operation_id": operation, "output_id": done["output_id"],
			"played_samples": done["final_samples"], "state": "complete"})
		respond(privateCall, "private fixture result")
		reply := check("client_activity_reply", private, "executed")
		if reply["output"].(map[string]any)["status"] != "private fixture result" {
			t.Fatal("private result was not delivered to its request")
		}
		dispatched := issue("private_task", map[string]any{"capability_id": "workspace-status", "arguments": map[string]any{}})
		retiredCall := read("capability_invoke", 0)
		end := issue("end", nil)
		check("client_activity_reply", end, "ok")
		respond(retiredCall, "retired fixture result")
		check("client_activity_reply", dispatched, "stale")
		late := issue("private_task", map[string]any{"capability_id": "workspace-status", "arguments": map[string]any{}})
		check("client_activity_reply", late, "stale")
		t.Logf("%s register/select/start/context/private+public/tool/result/output/playback/end settled", activityID)
	}
}

func runNativeClientActivityJourney(t *testing.T, frontend string, invitation lifecycle.Invitation, trainingProfile string) string {
	t.Helper()
	return runNativeConversationJourney(t, frontend, invitation, trainingProfile, false)
}

func runNativeConversationJourney(t *testing.T, frontend string, invitation lifecycle.Invitation, trainingProfile string, base bool) string {
	t.Helper()
	root := filepath.Join(t.TempDir(), "A")
	if trainingProfile != "" {
		root = trainingProfile
	}
	if err := os.MkdirAll(root, 0700); err != nil {
		t.Fatal(err)
	}
	for name, content := range map[string][]byte{"file-audio-profile": []byte("activity-fixture"), "input.wav": activityInputWAV()} {
		if err := os.WriteFile(filepath.Join(root, name), content, 0600); err != nil {
			t.Fatal(err)
		}
	}
	sink := filepath.Join(root, "output.pcm")
	defer os.Remove(sink)
	ctx, cancel := context.WithTimeout(t.Context(), 25*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, frontend, "--exact",
		"client_transport::client_transport_file_audio_driver::file_audio_frontend_driver", "--ignored", "--nocapture")
	cmd.Env = append(os.Environ(), "KIKI_FILE_AUDIO_FRONTEND="+root, "KIKI_FILE_AUDIO_PCM="+sink,
		"KIKI_FILE_AUDIO_ADDRESS="+invitation.Address, "KIKI_FILE_AUDIO_LABEL=A")
	input, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	output, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	var log bytes.Buffer
	cmd.Stderr = &log
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	waited := false
	defer func() {
		if !waited {
			cancel()
			_ = cmd.Wait()
		}
		if t.Failed() {
			t.Log(log.String())
		}
	}()
	reader := bufio.NewScanner(output)
	reader.Buffer(make([]byte, 4096), 256*1024)
	var invoked []string
	event := func(kind string) map[string]any {
		t.Helper()
		for reader.Scan() {
			var frame map[string]any
			if json.Unmarshal(reader.Bytes(), &frame) == nil {
				if frame["event"] == "workspace-invocation" {
					id, ok := frame["call_id"].(string)
					if !ok || slices.Contains(invoked, id) {
						t.Fatal("Native Frontend invocation lost its identity")
					}
					invoked = append(invoked, id)
				}
				if frame["event"] == kind {
					return frame
				}
			}
		}
		t.Fatalf("no Native Frontend %s event (%v)", kind, reader.Err())
		return nil
	}
	write := func(line string) {
		t.Helper()
		if _, err := io.WriteString(input, line+"\n"); err != nil {
			t.Fatal(err)
		}
	}
	request := func(operation, kind string) map[string]any {
		t.Helper()
		write(operation)
		reply := event(kind)
		if reply["ok"] != true {
			t.Fatalf("Native Frontend %s failed: %v", operation, reply)
		}
		return reply
	}
	if event("profile")["reuse"] != true {
		write(invitation.Code)
		event("enrolled")
	}
	waitFor := func(predicate func(map[string]any) bool) {
		t.Helper()
		for ctx.Err() == nil {
			if frame := request("observe", "observe"); predicate(frame) {
				return
			}
		}
		t.Fatal("Native Frontend state did not settle")
	}
	selected := false
	waitFor(func(frame map[string]any) bool {
		view := frame["snapshot"].(map[string]any)
		if trainingProfile != "" {
			return view["shared_activity"] != nil && view["shared_conversation_id"] != nil
		}
		// A preceding native journey leaves the same conversation paused.
		// Select once on the advertised revision, then observe owner readiness.
		if view["shared_voice_role"] == "paused" && !selected {
			selected = true
			request("select", "select")
		}
		return view["shared_voice_role"] == "owner" && view["input_ready"] == true && view["output_ready"] == true
	})
	if base {
		want := func(op, result string) map[string]any {
			t.Helper()
			frame := request("base "+op, "base")["result"].(map[string]any)
			if frame["result"] != result {
				t.Fatalf("base %s = %v, want %s", op, frame, result)
			}
			return frame
		}
		want("status", "definition_required")
		write("start")
		if frame := event("start"); frame["ok"] != false || frame["snapshot"].(map[string]any)["operation_active"] != false {
			t.Fatalf("voice was admitted without a definition: %v", frame)
		}
		want("empty", "ok")
		request("start", "start")
		a := want("replace-a", "ok")
		request("press", "press")
		for range 65 {
			want("replace-b", "ok")
		}
		request("release", "release")
		waitFor(func(frame map[string]any) bool {
			return frame["media"].(map[string]any)["played_samples"] == float64(481)
		})
		write("base observations")
		observed := event("base")["observations"].([]any)
		if len(observed) != 1 {
			t.Fatalf("native observed %d admissions, want one", len(observed))
		}
		fact := observed[0].(map[string]any)
		if fact["revision"] != a["revision"] || fact["incarnation"] != a["incarnation"] || fact["source_snapshot"].(map[string]any)["version"] != "replace-a" {
			t.Fatalf("native returned the wrong captured snapshot: %v", fact)
		}
		request("end", "end")
		want("retire", "ok")
		want("status", "definition_required")
		input.Close()
		waited = true
		if err := cmd.Wait(); err != nil {
			t.Fatalf("native base-definition worker: %v", err)
		}
		t.Log("built Rio and Rust Frontend exercised empty definition, protected registration, capture across replacement, playback, and retirement")
		return ""
	}
	var activityRevision string
	if trainingProfile != "" {
		op := "training-start"
		if invitation.Code == "" {
			op = "training-end"
		}
		result := request("workspace "+op, "workspace")["result"].(map[string]any)
		state := result["snapshot"].(map[string]any)
		activityRevision, _ = state["activity_revision"].(string)
		if activityRevision == "" || (state["selection"] != nil) != (op == "training-start") {
			t.Fatal("unexpected Training selection", state)
		}
	}
	activities := []string{"workspace-native-a", "workspace-native-b"}
	if trainingProfile != "" {
		activities = nil
	}
	for i, activity := range activities {
		for _, operation := range []string{"install " + activity, "register", "select", "start", "context"} {
			reply := request("workspace "+operation, "workspace")["result"].(map[string]any)
			if reply["result"] != "ok" && reply["result"] != "installed" {
				t.Fatalf("Native Frontend %s: %v", operation, reply)
			}
		}
		request("start", "start")
		request("press", "press")
		request("release", "release")
		waitFor(func(frame map[string]any) bool {
			media := frame["media"].(map[string]any)
			if len(invoked) != i+1 || media["played_samples"] != float64(481*(i+1)) {
				return false
			}
			expected := "capability-" + invoked[i] + " executed workspace-status: capability_executed"
			actions := frame["snapshot"].(map[string]any)["observed_actions"].([]any)
			if !slices.Contains(actions, any(expected)) {
				return false
			}
			count := 0
			for _, stage := range media["stages"].([]any) {
				if stage.(map[string]any)["stage"] == "playback_complete_queued" {
					count++
				}
			}
			return count == i+1
		})
		request("workspace end", "workspace")
		t.Logf("%s native registration, tool completion and %d cumulative software playback samples verified", activity, 481*(i+1))
	}
	if err := input.Close(); err != nil {
		t.Fatal(err)
	}
	for reader.Scan() {
	}
	waited = true
	if err := cmd.Wait(); err != nil {
		t.Fatalf("Native Frontend fixture exit: %v", err)
	}
	return activityRevision
}

func activityInputWAV() []byte {
	const samples, rate = 1501, 24_000
	wav := make([]byte, 44+samples*2)
	copy(wav, "RIFF")
	binary.LittleEndian.PutUint32(wav[4:], uint32(len(wav)-8))
	copy(wav[8:], "WAVEfmt ")
	binary.LittleEndian.PutUint32(wav[16:], 16)
	binary.LittleEndian.PutUint16(wav[20:], 1)
	binary.LittleEndian.PutUint16(wav[22:], 1)
	binary.LittleEndian.PutUint32(wav[24:], rate)
	binary.LittleEndian.PutUint32(wav[28:], rate*2)
	binary.LittleEndian.PutUint16(wav[32:], 2)
	binary.LittleEndian.PutUint16(wav[34:], 16)
	copy(wav[36:], "data")
	binary.LittleEndian.PutUint32(wav[40:], samples*2)
	for i := 0; i < samples; i++ {
		binary.LittleEndian.PutUint16(wav[44+i*2:], uint16(4000+i%47*91))
	}
	return wav
}
