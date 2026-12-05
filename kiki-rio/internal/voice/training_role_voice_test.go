package voice

import (
	"bufio"
	"bytes"
	"context"
	"encoding/binary"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"sync"
	"testing"
	"time"
)

func roleWAV(pcm []byte) []byte {
	b := new(bytes.Buffer)
	b.WriteString("RIFF")
	binary.Write(b, binary.LittleEndian, uint32(36+len(pcm)))
	b.WriteString("WAVEfmt ")
	for _, v := range []any{uint32(16), uint16(1), uint16(1), uint32(24000), uint32(48000), uint16(2), uint16(16)} {
		binary.Write(b, binary.LittleEndian, v)
	}
	b.WriteString("data")
	binary.Write(b, binary.LittleEndian, uint32(len(pcm)))
	b.Write(pcm)
	return b.Bytes()
}

func TestTrainingRoleFactoryPlatformAndConfiguration(t *testing.T) {
	lookup := func(key string) string {
		return map[string]string{"RIO_ROLE_VOICE_URL": "http://localhost:21003", "RIO_ROLE_VOICE_MODEL": "custom-model", "RIO_ROLE_VOICE": "custom-voice"}[key]
	}
	if v, err := openMLXRoleVoice(context.Background(), "windows", "amd64", lookup); err == nil {
		v.Close()
		t.Fatal("unsupported platform accepted")
	}
	v, err := openMLXRoleVoice(context.Background(), "darwin", "arm64", lookup)
	if err != nil {
		t.Fatal(err)
	}
	defer v.Close()
	mlx := v.(*mlxRoleVoice)
	if mlx.endpoint != "http://localhost:21003/v1/audio/speech" || mlx.model != "custom-model" || mlx.voice != "custom-voice" {
		t.Fatalf("configuration not preserved: %+v", mlx)
	}
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if v, err := openMLXRoleVoice(ctx, "darwin", "arm64", lookup); err == nil {
		v.Close()
		t.Fatal("canceled setup accepted")
	}
}

func TestTrainingRoleMLXRejectsRedirectAndClosesInFlight(t *testing.T) {
	started := make(chan struct{})
	release := make(chan struct{})
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("X-Redirect") != "" {
			t.Error("unexpected redirect")
		}
		close(started)
		<-release
	}))
	v, err := newMLXRoleVoice(server.URL, "m", "v")
	if err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() { _, err := v.Synthesize(context.Background(), "hello", false); done <- err }()
	<-started
	v.Close()
	v.Close()
	select {
	case err := <-done:
		if err == nil {
			t.Error("close accepted in-flight response")
		}
	case <-time.After(time.Second):
		t.Error("close did not cancel request")
	}
	close(release)
	server.Close()
	redirect := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, "http://127.0.0.1:1", http.StatusTemporaryRedirect)
	}))
	defer redirect.Close()
	v, err = newMLXRoleVoice(redirect.URL, "m", "v")
	if err != nil {
		t.Fatal(err)
	}
	defer v.Close()
	if _, err = v.Synthesize(context.Background(), "hello", false); err == nil {
		t.Fatal("accepted redirect")
	}
}

func TestTrainingRoleMLXCompleteWAV(t *testing.T) {
	pcm := []byte{1, 0, 2, 0}
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/v1/audio/speech" || r.Method != http.MethodPost {
			t.Errorf("unexpected request %s %s", r.Method, r.URL.Path)
		}
		var body map[string]any
		if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
			t.Error(err)
		}
		if body["input"] != "Tower, ready" || body["speed"] != 0.8 || body["model"] != "model" || body["voice"] != "voice" || body["response_format"] != "wav" || body["stream"] != false {
			t.Errorf("unexpected body: %v", body)
		}
		w.Write(roleWAV(pcm))
	}))
	defer server.Close()
	v, err := newMLXRoleVoice(server.URL, "model", "voice")
	if err != nil {
		t.Fatal(err)
	}
	defer v.Close()
	got, err := v.Synthesize(context.Background(), "Tower, ready", true)
	if err != nil || !bytes.Equal(got, pcm) {
		t.Fatalf("got %v, %v", got, err)
	}
}

