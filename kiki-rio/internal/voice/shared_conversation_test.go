package voice

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"net"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

type sharedFixtureListener struct {
	net.Listener
	legacyFirst bool
}

func (l *sharedFixtureListener) Accept() (net.Conn, error) {
	conn, err := l.Listener.Accept()
	if err != nil {
		return nil, err
	}
	peer := sharedFixtureConn{Conn: conn, legacy: l.legacyFirst}
	l.legacyFirst = false
	return peer, nil
}

type sharedFixtureConn struct {
	net.Conn
	legacy bool
}

func (p sharedFixtureConn) SharedConversation() bool   { return !p.legacy }
func (sharedFixtureConn) ClaimPairingAttachment() bool { return true }
func (sharedFixtureConn) PairingRevoked() bool         { return false }
func (sharedFixtureConn) PairingAttachmentRetired()    {}

func joinShared(t *testing.T, ln net.Listener, hello object) (peer, object) {
	t.Helper()
	conn, err := net.DialTimeout("tcp", ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	if err := conn.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
		t.Fatal(err)
	}
	p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
	p.send(hello)
	h := p.read("hello_reply")
	if _, advertised := h["optional_features"]; advertised {
		t.Fatal("the base server unexpectedly advertised an optional feature")
	}
	p.read("status")
	return p, p.read("conversation_snapshot")
}

func expectSharedFrame(p peer, wantType string, ref object, wantSeq string) object {
	p.t.Helper()
	got := p.read(wantType)
	if got["conversation_id"] != ref["conversation_id"] || got["seq"] != wantSeq {
		p.t.Fatalf("wrong conversation reference: %v", got)
	}
	return got
}

func expectSharedEvent(p peer, frameType string, ref object, seq, kind string) object {
	p.t.Helper()
	frame := expectSharedFrame(p, frameType, ref, seq)
	event, ok := frame["event"].(object)
	if !ok || event["type"] != kind {
		p.t.Fatalf("wrong conversation event: %v", frame)
	}
	return event
}

func restartRequest(id int, snapshot object) object {
	return object{"type": "conversation_restart", "request_id": id, "conversation_id": snapshot["conversation_id"]}
}

