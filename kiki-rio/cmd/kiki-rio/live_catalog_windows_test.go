//go:build windows

package main

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/lifecycle"
	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
)

type liveFrame = map[string]any
type livePeer struct {
	t    *testing.T
	conn net.Conn
	in   *json.Decoder
	out  *json.Encoder
}

func (p livePeer) send(frame liveFrame) {
	p.t.Helper()
	if err := p.out.Encode(frame); err != nil {
		p.t.Fatal(err)
	}
}
func (p livePeer) next() liveFrame {
	p.t.Helper()
	p.conn.SetReadDeadline(time.Now().Add(20 * time.Second))
	var m liveFrame
	if err := p.in.Decode(&m); err != nil {
		p.t.Fatal(err)
	}
	return m
}
func (p livePeer) until(kind string) liveFrame {
	p.t.Helper()
	for {
		m := p.next()
		if m["type"] == kind {
			return m
		}
		if m["type"] == "error" || m["result"] == "invalid" || m["type"] == "capability_invoke" || m["type"] == "core_relay_invoke" {
			p.t.Fatalf("unexpected frame waiting for %s: %v", kind, m["type"])
		}
	}
}
func (p livePeer) publish(m liveFrame, kind string) liveFrame {
	p.t.Helper()
	p.send(m)
	r := p.until(kind)
	if r["result"] != "ok" || r["publication_id"] == nil {
		p.t.Fatalf("publication: %v", r)
	}
	return r
}

// Run the production Rust observation reducer and its verified Core writer in a
// separate test process. The controller forwards complete frames without rewriting them.
func coreReplay(t *testing.T, ctx context.Context) (livePeer, func()) {
	t.Helper()
	binary := os.Getenv("KIKI_TEST_CORE_REPLAY_BINARY")
	if binary == "" {
		t.Fatal("select the built Core replay executable")
	}
	ln, err := net.ListenTCP("tcp4", &net.TCPAddr{IP: net.IPv4(127, 0, 0, 1)})
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	child := exec.CommandContext(ctx, binary, "--exact", "runtime::context_task::tests::replay_observed_aircraft_catalog_and_midnight_clock")
	child.Stdout = os.Stdout
	child.Stderr = os.Stderr
	child.Env = append(slices.DeleteFunc(os.Environ(), func(v string) bool {
		return strings.HasPrefix(v, "XAI_API_KEY=") || strings.HasPrefix(v, "RIO_CODEX_AUTH_PATH=")
	}), "KIKI_TEST_REPLAY_LISTENER="+ln.Addr().String())
	if err = child.Start(); err != nil {
		t.Fatal(err)
	}
	ln.SetDeadline(time.Now().Add(5 * time.Second))
	conn, err := ln.Accept()
	if err != nil {
		child.Process.Kill()
		child.Wait()
		t.Fatal(err)
	}
	driver := livePeer{t, conn, json.NewDecoder(conn), json.NewEncoder(conn)}
	finished := false
	t.Cleanup(func() {
		conn.Close()
		if !finished {
			child.Process.Kill()
			child.Wait()
		}
	})
	return driver, func() {
		driver.send(liveFrame{"type": "finish"})
		err := child.Wait()
		finished = true
		if err != nil {
			t.Fatal("Core replay failed:", err)
		}
	}
}