func TestTrainingRoleMLXRejectsUnsafeEndpoints(t *testing.T) {
	for _, endpoint := range []string{"https://127.0.0.1", "http://example.com", "http://u:p@localhost", "http://localhost/?q=x", "http://localhost/#x", "http://localhost/#", "http://localhost:99999"} {
		if v, err := newMLXRoleVoice(endpoint, "m", "v"); err == nil {
			v.Close()
			t.Errorf("accepted %q", endpoint)
		}
	}
}

func TestTrainingRoleMLXRejectsInvalidWAV(t *testing.T) {
	good := roleWAV([]byte{1, 0, 2, 0})
	odd := roleWAV([]byte{1, 0, 2})
	odd = append(odd, 0) // RIFF padding keeps the odd PCM length as the sole defect.
	binary.LittleEndian.PutUint32(odd[4:8], uint32(len(odd)-8))
	badRate := bytes.Clone(good)
	binary.LittleEndian.PutUint32(badRate[24:28], 16000)
	binary.LittleEndian.PutUint32(badRate[28:32], 32000)
	silent := roleWAV([]byte{0, 0, 0, 0})
	for _, wav := range [][]byte{nil, odd, badRate, good[:len(good)-1], silent} {
		if _, err := decodeTrainingRoleWAV(wav); err == nil {
			t.Errorf("accepted invalid WAV %v", wav)
		}
	}
	if pcm, err := decodeTrainingRoleWAV(good); err != nil || !bytes.Equal(pcm, []byte{1, 0, 2, 0}) {
		t.Fatalf("valid WAV: %v %v", pcm, err)
	}
}
func TestTrainingModeUnavailableReportsSafeStatus(t *testing.T) {
	f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		cfg.mode = "training"
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) { return nil, errTrainingVoice }
	})
	conn, err := net.DialTimeout("tcp", f.ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	conn.SetDeadline(time.Now().Add(4 * time.Second))
	p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
	p.send(object{"type": "hello", "request_id": 1, "version": 3})
	if m := p.read("hello_reply"); m["mode"] != "training" {
		t.Fatal(m)
	}
	if m := p.read("status"); m["mode"] != "training" || m["core"] != "not_applicable" {
		t.Fatal(m)
	}
	p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	p.reply(2)
	p.read("status")
	p.send(object{"type": "start", "request_id": 3})
	if m := p.read("reply"); m["result"] != "not_ready" || m["reason"] != "training_voice_unavailable" {
		t.Fatal(m)
	}
	if m := p.read("status"); m["mode"] != "training" || m["provider"] != "unavailable" {
		t.Fatal(m)
	}
}

type closingTrainingRole struct{ closed chan struct{} }

func (r *closingTrainingRole) Synthesize(context.Context, string, bool) ([]byte, error) {
	return []byte{1, 2}, nil
}
func (r *closingTrainingRole) Close() { close(r.closed) }

func TestTrainingDetachDisposesLateSetup(t *testing.T) {
	started, release := make(chan struct{}), make(chan struct{})
	role := &closingTrainingRole{closed: make(chan struct{})}
	f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		cfg.mode = "training"
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) { close(started); <-release; return role, nil }
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	<-started
	p.c.Close()
	next := replacementPeer(t, f.ln, f.ctx)
	next.read("status")
	heartbeat(next)
	close(release)
	select {
	case <-role.closed:
	case <-f.ctx.Done():
		t.Fatal("late role was not closed")
	}
}
func TestTrainingRoleUsesTCPWriterAndExactDrain(t *testing.T) {
	cues := make(chan roleCue)
	drained := make(chan *deliveryState, 1)
	role := &closingTrainingRole{closed: make(chan struct{})}
	f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		cfg.mode = "training"
		cfg.roleCues = cues
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) { return role, nil }
		cfg.roleDrained = func(d *deliveryState) { drained <- d }
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	cues <- roleCue{operationID: op.(string), phrase: "Tower, ready"}
	p.status(op, false, true)
	frame := p.read("output_audio")
	if frame["pcm_base64"] != "AQI=" || frame["start_sample"] != float64(0) {
		t.Fatal(frame)
	}
	transcript := p.read("transcript")
	if transcript["role"] != "tower" || transcript["speaker"] != "rio" || transcript["text"] != "Tower, ready" {
		t.Fatal(transcript)
	}
	done := p.read("output_done")
	if done["final_samples"] != float64(1) || done["output_id"] != frame["output_id"] {
		t.Fatal(done)
	}
	p.send(object{"type": "playback", "operation_id": op, "output_id": frame["output_id"], "played_samples": 1, "state": "complete"})
	p.status(op, false, false)
	select {
	case d := <-drained:
		if !d.role {
			t.Fatal("not role output")
		}
	case <-f.ctx.Done():
		t.Fatal("no drain")
	}
	f.noCreate()
	p.send(object{"type": "end", "request_id": 4, "operation_id": op})
	p.reply(4)
	p.status(nil, false, false)
	select {
	case <-role.closed:
	case <-f.ctx.Done():
		t.Fatal("role not closed")
	}
}
func TestTrainingRoleInterruptionDoesNotEditCloudHistory(t *testing.T) {
	cues := make(chan roleCue)
	role := &closingTrainingRole{closed: make(chan struct{})}
	f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		cfg.mode = "training"
		cfg.roleCues = cues
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) { return role, nil }
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	cues <- roleCue{operationID: op.(string), phrase: "Tower, ready"}
	p.status(op, false, true)
	frame := p.read("output_audio")
	p.read("transcript")
	p.read("output_done")
	stopAndStart(p, op, 4, 1, estimatedStop(frame["output_id"], 1))
	p.status(op, false, false)
	p.reply(4)
	p.status(op, true, false)
	f.noCreate()
}