func TestSharedConversationRecoveryAndRestart(t *testing.T) {
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &sharedFixtureListener{Listener: ln}
	}, nil, func(*serviceConfig) {})

	primary, initial := joinShared(t, f.ln, object{"type": "hello", "request_id": 1, "version": 3})
	expectSharedFrame(primary, "conversation_ready", initial, "0")
	primary.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	primary.reply(2)
	primary.status(nil, false, false)
	primary.send(object{"type": "start", "request_id": 3})
	op := primary.reply(3)["operation_id"]
	primary.status(op, false, false)
	expectSharedEvent(primary, "conversation_event", initial, "1", "state")
	f.watch(f.peers)

	observer, joined := joinShared(t, f.ln, object{
		"type": "hello", "request_id": 1, "version": 3, "optional_features": []string{},
	})
	expectSharedEvent(observer, "conversation_history", initial, "1", "state")
	expectSharedFrame(observer, "conversation_ready", joined, "1")
	observer.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	if reply := observer.read("reply"); reply["result"] != "not_ready" {
		t.Fatalf("observer received media authority: %v", reply)
	}
	if err := observer.c.Close(); err != nil {
		t.Fatal(err)
	}

	pcm := testPCM(17, 41)
	sendTurn(primary, op, 4, 1, pcm)
	f.commit(pcm)
	f.provider(f.committed("pilot-1"))
	f.provider(responseCreated("r1", f.responseCreate()))
	primary.reply(5)
	f.provider(pilotFinal("pilot-1", "What time is it?"))
	if event := expectSharedEvent(primary, "conversation_event", initial, "2", "transcript"); event["text"] != "What time is it?" {
		t.Fatal(event)
	}
	f.provider(pilotFinal("pilot-1", "duplicate final"))

	primary.send(restartRequest(6, object{"conversation_id": newConversationID()}))
	if got := expectSharedFrame(primary, "conversation_restart_reply", initial, "2"); got["result"] != "stale" {
		t.Fatal(got)
	}

	rejoined, snapshot := joinShared(t, f.ln, object{
		"type": "hello", "request_id": 1, "version": 3, "optional_features": []string{"future-feature/7"},
	})
	if snapshot["seq"] != "2" || snapshot["state"].(object)["operation_id"] != op {
		t.Fatal(snapshot)
	}
	expectSharedEvent(rejoined, "conversation_history", initial, "1", "state")
	expectSharedEvent(rejoined, "conversation_history", initial, "2", "transcript")
	expectSharedFrame(rejoined, "conversation_ready", initial, "2")

	f.provider(assistantItem("r1", "assistant-r1"))
	output := sendAnswer(f, primary, op, 32, false)
	f.provider(responsePartDone("r1"))
	f.provider(assistantTerminalText("r1", "Twelve thirty."))
	primary.read("output_done")
	for _, p := range []peer{primary, rejoined} {
		if event := expectSharedEvent(p, "conversation_event", initial, "3", "transcript"); event["text"] != "Twelve thirty." {
			t.Fatal(event)
		}
	}
	rejoined.send(restartRequest(10, initial))
	primary.status(nil, false, false)
	next := primary.read("conversation_event")
	if next["conversation_id"] == initial["conversation_id"] || next["seq"] != "4" ||
		next["event"].(object)["type"] != "restarted" || next["event"].(object)["state"].(object)["activity"] != nil {
		t.Fatalf("restart did not publish fresh General: %v", next)
	}
	expectSharedEvent(rejoined, "conversation_event", next, "4", "restarted")
	if got := expectSharedFrame(rejoined, "conversation_restart_reply", next, "4"); got["result"] != "ok" {
		t.Fatal(got)
	}
	primary.send(restartRequest(11, initial))
	if got := expectSharedFrame(primary, "conversation_restart_reply", next, "4"); got["result"] != "stale" {
		t.Fatal(got)
	}
	// A report already queued by the selected voice device can cross restart.
	primary.send(object{"type": "playback", "operation_id": op, "output_id": output, "played_samples": 16, "state": "playing"})
	heartbeat(primary)
	heartbeat(rejoined)

	after, fresh := joinShared(t, f.ln, object{"type": "hello", "request_id": 1, "version": 3})
	if fresh["conversation_id"] != next["conversation_id"] || fresh["seq"] != "4" || fresh["state"].(object)["operation_id"] != nil {
		t.Fatal(fresh)
	}
	expectSharedFrame(after, "conversation_ready", next, "4")
	primary.send(object{"type": "start", "request_id": 12})
	newOp := primary.reply(12)["operation_id"]
	if !operation(newOp) || newOp == op {
		t.Fatalf("selected voice peer could not start a fresh operation: %v", newOp)
	}
	primary.status(newOp, false, false)
	for _, p := range []peer{primary, rejoined, after} {
		expectSharedEvent(p, "conversation_event", next, "5", "state")
	}

	primary.send(restartRequest(13, next))
	primary.status(nil, false, false)
	final := primary.read("conversation_event")
	if final["conversation_id"] == next["conversation_id"] || final["seq"] != "6" || final["event"].(object)["type"] != "restarted" {
		t.Fatalf("voice-attached peer could not restart the conversation: %v", final)
	}
	if got := expectSharedFrame(primary, "conversation_restart_reply", final, "6"); got["result"] != "ok" {
		t.Fatal(got)
	}
	for _, p := range []peer{rejoined, after} {
		expectSharedEvent(p, "conversation_event", final, "6", "restarted")
	}
}

func TestSharedConversationClientWireFixtures(t *testing.T) {
	data, err := os.ReadFile(filepath.Join("..", "..", "..", "contracts", "fixtures", "rio-shared-conversation-v1.json"))
	if err != nil {
		t.Fatal(err)
	}
	var fixtures struct {
		Cases []struct {
			ID        string          `json:"id"`
			Direction string          `json:"direction"`
			Valid     bool            `json:"valid"`
			Message   json.RawMessage `json:"message"`
		} `json:"wire_cases"`
	}
	if err := json.Unmarshal(data, &fixtures); err != nil {
		t.Fatal(err)
	}
	for _, tc := range fixtures.Cases {
		if tc.Direction != "client" {
			continue
		}
		t.Run(tc.ID, func(t *testing.T) {
			c, err := decodeShared(tc.Message, true)
			valid := err == nil && !c.invalidCapabilityBody
			if valid && c.kind == capabilityPublish {
				_, valid = capabilityDescriptors(c.data["capabilities"].([]any))
			}
			if valid != tc.Valid {
				t.Fatalf("decode/validation returned %t (%v), expected valid=%t", valid, err, tc.Valid)
			}
		})
	}
}

