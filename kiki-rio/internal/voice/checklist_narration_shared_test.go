package voice

import (
	"bufio"
	"encoding/json"
	"net"
	"strings"
	"testing"
	"time"
)

func TestSharedVoiceContinueReadsCoreAndResumesWithOnePilotTurn(t *testing.T) {
	for _, stage := range []string{"normal", "generating", "playing"} {
		t.Run(stage, func(t *testing.T) { sharedChecklistResume(t, stage) })
	}
}

func sharedChecklistResume(t *testing.T, stage string) {
	created := make(chan struct{}, 1)
	lateTerminal := make(chan struct{}, 1)
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(c *serviceConfig) {
		c.mode = "general"
		c.afterProviderFact = func(fact providerFact) {
			if fact.kind == factCreated && fact.response == "resume-retired" {
				created <- struct{}{}
			}
			if fact.kind == factTerminal && fact.response == "resume-retired" {
				lateTerminal <- struct{}{}
			}
		}
		c.coreRelayGrant = func(e capabilityEnrollment) (coreRelayGrant, bool) {
			return coreRelayGrant{coreRef: fixtureCoreRef, name: "simulator"}, e.device == ([16]byte{1})
		}
	})
	conn, err := net.DialTimeout("tcp", f.ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if err := conn.SetDeadline(time.Now().Add(10 * time.Second)); err != nil {
		t.Fatal(err)
	}
	p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
	p.send(object{"type": "hello", "request_id": 1, "version": 3, "optional_features": []string{activityFeature, coreRelayFeature, capabilityFeature, voiceHandoffFeature}})
	p.read("hello_reply")
	p.read("status")
	initial := p.read("conversation_snapshot")
	p.read("conversation_ready")
	p.read("capability_availability")
	p.read(voiceStateType)
	p.read("activity_state")
	if reply := publishClock(p, 12, true); reply["result"] != "ok" {
		t.Fatal(reply)
	}
	p.read("capability_availability")
	binding := object{"core_instance_id": "local-runtime", "mission_id": "local-mission", "generation": 1, "player_revision": 1}
	capabilities := []object{
		{"id": "query_checklist_status", "readOnly": true, "tool": dcsTool("query_checklist_status", "Read checklist", object{})},
		{"id": "execute_checklist", "readOnly": false, "tool": dcsTool("execute_checklist", "Operate checklist", object{"intent": object{"type": "string"}, "action": object{"type": "string"}}, "intent", "action")},
	}
	p.send(object{"type": coreRelayPublish, "context": object{}, "request_id": 2, "core_instance_id": "local-runtime", "capabilities": capabilities, "mission_state": object{"status": "current", "binding": binding}})
	publication := p.read("core_relay_publish_reply")
	if publication["result"] != "ok" {
		t.Fatal(publication)
	}
	p.read("activity_state")
	p.send(object{"type": activityRequest, "request_id": 3, "conversation_id": initial["conversation_id"], "activity": "dcs", "op": "start", "activity_revision": "0"})
	p.read("activity_state")
	p.read("activity_reply")
	p.send(object{"type": "media_ready", "request_id": 4, "ready": true})
	p.reply(4)
	p.status(nil, false, false)
	p.send(object{"type": "start", "request_id": 5})
	op := p.reply(5)["operation_id"]
	p.status(op, false, false)
	expectSharedEvent(p, "conversation_event", initial, "1", "state")
	f.watch(f.peers)
	turn := func(req, turn int, text string) object {
		pcm := testPCM(12, turn+2)
		sendTurn(p, op, req, turn, pcm)
		if turn == 3 {
			dcsCommit(f, pcm, "call-item-pause")
		} else {
			f.commit(pcm)
		}
		f.provider(f.committed(text))
		create := f.wsCommand("response.create")["response"].(object)
		p.reply(req + 1)
		f.provider(pilotFinal(text, text))
		hostedRead(p, "conversation_event", func(m object) bool { return m["event"].(object)["text"] == text })
		return create
	}
	status := checklistStatus("session", "Test item", 0)
	start := turn(6, 1, "start")
	proposeDCSTool(f, start["metadata"].(object)["turn"].(string), "start", "execute_checklist", `{"intent":"CHK.TEST","action":"start"}`)
	req := hostedRead(p, "core_relay_invoke", nil)
	p.send(object{"type": coreRelayResult, "provider_id": req["provider_id"], "publication_id": req["publication_id"], "call_id": req["call_id"], "conversation_id": req["conversation_id"], "result": "executed", "output": object{"outcome": "executed", "executed": true, "trace_id": "trace", "checklist": status}})
	f.wsCommand("conversation.item.create")
	answer := f.wsCommand("response.create")["response"].(object)
	finishPilotSpeech(f, p, op, answer, "started", "Test item.", true)

	pause := turn(8, 2, "pause")
	const pauseResponse = "first-pause"
	f.provider(responseCreated(pauseResponse, pause["metadata"].(object)["turn"].(string)))
	f.provider(responsePCM(pauseResponse, testPCM(4, 3)))
	audio := hostedRead(p, "output_audio", nil)
	f.provider(responsePartDone(pauseResponse))
	mixed := dcsToolTerminal("pause", "pause_checklist_narration", "{}")
	terminal := mixed["response"].(object)
	spoken := responseTerminal(pauseResponse)["response"].(object)["output"].([]object)[0]
	terminal["output"] = append(terminal["output"].([]object), spoken)
	f.provider(mixed)
	hostedRead(p, "output_done", nil)
	p.send(object{"type": "playback", "operation_id": op, "output_id": audio["output_id"], "state": "complete", "played_samples": 4})
	pauseOutput := f.wsCommand("conversation.item.create")["item"].(object)
	if !strings.Contains(pauseOutput["output"].(string), "paused") {
		t.Fatal(pauseOutput)
	}
	answer = f.wsCommand("response.create")["response"].(object)
	finishPilotSpeech(f, p, op, answer, "paused", "Paused. Say continue when ready.", true)

	resume := turn(10, 3, "continue")
	proposeDCSTool(f, resume["metadata"].(object)["turn"].(string), "resume", "resume_checklist_narration", `{}`)
	read := hostedRead(p, "core_relay_invoke", nil)
	if read["capability_id"] != "query_checklist_status" || read["read_only"] != true {
		t.Fatalf("resume did not perform bound read: %v", read)
	}
	p.send(object{"type": coreRelayResult, "provider_id": read["provider_id"], "publication_id": read["publication_id"], "call_id": read["call_id"], "conversation_id": read["conversation_id"], "result": "executed", "output": status})
	item := f.wsCommand("conversation.item.create")["item"].(object)
	var result object
	if err := json.Unmarshal([]byte(item["output"].(string)), &result); err != nil {
		t.Fatal(err)
	}
	if item["id"] != dcsResultItemID(3) {
		t.Fatalf("resume output missing its turn-local history ID: %v", item["id"])
	}
	if result["result"] != "resumed" || result["current_step"] != "Test item" {
		t.Fatalf("resume output: %v", result)
	}
	answer = f.wsCommand("response.create")["response"].(object)
	if stage != "normal" {
		f.provider(object{"type": "response.created", "response": object{"id": "resume-retired", "metadata": answer["metadata"]}})
		f.provider(assistantItem("resume-retired", "assistant-resume-retired"))
		waitSignal(t, f.ctx, created)
		var output object
		if stage == "playing" {
			f.provider(responsePCM("resume-retired", testPCM(48, 3)))
			f.provider(responsePartDone("resume-retired"))
			f.provider(assistantTerminalText("resume-retired", "Test item."))
			output = hostedRead(p, "output_audio", nil)
			hostedRead(p, "output_done", nil)
			p.send(object{"type": "playback", "operation_id": op, "output_id": output["output_id"], "state": "playing", "played_samples": 24})
			hostedRead(p, "status", func(m object) bool { return m["reason"] == "playback_progress" })
		}
		p.send(object{"type": coreRelayPublish, "context": object{}, "request_id": 22,
			"previous_publication_id": publication["publication_id"], "core_instance_id": "local-runtime",
			"capabilities": []object{}, "mission_state": object{"status": "unavailable"}})
		if stage == "generating" {
			if cancel := f.wsCommand("response.cancel"); cancel["response_id"] != "resume-retired" {
				t.Fatal(cancel)
			}
			f.provider(responsePCM("resume-retired", testPCM(48, 3)))
			f.provider(assistantTerminalText("resume-retired", "Retired checklist item."))
			waitSignal(t, f.ctx, lateTerminal)
		}
		sawAbort := false
		for {
			line, err := readLine(p.r)
			if err != nil {
				t.Fatal(err)
			}
			var event object
			if err := json.Unmarshal(line, &event); err != nil {
				t.Fatal(err)
			}
			switch event["type"] {
			case "output_abort":
				sawAbort = output != nil && event["output_id"] == output["output_id"] && event["reason"] == "context_changed"
			case "output_audio", "output_done":
				t.Fatalf("retired checklist audio reached client: %v", event)
			case "core_relay_publish_reply":
				if event["result"] != "ok" || sawAbort != (output != nil) {
					t.Fatalf("publication did not retire resume: %v, abort=%v", event, sawAbort)
				}
				return
			}
		}
	}
	finishPilotSpeech(f, p, op, answer, "resumed", "Test item.", true)
	pcm := testPCM(12, 6)
	sendTurn(p, op, 12, 4, pcm)
	dcsCommit(f, pcm, "call-item-resume", item["id"].(string))
}