type delayedTrainingRole struct {
	entered chan int
	release chan struct{}
	calls   int
	fail    bool
	closed  chan struct{}
}

func (r *delayedTrainingRole) Synthesize(_ context.Context, _ string, _ bool) ([]byte, error) {
	r.calls++
	call := r.calls
	r.entered <- call
	if call == 1 {
		<-r.release
		if r.fail {
			return nil, errTrainingVoice
		}
		return []byte{9, 9}, nil
	}
	return []byte{1, 2}, nil
}
func (r *delayedTrainingRole) Close() { close(r.closed) }

func TestTrainingLateRoleResultCannotAffectSuccessor(t *testing.T) {
	for _, fail := range []bool{false, true} {
		t.Run(fmt.Sprint(fail), func(t *testing.T) {
			cues := make(chan roleCue)
			role := &delayedTrainingRole{entered: make(chan int, 2), release: make(chan struct{}), fail: fail, closed: make(chan struct{})}
			f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
				cfg.mode = "training"
				cfg.roleCues = cues
				cfg.openRole = func(context.Context) (trainingRoleVoice, error) { return role, nil }
			})
			p := realPeer(t, f.ln)
			readyPeer(p, nil)
			p.send(object{"type": "start", "request_id": 3})
			f.watch(f.peers)
			op := p.reply(3)["operation_id"]
			p.status(op, false, false)
			cues <- roleCue{operationID: op.(string), phrase: "first"}
			<-role.entered
			p.send(object{"type": "media_ready", "request_id": 4, "ready": false})
			p.reply(4)
			p.status(op, false, false)
			p.send(object{"type": "media_ready", "request_id": 5, "ready": true})
			p.reply(5)
			p.status(op, false, false)
			cues <- roleCue{operationID: op.(string), phrase: "stale"}
			heartbeat(p)
			cues <- roleCue{operationID: op.(string), epoch: 1, phrase: "second"}
			heartbeat(p)
			select {
			case <-role.entered:
				t.Fatal("overlapping synthesis")
			default:
			}
			close(role.release)
			<-role.entered
			p.status(op, false, true)
			frame := p.read("output_audio")
			if frame["pcm_base64"] != "AQI=" {
				t.Fatal(frame)
			}
			if transcript := p.read("transcript"); transcript["text"] != "second" {
				t.Fatal(transcript)
			}
			p.read("output_done")
			heartbeat(p)
		})
	}
}
func TestTrainingDrainWaitsForWriterFinal(t *testing.T) {
	entered, release := make(chan struct{}), make(chan struct{})
	free := sync.OnceFunc(func() { close(release) })
	defer free()
	cues := make(chan roleCue)
	drained := make(chan *deliveryState, 1)
	processed := make(chan struct{}, 1)
	role := &closingTrainingRole{closed: make(chan struct{})}
	f := newTrainingRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &firstWriteListener{Listener: ln, entered: entered, release: release, match: func(b []byte) bool { return bytes.Contains(b, []byte(`"type":"output_done"`)) }}
	}, nil, func(cfg *serviceConfig) {
		cfg.mode = "training"
		cfg.afterVoiceCommand = func(c command) {
			if c.kind == "playback" {
				processed <- struct{}{}
			}
		}
		cfg.roleCues = cues
		cfg.roleDrained = func(d *deliveryState) { drained <- d }
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) { return role, nil }
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	cues <- roleCue{operationID: op.(string), phrase: "Tower, ready"}
	p.status(op, false, true)
	frame := p.read("output_audio")
	p.read("transcript")
	<-entered
	p.send(object{"type": "playback", "operation_id": op, "output_id": frame["output_id"], "state": "complete", "played_samples": 1})
	<-processed
	select {
	case <-drained:
		t.Fatal("drained before writer final")
	default:
	}
	free()
	p.read("output_done")
	p.status(op, false, false)
	select {
	case <-drained:
	case <-f.ctx.Done():
		t.Fatal("missing drain")
	}
	select {
	case <-drained:
		t.Fatal("duplicate drain")
	default:
	}
}
func TestTrainingPTTBeforeRoleOutputCancelsAndFences(t *testing.T) {
	for _, fail := range []bool{false, true} {
		t.Run(fmt.Sprint(fail), func(t *testing.T) {
			cues := make(chan roleCue)
			role := &delayedTrainingRole{entered: make(chan int, 2), release: make(chan struct{}), fail: fail, closed: make(chan struct{})}
			f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
				cfg.mode = "training"
				cfg.roleCues = cues
				cfg.openRole = func(context.Context) (trainingRoleVoice, error) { return role, nil }
			})
			p := realPeer(t, f.ln)
			readyPeer(p, nil)
			p.send(object{"type": "start", "request_id": 3})
			f.watch(f.peers)
			op := p.reply(3)["operation_id"]
			p.status(op, false, false)
			cues <- roleCue{operationID: op.(string), phrase: "first"}
			<-role.entered
			p.send(object{"type": "utterance_start", "request_id": 4, "operation_id": op, "utterance_id": 1, "interruption": object{"kind": "none"}})
			p.reply(4)
			p.status(op, true, false)
			close(role.release)
			heartbeat(p)
			f.noCreate()
		})
	}
}
func TestTrainingRoleSetupDeadlineAttribution(t *testing.T) {
	f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		cfg.mode = "training"
		cfg.setupTimeout = 30 * time.Millisecond
		cfg.openRole = func(ctx context.Context) (trainingRoleVoice, error) { <-ctx.Done(); return nil, ctx.Err() }
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	if m := p.read("reply"); m["reason"] != "training_voice_unavailable" || m["result"] != "not_ready" {
		t.Fatal(m)
	}
	if m := p.read("status"); m["reason"] != "training_voice_unavailable" {
		t.Fatal(m)
	}
}
func TestTrainingRoleDrainDeadline(t *testing.T) {
	for _, late := range []bool{false, true} {
		t.Run(fmt.Sprint(late), func(t *testing.T) {
			clock := newInterruptionClock()
			cues := make(chan roleCue)
			drained := make(chan *deliveryState, 1)
			writerFinal := make(chan struct{}, 1)
			role := &closingTrainingRole{closed: make(chan struct{})}
			f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
				cfg.mode = "training"
				cfg.roleCues = cues
				cfg.openRole = func(context.Context) (trainingRoleVoice, error) { return role, nil }
				cfg.roleNow = clock.now
				cfg.roleTimer = func(time.Duration) (<-chan time.Time, func()) { return clock.tick, func() {} }
				cfg.roleDrained = func(d *deliveryState) { drained <- d }
				cfg.afterWriterFinal = func(*deliveryState) { writerFinal <- struct{}{} }
			})
			p := realPeer(t, f.ln)
			readyPeer(p, nil)
			p.send(object{"type": "start", "request_id": 3})
			f.watch(f.peers)
			op := p.reply(3)["operation_id"]
			p.status(op, false, false)
			cues <- roleCue{operationID: op.(string), phrase: "Tower"}
			p.status(op, false, true)
			frame := p.read("output_audio")
			p.read("transcript")
			p.read("output_done")
			// The socket write precedes owner-side finalization. Process that
			// event at the original time before testing a late drain or tick.
			select {
			case <-writerFinal:
			case <-f.ctx.Done():
				t.Fatal("writer finalization was not observed")
			}
			heartbeat(p)
			clock.nanos.Add(int64(60 * time.Second))
			if late {
				p.send(object{"type": "playback", "operation_id": op, "output_id": frame["output_id"], "played_samples": 1, "state": "complete"})
			} else {
				clock.tick <- clock.now()
			}
			if m := p.read("status"); m["reason"] != "training_voice_unavailable" || m["operation_id"] != nil {
				t.Fatal(m)
			}
			select {
			case <-drained:
				t.Fatal("late drain accepted")
			default:
			}
		})
	}
}