func TestSharedRecoveryQueueCrossesRestartBeforeLateOutcomes(t *testing.T) {
	s := &voiceService{config: serviceConfig{mode: "general"}, peers: make(map[*voiceAttachment]struct{})}
	s.shared.open()
	old := s.shared.id
	operation := &voiceOperation{sharedID: old, state: conversation{id: newConversationID()}}
	outcome := func(op *voiceOperation, trace string) {
		s.settleDCSOutcome(dcsToolResult{operation: op, result: object{
			"trace_id": trace, "intent": "fixture", "outcome": "unknown", "reason": "unknown",
		}})
	}
	outcome(operation, "visible-before-restart")

	server, client := net.Pipe()
	defer server.Close()
	defer client.Close()
	if err := client.SetDeadline(time.Now().Add(2 * time.Second)); err != nil {
		t.Fatal(err)
	}
	observer := &voiceAttachment{conn: server, out: make(chan deliveryItem, 4)}
	observer.attachment = &attachment{hello: true, shared: true, send: func(m object) error {
		return observer.enqueue(deliveryItem{message: m})
	}}
	s.peers[observer] = struct{}{}
	if err := s.subscribeShared(observer); err != nil {
		t.Fatal(err)
	}
	if err := s.restartShared(observer, command{kind: "conversation_restart", data: restartRequest(10, object{"conversation_id": old})}); err != nil {
		t.Fatal(err)
	}
	outcome(operation, "retired-after-restart")
	outcome(&voiceOperation{sharedID: s.shared.id, state: conversation{id: newConversationID()}}, "current-after-restart")
	close(observer.out)

	// Start the writer only after a restart and another result have crossed
	// the recovery cutoff. The captured history must stay intact and isolated.
	done := make(chan error, 1)
	go func() { done <- s.writeDelivery(observer) }()
	p := peer{t, client, bufio.NewReaderSize(client, maxLine)}
	oldRef := object{"conversation_id": old}
	newRef := object{"conversation_id": s.shared.id}
	expectSharedFrame(p, "conversation_snapshot", oldRef, "1")
	if event := expectSharedEvent(p, "conversation_history", oldRef, "1", "outcome"); event["record"].(object)["trace_id"] != "visible-before-restart" {
		t.Fatal(event)
	}
	expectSharedFrame(p, "conversation_ready", oldRef, "1")
	expectSharedEvent(p, "conversation_event", newRef, "2", "restarted")
	expectSharedFrame(p, "conversation_restart_reply", newRef, "2")
	if event := expectSharedEvent(p, "conversation_event", newRef, "3", "outcome"); event["record"].(object)["trace_id"] != "current-after-restart" {
		t.Fatalf("a retired result crossed the restart: %v", event)
	}
	if err := <-done; err != nil {
		t.Fatal(err)
	}
}

func TestSharedFanoutOffersCurrentSequenceBeforeDetachingSlowCapabilityProvider(t *testing.T) {
	for range 16 {
		s := &voiceService{peers: make(map[*voiceAttachment]struct{})}
		s.shared.open()
		server, client := net.Pipe()
		slow := &voiceAttachment{conn: server, out: make(chan deliveryItem)}
		slow.attachment = &attachment{hello: true, shared: true, send: func(object) error {
			return errors.New("slow writer queue full")
		}}
		s.peers[slow] = struct{}{}
		timer := time.NewTimer(time.Hour)
		call := &capabilityCall{
			id: "1", conversation: s.shared.id, operation: newConversationID(), timer: timer,
			selection: capabilitySelection{
				publication: &capabilityPublication{peer: slow},
				definition:  object{"id": deviceClockCapability},
			},
		}
		call.state.Store(capabilityWriting)
		s.capabilityCalls = map[string]*capabilityCall{"1": call}
		var order [8][]string
		for i := range order {
			p := &voiceAttachment{attachment: &attachment{hello: true, shared: true, send: func(frame object) error {
				order[i] = append(order[i], frame["seq"].(string))
				return nil
			}}}
			s.peers[p] = struct{}{}
		}

		s.publishSharedRecord(object{"type": "state", "state": s.shared.state.wire()})
		client.Close()
		timer.Stop()
		for _, seq := range order {
			if len(seq) != 2 || seq[0] != "1" || seq[1] != "2" {
				t.Fatalf("observer received %v, want state before detach outcome", seq)
			}
		}
	}
}