// Run against a previously built, ordinary Windows Rio. No service code or provider
// transport is linked into the driver. The fixture owns only its pairing profiles.
func TestLiveProductCatalog(t *testing.T) {
	adapter := os.Getenv("KIKI_TEST_LIVE_ADAPTER")
	if adapter == "" {
		t.Skip("explicit live provider qualification")
	}
	if adapter != "openai" && adapter != "grok" {
		t.Fatal("unsupported adapter")
	}
	binary := os.Getenv("KIKI_TEST_RIO_PRODUCT")
	audioDir := os.Getenv("KIKI_TEST_CATALOG_PCM")
	raw, err := os.ReadFile(binary)
	if err != nil {
		t.Fatal(err)
	}
	digest := sha256.Sum256(raw)
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Minute)
	defer cancel()
	command := func(args ...string) *exec.Cmd { return exec.CommandContext(ctx, binary, args...) }
	if command("status").Run() == nil {
		t.Fatal("managed Rio slot is occupied")
	}
	var nonce [5]byte
	if _, err := rand.Read(nonce[:]); err != nil {
		t.Fatal(err)
	}
	suffix := hex.EncodeToString(nonce[:])
	host, client := "fixture-host-"+suffix, "fixture-app-"+suffix
	t.Cleanup(func() { removeFixtureProfiles(t, []string{host, client}) })
	svc := command("-provider", adapter, "-pairing-profile", host, "-listen", "127.0.0.1:0")
	if err := svc.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { svc.Process.Kill(); svc.Wait() }()
	var status lifecycle.Status
	for limit := time.Now().Add(10 * time.Second); ; time.Sleep(40 * time.Millisecond) {
		b, e := command("status").Output()
		if e == nil && json.Unmarshal(b, &status) == nil && status.State == "ready" && status.PairingProfile == host {
			break
		}
		if time.Now().After(limit) {
			t.Fatal("fixture service did not start")
		}
	}
	admin := func(target any, args ...string) {
		b, err := command(args...).Output()
		if err != nil {
			t.Fatalf("%s failed", args[0])
		}
		if json.Unmarshal(b, target) != nil {
			t.Fatalf("invalid %s reply", args[0])
		}
	}
	var invite lifecycle.Invitation
	admin(&invite, "pair-code")
	profile, err := pairing.OpenProfile(client)
	if err != nil {
		t.Fatal(err)
	}
	if err = profile.Enroll(ctx, invite.Address, invite.Code, "Garden", "Qualification"); err != nil {
		t.Fatal(err)
	}
	var roster lifecycle.PairingList
	admin(&roster, "pair-list")
	if roster.Installations == nil || len(*roster.Installations) != 1 {
		t.Fatal("unexpected paired roster")
	}
	var grant lifecycle.PairingRevocation
	admin(&grant, "pair-core-grant", (*roster.Installations)[0].ID)
	if grant.Result != "granted" {
		t.Fatal("missing fixture Core grant")
	}
	conn, err := profile.ConnectSharedConversation(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	p := livePeer{t, conn, json.NewDecoder(conn), json.NewEncoder(conn)}
	p.send(liveFrame{"type": "hello", "version": 3, "request_id": 1, "optional_features": []string{"scoped-relay/1", "device-capabilities/2", "activity-selection/2", "voice-handoff/1"}})
	features, _ := p.until("hello_reply")["optional_features"].([]any)
	if !slices.Contains(features, "scoped-relay/1") || !slices.Contains(features, "device-capabilities/2") {
		t.Fatal(features)
	}
	conversation := p.until("conversation_ready")["conversation_id"]
	p.until("activity_state")
	t.Logf("adapter=%s sha256=%x pid=%d instance=%s installation=%s connection=%s conversation=%s", adapter, digest, svc.Process.Pid, status.Instance, grant.ID, conn.LocalAddr(), conversation)
	descriptor := func(id, description string, props liveFrame, required []string) liveFrame {
		return liveFrame{"id": id, "readOnly": true, "tool": liveFrame{"type": "function", "name": id, "description": description, "parameters": liveFrame{"type": "object", "properties": props, "required": required, "additionalProperties": false}}}
	}
	city, detail := "city_"+suffix, "detail_"+suffix
	deviceID, coreID := "garden_"+suffix, "query_mission_time"
	device := func(id string, req int) liveFrame {
		return p.publish(liveFrame{"type": "capability_publish_v2", "request_id": req, "context": liveFrame{"device": "Garden"}, "capabilities": []any{descriptor(id, "Read the garden sensor temperature. Supply the city exactly as spoken. Set detail only when explicitly requested.", liveFrame{city: liveFrame{"type": "string"}, detail: liveFrame{"type": "boolean"}}, []string{city})}}, "capability_publish_reply")
	}
	rust, finishReplay := coreReplay(t, ctx)
	rust.send(liveFrame{"qualification": "catalog", "conversation_id": conversation})
	var priorPacket liveFrame
	core := func(aircraft string, seat bool) liveFrame {
		rust.send(liveFrame{"type": "observe", "aircraft": aircraft, "new_seat": seat})
		packet := rust.until("core_relay_publish_v2")
		if packet["context"].(liveFrame)["aircraft"] != aircraft {
			t.Fatal("observation not reflected in publication", packet["context"])
		}
		if seat && (!reflect.DeepEqual(packet["capabilities"], priorPacket["capabilities"]) || !reflect.DeepEqual(packet["context"], priorPacket["context"]) || reflect.DeepEqual(packet["context_scope_id"], priorPacket["context_scope_id"])) {
			t.Fatal("seat transition not reflected in binding")
		}
		priorPacket = packet
		r := p.publish(packet, "core_relay_publish_reply")
		rust.send(r)
		return r
	}
	d := device(deviceID, 2)
	c := core("A"+suffix, false)
	// Reject both retired publication envelopes while preserving both live registrations.
	for i, kind := range []string{"capability_publish", "core_relay_publish"} {
		old := liveFrame{"type": kind, "request_id": 200 + i, "capabilities": []any{}}
		if i == 1 {
			old["core_instance_id"] = priorPacket["source_instance_id"]
			old["mission_state"] = liveFrame{"status": "no_mission"}
			old["previous_publication_id"] = c["publication_id"]
		}
		p.send(old)
		r := p.until(kind + "_reply")
		if r["result"] != "invalid" || r["request_id"] != float64(200+i) {
			t.Fatal(r)
		}
	}
	p.send(liveFrame{"type": "media_ready", "request_id": 4, "ready": true})
	p.until("reply")
	p.send(liveFrame{"type": "start", "request_id": 5, "prompt_sets": liveFrame{"general": liveFrame{"user_profile": "", "ai_persona": "For requested sensor readings call the published sensor function with the supplied inputs before answering."}, "dcs": liveFrame{"user_profile": "", "ai_persona": "Use the published mission time function when asked for the mission time."}}})
	r := p.until("reply")
	op := r["operation_id"]
	if op == nil {
		t.Fatalf("provider Start: %v", r)
	}
	execCount := 0
	coreExecutions := 0
	var heldReplacement liveFrame
	turn := func(n int, pcmName, kind, id string, publication liveFrame, args liveFrame) {
		t.Helper()
		pcm, err := os.ReadFile(filepath.Join(audioDir, pcmName+".pcm"))
		if err != nil {
			t.Fatal(err)
		}
		req := 10 * n
		p.send(liveFrame{"type": "utterance_start", "request_id": req, "operation_id": op, "utterance_id": n, "interruption": liveFrame{"kind": "none"}})
		if r := p.until("reply"); r["result"] != "ok" {
			t.Fatal(r)
		}
		audioStart := time.Now()
		for off := 0; off < len(pcm); off += 960 {
			time.Sleep(time.Until(audioStart.Add(time.Duration(off/2) * time.Second / 24000)))
			end := min(off+960, len(pcm))
			p.send(liveFrame{"type": "input_audio", "operation_id": op, "utterance_id": n, "start_sample": off / 2, "pcm_base64": base64.StdEncoding.EncodeToString(pcm[off:end])})
		}
		p.send(liveFrame{"type": "utterance_end", "request_id": req + 1, "operation_id": op, "utterance_id": n, "final_samples": len(pcm) / 2})
		called := false
		played := false
		answered := false
		for {
			f := p.next()
			switch f["type"] {
			case "conversation_event":
				event, _ := f["event"].(liveFrame)
				if called && event["type"] == "transcript" && event["speaker"] == "rio" && event["final"] == true {
					spoken, _ := event["text"].(string)
					spoken = strings.ReplaceAll(strings.ToLower(spoken), "-", " ")
					if kind == "capability" {
						answered = strings.Contains(spoken, "23") || strings.Contains(spoken, "twenty three")
					} else {
						answered = strings.Contains(spoken, "00:00:01") ||
							strings.Contains(spoken, "zero zero zero zero zero one") ||
							strings.Contains(spoken, "one second past midnight") ||
							strings.Contains(spoken, "one second after midnight")
					}
					t.Logf("turn=%d final answer=%q", n, spoken)
				}
			case "capability_invoke", "core_relay_invoke":
				if called || f["type"] != kind+"_invoke" || f["capability_id"] != id || f["provider_id"] != publication["provider_id"] || f["publication_id"] != publication["publication_id"] || f["conversation_id"] != conversation || !reflect.DeepEqual(f["arguments"], args) {
					t.Fatalf("turn %d unexpected call: %v", n, f)
				}
				called = true
				if kind == "core_relay" {
					if n == 4 {
						heldReplacement = core("A"+suffix, false)
					}
					rust.send(f)
					observed := rust.next()
					reply := observed["result_frame"].(liveFrame)
					if n == 4 {
						if reply["result"] != "rejected" || observed["executions"] != float64(coreExecutions) {
							t.Fatal("queued old call executed", observed)
						}
						p.send(reply)
						t.Logf("retired call=%v executor count=%d", f["call_id"], coreExecutions)
						return
					}
					if reply["result"] != "executed" || reply["output"].(liveFrame)["display"] != "00:00:01" || observed["executions"] != float64(coreExecutions+1) {
						t.Fatal(observed)
					}
					coreExecutions++
					p.send(reply)
				} else {
					p.send(liveFrame{"type": kind + "_result", "conversation_id": conversation, "call_id": f["call_id"], "provider_id": f["provider_id"], "publication_id": f["publication_id"], "result": "executed", "output": liveFrame{"temperature": 23}})
				}
				execCount++
				t.Logf("turn=%d tool=%s publication=%v call=%v args=%v executions=%d", n, id, f["publication_id"], f["call_id"], args, execCount)
			case "output_done":
				p.send(liveFrame{"type": "playback", "operation_id": op, "output_id": f["output_id"], "played_samples": f["final_samples"], "state": "complete"})
				played = called
			case "input_aborted":
				t.Fatalf("audio input aborted: %v", f["reason"])
			case "status":
				if f["operation_id"] == nil {
					t.Fatalf("turn %d retired: %v", n, f["reason"])
				}
				if played && f["output_active"] == false && answered {
					return
				}
			}
		}
	}
	turn(1, "full", "capability", deviceID, d, liveFrame{city: "Paris", detail: true})
	c = core("B"+suffix, false)
	turn(2, "short", "capability", deviceID, d, liveFrame{city: "Paris"})
	d = device(deviceID+"_new", 52)
	p.send(liveFrame{"type": "activity_request", "request_id": 53, "conversation_id": conversation, "activity": "dcs", "op": "start", "activity_revision": "0"})
	if r := p.until("activity_reply"); r["result"] != "ok" {
		t.Fatal(r)
	}
	turn(3, "core", "core_relay", coreID, c, liveFrame{})
	turn(4, "core", "core_relay", coreID, c, liveFrame{})
	next := core("A"+suffix, true)
	if heldReplacement["publication_id"] == next["publication_id"] {
		t.Fatal("identical descriptor did not replace binding")
	}
	finishReplay()
	p.send(liveFrame{"type": "end", "request_id": 56, "operation_id": op})
	p.until("reply")
	t.Logf("final device=%v core=%v exec=%d", d["publication_id"], next["publication_id"], execCount)
	var final lifecycle.Status
	admin(&final, "status")
	if final.Instance != status.Instance {
		t.Fatal("Rio instance changed")
	}
}