type largeTrainingRole struct{ closed chan struct{} }

func (r *largeTrainingRole) Synthesize(context.Context, string, bool) ([]byte, error) {
	return make([]byte, maxFrame*6), nil
}
func (r *largeTrainingRole) Close() { close(r.closed) }
func TestTrainingInterruptionFencesLaterPCM(t *testing.T) {
	entered, release, processed := make(chan struct{}), make(chan struct{}), make(chan struct{}, 1)
	free := sync.OnceFunc(func() { close(release) })
	defer free()
	cues := make(chan roleCue)
	role := &largeTrainingRole{closed: make(chan struct{})}
	writes := make(chan providerActionID, 8)
	count := 0
	f := newTrainingRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &firstWriteListener{Listener: ln, entered: entered, release: release, match: func(b []byte) bool {
			if bytes.Contains(b, []byte(`"type":"output_audio"`)) {
				count++
				return count == 2
			}
			return false
		}}
	}, nil, func(cfg *serviceConfig) {
		cfg.mode = "training"
		cfg.roleCues = cues
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) { return role, nil }
		cfg.afterVoiceCommand = func(c command) {
			if c.kind == "utterance_start" {
				processed <- struct{}{}
			}
		}
		cfg.beforeProviderWrite = func(_ context.Context, id providerActionID) bool { writes <- id; return true }
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	cues <- roleCue{operationID: op.(string), phrase: "Tower"}
	p.status(op, false, true)
	first := p.read("output_audio")
	<-entered
	stopAndStart(p, op, 4, 1, estimatedStop(first["output_id"], maxFrame))
	<-processed
	free()
	second := p.read("output_audio")
	if second["start_sample"] != float64(maxFrame) {
		t.Fatal(second)
	}
	p.status(op, false, false)
	p.reply(4)
	p.status(op, true, false)
	f.wsBarrier()
	select {
	case action := <-writes:
		t.Fatalf("unexpected provider action %v", action)
	default:
	}
	heartbeat(p)
}
func TestTrainingSetupIgnoresClientPrompts(t *testing.T) {
	seen := make(chan object, 1)
	role := &closingTrainingRole{closed: make(chan struct{})}
	f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		cfg.mode = "training"
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) { return role, nil }
		setup := cfg.setup
		cfg.setup = func(ctx context.Context, p object) (streamingProvider, error) { seen <- p; return setup(ctx, p) }
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3, "prompts": object{"user_profile": "synthetic"}})
	f.watch(f.peers)
	if prompts := <-seen; prompts != nil {
		t.Fatalf("client prompts reached Training setup: %v", prompts)
	}
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
}
func TestTrainingInvalidStopKeepsDeadline(t *testing.T) {
	clock := newInterruptionClock()
	cues := make(chan roleCue)
	role := &closingTrainingRole{closed: make(chan struct{})}
	f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		cfg.mode = "training"
		cfg.roleCues = cues
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) { return role, nil }
		cfg.roleNow = clock.now
		cfg.roleTimer = func(time.Duration) (<-chan time.Time, func()) { return clock.tick, func() {} }
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	cues <- roleCue{operationID: op.(string), phrase: "Tower"}
	p.status(op, false, true)
	frame := p.read("output_audio")
	p.read("transcript")
	p.read("output_done")
	stopAndStart(p, op, 4, 1, estimatedStop(frame["output_id"], 2))
	if m := p.read("reply"); m["result"] != "invalid" {
		t.Fatal(m)
	}
	clock.nanos.Add(int64(60 * time.Second))
	clock.tick <- clock.now()
	if m := p.read("status"); m["reason"] != "training_voice_unavailable" {
		t.Fatal(m)
	}
}
func TestTrainingLateStopCannotAdmitInput(t *testing.T) {
	clock := newInterruptionClock()
	finalWritten := make(chan struct{}, 1)
	cues := make(chan roleCue)
	role := &closingTrainingRole{closed: make(chan struct{})}
	f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		cfg.mode = "training"
		cfg.afterWriterFinal = func(*deliveryState) { finalWritten <- struct{}{} }
		cfg.roleCues = cues
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) { return role, nil }
		cfg.roleNow = clock.now
		cfg.roleTimer = func(time.Duration) (<-chan time.Time, func()) { return clock.tick, func() {} }
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	cues <- roleCue{operationID: op.(string), phrase: "Tower"}
	p.status(op, false, true)
	frame := p.read("output_audio")
	p.read("transcript")
	p.read("output_done")
	<-finalWritten
	clock.nanos.Add(int64(60 * time.Second))
	stopAndStart(p, op, 4, 1, estimatedStop(frame["output_id"], 1))
	if m := p.read("status"); m["reason"] != "training_voice_unavailable" {
		t.Fatal(m)
	}
	if m := p.read("reply"); m["result"] != "not_ready" {
		t.Fatal(m)
	}
}
func TestTrainingNoneStopsUnpublishedRole(t *testing.T) {
	entered, release := make(chan struct{}), make(chan struct{})
	processed := make(chan struct{}, 1)
	free := sync.OnceFunc(func() { close(release) })
	defer free()
	cues := make(chan roleCue)
	role := &closingTrainingRole{closed: make(chan struct{})}
	f := newTrainingRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &firstWriteListener{Listener: ln, entered: entered, release: release, match: func(b []byte) bool { return bytes.Contains(b, []byte(`"reason":"output_active"`)) }}
	}, nil, func(cfg *serviceConfig) {
		cfg.mode = "training"
		cfg.afterVoiceCommand = func(c command) {
			if c.kind == "utterance_start" {
				processed <- struct{}{}
			}
		}
		cfg.roleCues = cues
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) { return role, nil }
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	cues <- roleCue{operationID: op.(string), phrase: "Tower"}
	<-entered
	p.send(object{"type": "utterance_start", "request_id": 4, "operation_id": op, "utterance_id": 1, "interruption": object{"kind": "none"}})
	<-processed
	free()
	p.status(op, false, true)
	p.reply(4)
	p.status(op, true, false)
	heartbeat(p)
	p.send(object{"type": "input_abort", "request_id": 5, "operation_id": op, "utterance_id": 1})
	p.reply(5)
	p.status(op, false, false)
	heartbeat(p)
	f.noCreate()
}
func TestTrainingDrainRejectsUnclaimedSamples(t *testing.T) {
	entered, release := make(chan struct{}), make(chan struct{})
	processed := make(chan struct{}, 1)
	free := sync.OnceFunc(func() { close(release) })
	defer free()
	cues := make(chan roleCue)
	drained := make(chan *deliveryState, 1)
	role := &largeTrainingRole{closed: make(chan struct{})}
	count := 0
	f := newTrainingRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &firstWriteListener{Listener: ln, entered: entered, release: release, match: func(b []byte) bool {
			if bytes.Contains(b, []byte(`"type":"output_audio"`)) {
				count++
				return count == 2
			}
			return false
		}}
	}, nil, func(cfg *serviceConfig) {
		cfg.mode = "training"
		cfg.afterVoiceCommand = func(c command) {
			if c.kind == "playback" {
				processed <- struct{}{}
			}
		}
		cfg.roleCues = cues
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) { return role, nil }
		cfg.roleDrained = func(d *deliveryState) { drained <- d }
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	cues <- roleCue{operationID: op.(string), phrase: "Tower"}
	p.status(op, false, true)
	frame := p.read("output_audio")
	<-entered
	p.send(object{"type": "playback", "operation_id": op, "output_id": frame["output_id"], "played_samples": maxFrame * 3, "state": "complete"})
	<-processed
	free()
	select {
	case <-drained:
		t.Fatal("unclaimed samples drained")
	case <-role.closed:
	case <-f.ctx.Done():
		t.Fatal("invalid drain was not rejected")
	}
}
func TestTrainingNoneCannotStopPublishedRole(t *testing.T) {
	cues := make(chan roleCue)
	role := &closingTrainingRole{closed: make(chan struct{})}
	f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		cfg.roleCues = cues
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) { return role, nil }
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	cues <- roleCue{operationID: op.(string), phrase: "Tower"}
	p.status(op, false, true)
	frame := p.read("output_audio")
	p.read("transcript")
	p.read("output_done")
	p.send(object{"type": "utterance_start", "request_id": 4, "operation_id": op, "utterance_id": 1, "interruption": object{"kind": "none"}})
	if m := p.read("reply"); m["result"] != "busy" {
		t.Fatal(m)
	}
	p.send(object{"type": "playback", "operation_id": op, "output_id": frame["output_id"], "played_samples": 1, "state": "complete"})
	p.status(op, false, false)
}
func TestTrainingNoneRetiresClaimedFirstFrame(t *testing.T) {
	entered, release := make(chan struct{}), make(chan struct{})
	processed := make(chan struct{}, 1)
	free := sync.OnceFunc(func() { close(release) })
	defer free()
	cues := make(chan roleCue)
	role := &largeTrainingRole{closed: make(chan struct{})}
	f := newTrainingRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &firstWriteListener{Listener: ln, entered: entered, release: release, match: func(b []byte) bool { return bytes.Contains(b, []byte(`"type":"output_audio"`)) }}
	}, nil, func(cfg *serviceConfig) {
		cfg.roleCues = cues
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) { return role, nil }
		cfg.afterVoiceCommand = func(c command) {
			if c.kind == "utterance_start" {
				processed <- struct{}{}
			}
		}
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	cues <- roleCue{operationID: op.(string), phrase: "Tower"}
	p.status(op, false, true)
	<-entered
	p.send(object{"type": "utterance_start", "request_id": 4, "operation_id": op, "utterance_id": 1, "interruption": object{"kind": "none"}})
	<-processed
	free()
	frame := p.read("output_audio")
	if frame["start_sample"] != float64(0) {
		t.Fatal(frame)
	}
	if abort := p.read("output_abort"); abort["output_id"] != frame["output_id"] || abort["operation_id"] != op || abort["reason"] != "interrupted" {
		t.Fatal(abort)
	}
	p.reply(4)
	p.status(op, true, false)
	heartbeat(p)
	p.send(object{"type": "input_abort", "request_id": 5, "operation_id": op, "utterance_id": 1})
	p.reply(5)
	p.status(op, false, false)
	heartbeat(p)
	f.noCreate()
}