func TestSharedRestartRetiresActiveDrill(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	speechCanceled := false
	s := &voiceService{
		ctx: ctx, config: serviceConfig{mode: "general"},
		peers: make(map[*voiceAttachment]struct{}), fences: make(map[*deliveryEpoch]*voiceAttachment),
	}
	s.shared.open()
	s.state = conversation{id: newConversationID()}
	old := s.shared.id
	s.shared.state = sharedState{operation: s.state.id, activity: "training"}

	p := &voiceAttachment{epoch: &deliveryEpoch{}, out: make(chan deliveryItem, 8)}
	p.attachment = &attachment{session: &s.state, hello: true, ready: true, shared: true, send: func(m object) error {
		return p.enqueue(deliveryItem{message: m})
	}}
	s.peers[p] = struct{}{}
	s.current = p
	opCtx, cancelOperation := context.WithCancel(ctx)
	defer cancelOperation()
	s.operation = &voiceOperation{ctx: opCtx, cancel: cancelOperation, state: s.state, sharedID: old, provider: &responderProvider{}}
	oldEpoch := p.epoch
	timerStopped := false
	s.generation = &generation{origin: p, epoch: oldEpoch, activityOutput: &clientActivityOutput{}, cancelActivitySpeech: func() { speechCanceled = true }, stop: func() { timerStopped = true }}
	if err := s.restartShared(p, command{kind: "conversation_restart", data: restartRequest(1, object{"conversation_id": old})}); err != nil {
		t.Fatal(err)
	}
	s.workers.Wait()
	if !speechCanceled {
		t.Fatal("restart did not cancel the activity speech task")
	}
	if !timerStopped || opCtx.Err() == nil || !oldEpoch.revoked.Load() || s.generation != nil || s.operation != nil {
		t.Fatal("restart left old drill work active")
	}
	if s.current != p || !p.ready || s.shared.id == old || s.shared.state.activity != "" {
		t.Fatal("restart did not preserve voice selection and clear the activity")
	}
}

func TestSharedJoinAndRestartDuringLegacyProviderSetup(t *testing.T) {
	entered := make(chan struct{})
	var firstSetup atomic.Bool
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &sharedFixtureListener{Listener: ln, legacyFirst: true}
	}, nil, func(cfg *serviceConfig) {
		setup := cfg.setup
		cfg.setup = func(ctx context.Context, prompts object) (streamingProvider, error) {
			if firstSetup.CompareAndSwap(false, true) {
				close(entered)
				<-ctx.Done()
				return nil, ctx.Err()
			}
			return setup(ctx, prompts)
		}
	})

	media := realPeer(t, f.ln)
	readyPeer(media, nil)
	media.send(object{"type": "start", "request_id": 3})
	waitSignal(t, f.ctx, entered)

	observer, original := joinShared(t, f.ln, object{"type": "hello", "request_id": 1, "version": 3})
	if state := original["state"].(object); original["seq"] != "0" || state["operation_id"] != nil {
		t.Fatalf("unexpected recovery during setup: %v", original)
	}
	expectSharedFrame(observer, "conversation_ready", original, "0")

	observer.send(restartRequest(4, original))
	if reply := media.read("reply"); reply["request_id"] != float64(3) || reply["result"] != "not_ready" ||
		reply["reason"] != "operation_ended" || reply["operation_id"] != nil {
		t.Fatalf("restart did not settle the media owner's Start: %v", reply)
	}
	media.status(nil, false, false)
	restarted := observer.read("conversation_event")
	if restarted["conversation_id"] == original["conversation_id"] || restarted["seq"] != "1" ||
		restarted["event"].(object)["type"] != "restarted" {
		t.Fatal(restarted)
	}
	if reply := expectSharedFrame(observer, "conversation_restart_reply", restarted, "1"); reply["result"] != "ok" {
		t.Fatal(reply)
	}

	media.send(object{"type": "start", "request_id": 5})
	op := media.reply(5)["operation_id"]
	if !operation(op) {
		t.Fatalf("the original media connection could not Start again: %v", op)
	}
	media.status(op, false, false)
	expectSharedEvent(observer, "conversation_event", restarted, "2", "state")
}

