package voice

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"net"
	"slices"
	"testing"
	"time"
)

type ownerFixturePeer struct {
	peer
	conversation any
	publication  any
	voiceState   object
	next         int
}

func attachOwnerFixture(t *testing.T, ln net.Listener) *ownerFixturePeer {
	t.Helper()
	conn, err := net.DialTimeout("tcp", ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	if err := conn.SetDeadline(time.Now().Add(6 * time.Second)); err != nil {
		t.Fatal(err)
	}
	p := &ownerFixturePeer{peer: peer{t, conn, bufio.NewReaderSize(conn, maxLine)}, next: 3}
	p.send(object{"type": "hello", "request_id": 1, "version": 3,
		"optional_features": []string{capabilityFeature, voiceHandoffFeature, activityFeature, clientActivityFeature, clientActivityOwnerFeature}})
	hello := p.read("hello_reply")
	if !slices.Contains(hello["optional_features"].([]any), any(clientActivityOwnerFeature)) {
		t.Fatal("owner support not negotiated", hello)
	}
	p.conversation = p.until("conversation_ready", nil)["conversation_id"]
	p.send(object{"type": capabilityPublish, "context": object{}, "request_id": 2, "capabilities": []object{}})
	p.voiceState = p.until(voiceStateType, nil)
	p.publication = p.until("capability_publish_reply", object{"request_id": float64(2)})["publication_id"]
	return p
}

func (p *ownerFixturePeer) until(kind string, fields object) object {
	p.t.Helper()
	for {
		line, err := readLine(p.r)
		if err != nil {
			p.t.Fatalf("waiting for %s %v: %v", kind, fields, err)
		}
		var m object
		if err := json.Unmarshal(line, &m); err != nil {
			p.t.Fatal(err)
		}
		matches := m["type"] == kind
		for k, v := range fields {
			matches = matches && m[k] == v
		}
		if matches {
			return m
		}
	}
}

func (p *ownerFixturePeer) request(op string, extra object) int {
	id := p.next
	p.next++
	m := object{"type": clientActivityRequest, "request_id": id, "op": op,
		"conversation_id": p.conversation, "activity_id": "flight_training", "definition_revision": "747261696e696e670000000000000001"}
	for k, v := range extra {
		m[k] = v
	}
	p.send(m)
	return id
}

func (p *ownerFixturePeer) admission() object {
	p.t.Helper()
	reg := p.answer(p.request("register", object{"publication_id": p.publication,
		"capability_ids": []string{}, "instructions": "Benign fixture", "driven": true}), "ok")
	selected := p.answer(p.request("select", object{"activity_revision": reg["activity_revision"]}), "ok")
	return p.answer(p.request("start", object{"activity_revision": selected["activity_revision"]}), "ok")
}

func (p *ownerFixturePeer) answer(id int, result string) object {
	p.t.Helper()
	reply := p.until("client_activity_reply", object{"request_id": float64(id)})
	if reply["result"] != result {
		p.t.Fatalf("owner request %d wanted %s: %v", id, result, reply)
	}
	return reply
}

func (p *ownerFixturePeer) startVoice() {
	p.send(object{"type": "media_ready", "request_id": 100, "ready": true})
	p.until("reply", object{"request_id": float64(100), "result": "ok"})
	p.send(object{"type": "start", "request_id": 101})
	p.until("reply", object{"request_id": float64(101), "result": "ok"})
}

func ownerMediaTask(media object, turn, text string) object {
	return object{"incarnation": media["incarnation"], "operation_id": media["operation_id"],
		"media_epoch": media["media_epoch"], "turn": turn, "text": text, "slow": false}
}

func TestClientActivityOwnerWireReceiptsAndReplacement(t *testing.T) {
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()

	late := make(chan struct{})
	started := make(chan struct{})
	advisory := make(chan struct{})
	advisoryStarted := make(chan struct{})
	defer func() {
		if late != nil {
			close(late)
		}
	}()
	service := serviceConfig{
		mode: "general",
		immediate: &responderProvider{respond: func(context.Context, []byte) ([]byte, error) {
			return nil, errors.New("unexpected public provider")
		}, slot: make(chan struct{}, 1)},
		activityFixtureTranscript: func([]byte) string { return "synthetic request" },
		activityModel: func(ctx context.Context, _ int, instructions, _ string, _ object) (object, error) {
			if instructions == "delay advisory" {
				close(advisoryStarted)
				select {
				case <-advisory:
				case <-ctx.Done():
				}
				return nil, errors.New("synthetic advisory failure")
			}
			return object{"result": "fixture"}, nil
		},
		activitySpeech: func(_ context.Context, text string, _ bool) ([]byte, error) {
			if text == "late fixture" {
				close(started)
				<-late
			}
			return testPCM(48, 11), nil
		},
	}
	go func() { _ = serveVoice(ctx, &capabilityFixtureListener{Listener: ln}, service) }()
	owner := attachOwnerFixture(t, ln)
	mediaPeer := attachOwnerFixture(t, ln)
	start := owner.admission()
	owner.startVoice()
	media := owner.until("client_activity_fact", object{"event": "media", "incarnation": start["incarnation"]})
	request := owner.request("speak", ownerMediaTask(media, "0", "fixture briefing"))
	done := owner.until("output_done", nil)
	reply := owner.answer(request, "executed")
	output := reply["output"].(object)["output_id"]
	if output != done["output_id"] {
		t.Fatalf("reply bound wrong output: %v; %v", reply, done)
	}
	playback := object{"type": "playback", "operation_id": media["operation_id"],
		"output_id": output, "state": "playing", "played_samples": float64(1)}
	owner.send(playback)
	// A subsequent duplicate request proves the reader processed partial
	// playback, without allowing a receipt or additional synthesis.
	owner.send(object{"type": "heartbeat"})
	for {
		line, err := readLine(owner.r)
		if err != nil {
			t.Fatal(err)
		}
		var frame object
		if err := json.Unmarshal(line, &frame); err != nil {
			t.Fatal(err)
		}
		if frame["type"] == "client_activity_fact" && frame["event"] == "played" {
			t.Fatal("partial playback earned credit", frame)
		}
		if frame["type"] == "heartbeat" {
			break
		}
	}
	playback["state"], playback["played_samples"] = "complete", done["final_samples"]
	owner.send(playback)
	ack := owner.until("client_activity_fact", object{"event": "played"})
	if ack["samples"] != done["final_samples"] || ack["request_id"] != float64(request) ||
		ack["output_id"] != output || ack["media_epoch"] != media["media_epoch"] {
		t.Fatal("incorrect owner receipt", ack)
	}
	owner.send(playback)
	owner.send(object{"type": "utterance_start", "request_id": 102, "operation_id": media["operation_id"],
		"utterance_id": 1, "interruption": object{"kind": "none"}})
	owner.until("reply", object{"request_id": float64(102), "result": "ok"})
	pcm := testPCM(48, 2)
	sendInputFrame(owner.peer, media["operation_id"], 1, 0, pcm)
	endInput(owner.peer, media["operation_id"], 103, 1, len(pcm)/2)
	turn := owner.until("client_activity_fact", object{"event": "turn"})
	if turn["text"] != "synthetic request" {
		t.Fatal("did not receive final input fact", turn)
	}
	model := object{"incarnation": media["incarnation"], "operation_id": media["operation_id"], "media_epoch": media["media_epoch"],
		"turn": turn["turn"], "input": turn["text"], "schema": object{"type": "object", "properties": object{}},
		"lane": "advisory", "instructions": "delay advisory"}
	advice := owner.request("model", model)
	select {
	case <-advisoryStarted:
	case <-time.After(time.Second):
		t.Fatal("advisory work did not start")
	}
	model["lane"], model["instructions"] = "primary", "fixture primary"
	owner.answer(owner.request("model", model), "executed")
	close(advisory)
	owner.answer(advice, "unavailable")
	voice := mediaPeer.voiceState
	mediaPeer.send(object{"type": voiceSelect, "request_id": 200, "conversation_id": owner.conversation,
		"voice_revision": voice["voice_revision"]})
	mediaPeer.until(voiceSelectReply, object{"result": "ok"})
	owner.until("client_activity_fact", object{"event": "media", "incarnation": start["incarnation"], "operation_id": nil})
	owner.answer(owner.request("speak", ownerMediaTask(media, "0", "old media")), "stale")
	mediaPeer.send(object{"type": "media_ready", "request_id": 201, "ready": true})
	mediaPeer.until("reply", object{"request_id": float64(201), "result": "ok"})
	second := owner.until("client_activity_fact", object{"event": "media", "incarnation": start["incarnation"]})
	if second["media_epoch"] == media["media_epoch"] {
		t.Fatal("handoff reused media authority")
	}
	lateID := owner.request("speak", ownerMediaTask(second, "0", "late fixture"))
	select {
	case <-started:
	case <-ctx.Done():
		t.Fatal("speech was not admitted")
	case <-time.After(time.Second):
		t.Fatal("speech did not start")
	}
	owner.answer(owner.request("end", object{"incarnation": start["incarnation"]}), "ok")
	restarted := owner.admission()
	if restarted["incarnation"] == start["incarnation"] {
		t.Fatal("fresh Start reused owner identity")
	}
	owner.answer(owner.request("speak", ownerMediaTask(second, "0", "old owner")), "stale")
	close(late)
	owner.answer(lateID, "stale")
	late = nil
	owner.c.Close()
	mediaPeer.until("activity_state", object{"selection": nil,
		"activity_revision": "6", "unavailable_client_activity": "flight_training"})
	next := mediaPeer.admission()
	if next["incarnation"] == restarted["incarnation"] {
		t.Fatal("replacement inherited the old drill")
	}
}