type reproClaimedPCMListener struct {
	net.Listener
	claimed, send, written, settle chan struct{}
}

func (l *reproClaimedPCMListener) Accept() (net.Conn, error) {
	conn, err := l.Listener.Accept()
	if err != nil {
		return nil, err
	}
	return &reproClaimedPCMConn{Conn: conn, gate: l}, nil
}

type reproClaimedPCMConn struct {
	net.Conn
	gate  *reproClaimedPCMListener
	gated bool
}

func (c *reproClaimedPCMConn) Write(b []byte) (int, error) {
	if c.gated || !bytes.Contains(b, []byte(`"type":"output_audio"`)) {
		return c.Conn.Write(b)
	}
	c.gated = true
	close(c.gate.claimed)
	<-c.gate.send
	n, err := c.Conn.Write(b)
	close(c.gate.written)
	<-c.gate.settle
	return n, err
}

func TestTrainingRetiredClaimedPlaybackReport(t *testing.T) {
	for _, mode := range []string{"no_report_control", "matching_playing", "matching_complete", "unknown_id_control"} {
		t.Run(mode, func(t *testing.T) {
			claimed := make(chan struct{})
			send := make(chan struct{})
			written := make(chan struct{})
			settle := make(chan struct{})
			allowSend := sync.OnceFunc(func() { close(send) })
			allowSettle := sync.OnceFunc(func() { close(settle) })
			defer allowSettle()
			defer allowSend()

			pttHandled := make(chan struct{}, 1)
			playbackHandled := make(chan command, 1)
			cues := make(chan roleCue)
			role := &largeTrainingRole{closed: make(chan struct{})}
			f := newTrainingRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
				return &reproClaimedPCMListener{Listener: ln, claimed: claimed, send: send, written: written, settle: settle}
			}, nil, func(cfg *serviceConfig) {
				cfg.roleCues = cues
				cfg.openRole = func(_ context.Context) (trainingRoleVoice, error) { return role, nil }
				cfg.afterVoiceCommand = func(cmd command) {
					if cmd.kind == "utterance_start" && cmd.num("request_id") == 4 {
						pttHandled <- struct{}{}
					}
					if cmd.kind == "playback" {
						playbackHandled <- cmd
					}
				}
			})
			await := func(signal <-chan struct{}, label string) {
				t.Helper()
				select {
				case <-signal:
				case <-f.ctx.Done():
					t.Fatalf("timeout at %s", label)
				}
			}
			p := realPeer(t, f.ln)
			readyPeer(p, nil)
			p.send(object{"type": "start", "request_id": 3})
			f.watch(f.peers)
			op := p.reply(3)["operation_id"]
			p.status(op, false, false)
			cues <- roleCue{operationID: op.(string), phrase: "Tower"}
			p.status(op, false, true)
			await(claimed, "writer claims first PCM without publishing")
			stopAndStart(p, op, 4, 1, object{"kind": "none"})
			await(pttHandled, "service handles interruption:none before publishing")

			allowSend()
			frame := p.read("output_audio")
			await(written, "socket write completed but writer bookkeeping is held")
			id := frame["output_id"].(float64)
			if frame["operation_id"] != op || frame["start_sample"] != float64(0) {
				t.Fatal(frame)
			}
			if mode != "no_report_control" {
				reportID := id
				if mode == "unknown_id_control" {
					reportID++
				}
				state := "playing"
				if mode == "matching_complete" {
					state = "complete"
				}
				p.send(object{"type": "playback", "operation_id": op, "output_id": reportID, "played_samples": 1, "state": state})
				select {
				case cmd := <-playbackHandled:
					if cmd.data["output_id"] != reportID || cmd.data["state"] != state {
						t.Fatalf("wrong command observed: %#v", cmd)
					}
					t.Logf("owner handled playback:playing for output %.0f before bookkeeping release; PCM output %.0f", reportID, id)
				case <-f.ctx.Done():
					t.Fatal("timeout waiting for owner to handle playback")
				}
			}
			if mode == "matching_playing" || mode == "matching_complete" {
				p.c.SetReadDeadline(time.Now().Add(30 * time.Millisecond))
				if _, err := p.r.ReadByte(); err == nil {
					t.Fatal("output arrived before writer settled")
				} else if e, ok := err.(net.Error); !ok || !e.Timeout() {
					t.Fatalf("peer closed before writer settled: %v", err)
				}
				p.c.SetReadDeadline(time.Now().Add(4 * time.Second))
			}
			if mode == "unknown_id_control" {
				// The command observer runs before detach. Keep the writer held
				// until the peer observes rejection of the unknown output.
				if b, err := p.r.ReadByte(); err != io.EOF {
					t.Fatalf("expected disconnect before writer release, got byte %x, error %v", b, err)
				}
				allowSettle()
				await(role.closed, "role closes after disconnect")
				return
			}
			allowSettle()
			line, err := readLine(p.r)
			if err != nil {
				t.Fatalf("received first PCM, then peer disconnected (%v) before any abort or grant", err)
			}
			var abort object
			if err := json.Unmarshal(line, &abort); err != nil || abort["type"] != "output_abort" ||
				abort["output_id"] != id || abort["operation_id"] != op || abort["reason"] != "interrupted" {
				t.Fatalf("first message after PCM was not matching output_abort: %s", line)
			}
			p.reply(4)
			p.status(op, true, false)
			heartbeat(p)
			p.send(object{"type": "input_abort", "request_id": 5, "operation_id": op, "utterance_id": 1})
			p.reply(5)
			p.status(op, false, false)
			t.Log("first PCM → matching output_abort → grant; new lease usable")
		})
	}
}