func TestSharedTranscriptSurvivesFullMediaQueue(t *testing.T) {
	for _, speaker := range []string{"pilot", "rio"} {
		t.Run(speaker, func(t *testing.T) {
			server, client := net.Pipe()
			defer server.Close()
			defer client.Close()
			s := &voiceService{
				config: serviceConfig{mode: "general"}, retiring: make(map[*voiceAttachment]struct{}),
				peers: make(map[*voiceAttachment]struct{}), state: conversation{id: newConversationID()},
			}
			s.shared.open()
			media := &voiceAttachment{conn: server, epoch: &deliveryEpoch{}, out: make(chan deliveryItem, 1)}
			media.attachment = &attachment{session: &s.state, hello: true, ready: true}
			media.out <- deliveryItem{}

			observer := &voiceAttachment{out: make(chan deliveryItem, 2)}
			observer.attachment = &attachment{hello: true, shared: true, send: func(m object) error {
				return observer.enqueue(deliveryItem{message: m})
			}}
			s.peers[media], s.peers[observer] = struct{}{}, struct{}{}
			s.current = media

			const text = "final exchange"
			if speaker == "pilot" {
				s.pilot = &pilotTurn{origin: media, epoch: media.epoch, item: "pilot-1", delivery: &deliveryEpoch{}}
				s.receivePilotFinal(providerFact{kind: factPilotFinal, item: "pilot-1", text: text})
			} else {
				part := assistantPart{item: "assistant-1"}
				s.generation = &generation{
					origin: media, epoch: media.epoch, token: 1, stop: func() {},
					response: "response-1", progress: responseProgress{part: part, donePart: part},
				}
				media.output, media.outputSamples = 1, 16
				media.delivery = &deliveryState{token: 1, response: "response-1", part: part}
				s.onProvider(providerFact{kind: factTerminal, response: "response-1", token: 1, part: part, text: text})
			}
			if s.current != nil {
				t.Fatal("media queue overflow did not detach its connection")
			}
			select {
			case item := <-observer.out:
				event := item.message["event"].(object)
				if item.message["type"] != "conversation_event" || item.message["seq"] != "1" ||
					event["type"] != "transcript" || event["speaker"] != speaker || event["text"] != text {
					t.Fatalf("wrong live transcript: %v", item.message)
				}
			default:
				t.Fatal("observer did not receive the final transcript")
			}
			if err := s.subscribeShared(observer); err != nil {
				t.Fatal(err)
			}
			recovery := (<-observer.out).recovery
			if len(recovery.history) != 1 || recovery.history[0].seq != 1 || recovery.history[0].payload["text"] != text {
				t.Fatalf("final transcript was not retained once: %+v", recovery)
			}
		})
	}
}

func TestSharedHistoryRecordBoundaryFreezesQueuedRecovery(t *testing.T) {
	s := &voiceService{peers: make(map[*voiceAttachment]struct{})}
	s.shared.open()
	ref := object{"conversation_id": s.shared.id}
	stateEvent := object{"type": "state", "state": s.shared.state.wire()}
	for range maxSharedHistoryRecords {
		s.publishSharedRecord(stateEvent)
	}

	server, client := net.Pipe()
	defer server.Close()
	defer client.Close()
	if err := client.SetDeadline(time.Now().Add(10 * time.Second)); err != nil {
		t.Fatal(err)
	}
	observer := &voiceAttachment{out: make(chan deliveryItem, 1)}
	if err := s.subscribeShared(observer); err != nil {
		t.Fatal(err)
	}
	recovery := (<-observer.out).recovery
	done := make(chan error, 1)
	go func() { done <- recovery.write(server) }()
	p := peer{t, client, bufio.NewReaderSize(client, maxLine)}
	cutoff := strconv.Itoa(maxSharedHistoryRecords)
	if snap := expectSharedFrame(p, "conversation_snapshot", ref, cutoff); snap["history_truncated"] != false {
		t.Fatalf("history truncated before the count limit was exceeded: %v", snap)
	}

	// The recovery writer is sending its captured window while the owner evicts
	// the first record and prepares another recovery at the greater cutoff.
	s.publishSharedRecord(stateEvent)
	if err := s.subscribeShared(observer); err != nil {
		t.Fatal(err)
	}
	next := (<-observer.out).recovery
	if !next.historyTruncated || next.id != s.shared.id || next.seq != maxSharedHistoryRecords+1 ||
		len(next.history) != maxSharedHistoryRecords || next.history[0].seq != 2 {
		t.Fatalf("unexpected recovery after eviction, cutoff=%d, first=%d, count=%d, truncated=%t",
			next.seq, s.shared.history[0].seq, len(next.history), next.historyTruncated)
	}
	for i := 1; i <= maxSharedHistoryRecords; i++ {
		expectSharedEvent(p, "conversation_history", ref, strconv.Itoa(i), "state")
	}
	expectSharedFrame(p, "conversation_ready", ref, cutoff)
	if err := <-done; err != nil {
		t.Fatal(err)
	}

	go func() { done <- next.write(server) }()
	nextCutoff := strconv.FormatUint(next.seq, 10)
	if snap := expectSharedFrame(p, "conversation_snapshot", ref, nextCutoff); snap["history_truncated"] != true {
		t.Fatalf("snapshot after eviction omitted the truncation: %v", snap)
	}
	observer.attachment = &attachment{send: func(m object) error {
		return observer.enqueue(deliveryItem{message: m})
	}}
	s.peers[observer] = struct{}{}
	if err := s.restartShared(observer, command{kind: "conversation_restart", data: restartRequest(1, ref)}); err != nil {
		t.Fatal(err)
	}
	<-observer.out // Restart reply.
	if err := s.subscribeShared(observer); err != nil {
		t.Fatal(err)
	}
	fresh := (<-observer.out).recovery
	if fresh.historyTruncated || len(fresh.history) != 0 || fresh.id == ref["conversation_id"] ||
		fresh.seq != next.seq+1 || s.shared.historyWireBytes != 0 {
		t.Fatal("restart did not reset the history window while preserving the sequence")
	}
	for i := 2; i <= maxSharedHistoryRecords+1; i++ {
		expectSharedEvent(p, "conversation_history", ref, strconv.Itoa(i), "state")
	}
	expectSharedFrame(p, "conversation_ready", ref, nextCutoff)
	if err := <-done; err != nil {
		t.Fatal(err)
	}

	go func() { done <- fresh.write(server) }()
	freshCutoff := strconv.FormatUint(fresh.seq, 10)
	freshRef := object{"conversation_id": fresh.id}
	if snap := expectSharedFrame(p, "conversation_snapshot", freshRef, freshCutoff); snap["history_truncated"] != false {
		t.Fatalf("restart retained the previous truncation flag: %v", snap)
	}
	expectSharedFrame(p, "conversation_ready", freshRef, freshCutoff)
	if err := <-done; err != nil {
		t.Fatal(err)
	}
}

func TestSharedHistoryEncodedByteBoundary(t *testing.T) {
	t.Run("exact limit", func(t *testing.T) {
		var history sharedConversation
		for n := 1; n <= maxSharedHistoryWireBytes/maxLine; n++ {
			history.retain(sharedEvent{seq: uint64(n), wireBytes: maxLine})
		}
		if history.historyTruncated || history.historyWireBytes != maxSharedHistoryWireBytes {
			t.Fatal("history at the exact limit was not retained")
		}
		history.retain(sharedEvent{seq: history.history[len(history.history)-1].seq + 1, wireBytes: 1})
		if !history.historyTruncated || history.history[0].seq != 2 || history.historyWireBytes != maxSharedHistoryWireBytes-maxLine+1 {
			t.Fatal("one encoded byte over the limit did not remove just the oldest record")
		}
	})

	t.Run("encoded frames", func(t *testing.T) {
		var history sharedConversation
		history.open()
		payload := object{"type": "transcript", "operation_id": newConversationID(), "speaker": "pilot",
			"text": strings.Repeat("\u0001", maxTranscriptRunes), "final": true}
		var originalSizes []int
		var originalBytes int
		for originalBytes <= maxSharedHistoryWireBytes {
			frame := sharedEvent{id: history.id, seq: history.seq + 1, payload: payload}
			var wire bytes.Buffer
			if err := encode(&wire, frame.wire("conversation_history")); err != nil {
				t.Fatal(err)
			}
			originalSizes = append(originalSizes, wire.Len())
			originalBytes += wire.Len()
			if _, ok := history.append(payload); !ok {
				t.Fatal("valid history frame was rejected")
			}
			if originalBytes <= maxSharedHistoryWireBytes && (history.historyTruncated || history.historyWireBytes != originalBytes) {
				t.Fatal("retention did not account for the exact encoded frame size")
			}
		}
		if !history.historyTruncated || len(originalSizes) >= maxSharedHistoryRecords ||
			len(history.history) != len(originalSizes)-1 || history.history[0].seq != 2 ||
			history.historyWireBytes != originalBytes-originalSizes[0] {
			t.Fatal("encoded history did not evict the oldest record at the byte boundary")
		}
	})
}

func TestLateMediaSurvivesSuccessiveSharedRestarts(t *testing.T) {
	held := make(chan struct{})
	var attempts atomic.Int32
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &sharedFixtureListener{Listener: ln, legacyFirst: true}
	}, nil, func(cfg *serviceConfig) {
		setup := cfg.setup
		cfg.setup = func(ctx context.Context, prompts object) (streamingProvider, error) {
			if attempts.Add(1) == 2 {
				close(held)
				<-ctx.Done()
				return nil, ctx.Err()
			}
			return setup(ctx, prompts)
		}
	})
	media := realPeer(t, f.ln)
	originalOp := beginOperation(media)
	f.watch(f.peers)
	startAnswer(f, media, originalOp)
	output := sendAnswer(f, media, originalOp, 32, false)

	observer, original := joinShared(t, f.ln, object{"type": "hello", "request_id": 1, "version": 3})
	expectSharedEvent(observer, "conversation_history", original, "1", "state")
	expectSharedFrame(observer, "conversation_ready", original, "1")
	observer.send(restartRequest(2, original))
	media.status(nil, false, false)
	replacement := observer.read("conversation_event")
	if reply := expectSharedFrame(observer, "conversation_restart_reply", replacement, "2"); reply["result"] != "ok" {
		t.Fatal(reply)
	}

	media.send(object{"type": "start", "request_id": 6})
	waitSignal(t, f.ctx, held)
	observer.send(restartRequest(3, replacement))
	if reply := media.read("reply"); reply["request_id"] != float64(6) || reply["result"] != "not_ready" {
		t.Fatalf("second restart did not settle pending Start: %v", reply)
	}
	media.status(nil, false, false)
	fresh := observer.read("conversation_event")
	if reply := expectSharedFrame(observer, "conversation_restart_reply", fresh, "3"); reply["result"] != "ok" {
		t.Fatal(reply)
	}

	media.send(object{"type": "playback", "operation_id": originalOp, "output_id": output, "played_samples": 32, "state": "complete"})
	heartbeat(media)
	media.send(object{"type": "start", "request_id": 7})
	currentOp := media.reply(7)["operation_id"]
	media.status(currentOp, false, false)
	expectSharedEvent(observer, "conversation_event", fresh, "4", "state")
	media.send(object{"type": "playback", "operation_id": originalOp, "output_id": output, "played_samples": 32, "state": "complete"})
	heartbeat(media)
	media.send(object{"type": "playback", "operation_id": currentOp, "output_id": output, "played_samples": 32, "state": "complete"})
	if _, err := readLine(media.r); err == nil {
		t.Fatal("a malformed report for the current operation bypassed validation")
	} else if timeout, ok := err.(net.Error); ok && timeout.Timeout() {
		t.Fatal("current-operation media validation did not close the connection")
	}
}
