package voice

import (
	"bufio"
	"bytes"
	"context"
	"encoding/base64"
	"encoding/binary"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
)

var measurementEnabled = flag.Bool("training-measure", false, "enable the loopback Training PCM arrival measurement")
var measurementTarget = flag.String("training-target", "", "literal loopback IP and port of a separately started v3 listener")
var measurementFiles measurementPaths

type measurementPaths []string

func (p *measurementPaths) String() string { return strings.Join(*p, ", ") }
func (p *measurementPaths) Set(v string) error {
	if v == "" {
		return errors.New("empty fixture path")
	}
	*p = append(*p, v)
	return nil
}
func init() {
	flag.Var(&measurementFiles, "training-pcm", "prepared raw 24 kHz mono signed 16-bit little-endian PCM file; repeat for each turn")
}

// TestTrainingMeasureCLI is intentionally inert unless explicitly enabled.
func TestTrainingMeasureCLI(t *testing.T) {
	if !*measurementEnabled {
		t.Skip("use -training-measure with a loopback listener and prepared PCM")
	}
	if len(measurementFiles) == 0 || len(measurementFiles) > 32 {
		t.Fatal("supply 1 to 32 -training-pcm fixtures")
	}
	fixtures := make([][]byte, 0, len(measurementFiles))
	for _, path := range measurementFiles {
		info, err := os.Stat(path)
		if err != nil || !info.Mode().IsRegular() || info.Size() < 4800 || info.Size() > 2*maxUtterance || info.Size()%2 != 0 {
			t.Fatalf("invalid PCM fixture %q", path)
		}
		file, err := os.Open(path)
		if err != nil {
			t.Fatalf("cannot read PCM fixture %q", path)
		}
		pcm, err := io.ReadAll(io.LimitReader(file, 2*maxUtterance+1))
		file.Close()
		if err != nil || int64(len(pcm)) != info.Size() {
			t.Fatalf("cannot read PCM fixture %q", path)
		}
		if !trainingMeasurementAudible(pcm) {
			t.Fatalf("PCM fixture %q has no sample outside -32 to 32", path)
		}
		fixtures = append(fixtures, pcm)
	}
	if err := measureTraining(*measurementTarget, fixtures, func(turn int, elapsed time.Duration, err error) {
		if err != nil {
			fmt.Printf("turn %d: failed: %v\n", turn, err)
			return
		}
		fmt.Printf("turn %d: first reply PCM arrival %s (software sink; no device playback)\n", turn, elapsed)
	}); err != nil {
		t.Fatal(err)
	}
}

func trainingMeasurementAudible(pcm []byte) bool {
	for i := 0; i+1 < len(pcm); i += 2 {
		sample := int16(binary.LittleEndian.Uint16(pcm[i:]))
		if sample > 32 || sample < -32 {
			return true
		}
	}
	return false
}

type measurementClient struct {
	conn       net.Conn
	read       *bufio.Reader
	op         string
	lastOutput int
	received   time.Time
}

func measureTraining(target string, fixtures [][]byte, observe func(int, time.Duration, error)) error {
	host, port, err := net.SplitHostPort(target)
	if err != nil || port == "" || net.ParseIP(host) == nil || !net.ParseIP(host).IsLoopback() {
		return errors.New("target must be a literal loopback IP and port")
	}
	conn, err := net.DialTimeout("tcp", target, 5*time.Second)
	if err != nil {
		return err
	}
	defer conn.Close()
	client := &measurementClient{conn: conn, read: bufio.NewReaderSize(conn, maxLine)}
	if err := conn.SetDeadline(time.Now().Add(2 * time.Minute)); err != nil {
		return err
	}
	if err := encode(conn, object{"type": "hello", "request_id": 1, "version": wireVersion}); err != nil {
		return err
	}
	hello, err := client.next()
	if err != nil || hello["type"] != "hello_reply" || hello["result"] != "ok" || hello["version"] != float64(wireVersion) || hello["mode"] != "training" {
		return errors.New("listener did not accept Training v3 hello")
	}
	if _, err = client.status(false, false, ""); err != nil {
		return err
	}
	if err = encode(conn, object{"type": "media_ready", "request_id": 2, "ready": true}); err != nil {
		return err
	}
	if _, err = client.reply(2); err != nil {
		return err
	}
	if _, err = client.status(false, false, ""); err != nil {
		return err
	}
	if err = encode(conn, object{"type": "start", "request_id": 3}); err != nil {
		return err
	}
	reply, err := client.reply(3)
	if err != nil {
		return err
	}
	op, ok := reply["operation_id"].(string)
	if !ok || !operation(op) {
		return errors.New("Start did not return an operation")
	}
	client.op = op
	if _, err = client.status(false, false, op); err != nil {
		return err
	}
	for i, pcm := range fixtures {
		if err = conn.SetDeadline(time.Now().Add(30 * time.Second)); err != nil {
			return err
		}
		elapsed, e := client.turn(i+1, pcm)
		observe(i+1, elapsed, e)
		if e != nil {
			return fmt.Errorf("turn %d: %w", i+1, e)
		}
	}
	if err = encode(conn, object{"type": "end", "request_id": 4 + 2*len(fixtures), "operation_id": op}); err != nil {
		return err
	}
	client.op = ""
	end, err := client.reply(4 + 2*len(fixtures))
	if err != nil || end["operation_id"] != nil {
		return errors.New("End did not return to idle")
	}
	return nil
}

func (c *measurementClient) next() (object, error) {
	line, err := readLine(c.read)
	if err != nil {
		return nil, err
	}
	c.received = time.Now()
	decoder := json.NewDecoder(bytes.NewReader(line))
	start, err := decoder.Token()
	if err != nil || start != json.Delim('{') {
		return nil, errors.New("malformed server message")
	}
	m := object{}
	for decoder.More() {
		key, e := decoder.Token()
		if e != nil {
			return nil, errors.New("malformed server message")
		}
		name, ok := key.(string)
		if !ok {
			return nil, errors.New("malformed server message")
		}
		if _, exists := m[name]; exists {
			return nil, errors.New("duplicate server field")
		}
		var value any
		if decoder.Decode(&value) != nil {
			return nil, errors.New("malformed server message")
		}
		m[name] = value
	}
	end, err := decoder.Token()
	if err != nil || end != json.Delim('}') || decoder.Decode(new(any)) != io.EOF || m["type"] == nil {
		return nil, errors.New("malformed server message")
	}
	return m, nil
}
func (c *measurementClient) reply(id int) (object, error) {
	m, err := c.next()
	if err != nil {
		return nil, err
	}
	if m["type"] != "reply" || m["request_id"] != float64(id) || m["result"] != "ok" || (c.op != "" && m["operation_id"] != c.op) {
		return nil, fmt.Errorf("request %d rejected or ambiguous", id)
	}
	return m, nil
}
func (c *measurementClient) status(input, output bool, op string) (object, error) {
	m, err := c.next()
	if err != nil {
		return nil, err
	}
	if m["type"] != "status" || m["mode"] != "training" || m["core"] != "not_applicable" || (op != "" && m["provider"] != "ready") || m["input_active"] != input || m["output_active"] != output || (op == "" && m["operation_id"] != nil) || (op != "" && m["operation_id"] != op) {
		return nil, errors.New("unexpected Training status")
	}
	return m, nil
}
func (c *measurementClient) turn(turn int, pcm []byte) (time.Duration, error) {
	req := 2*turn + 2
	if err := encode(c.conn, object{"type": "utterance_start", "request_id": req, "operation_id": c.op, "utterance_id": turn, "interruption": object{"kind": "none"}}); err != nil {
		return 0, err
	}
	if _, err := c.reply(req); err != nil {
		return 0, err
	}
	if _, err := c.status(true, false, c.op); err != nil {
		return 0, err
	}
	for i := 0; i < len(pcm); i += maxFrame * 2 {
		frame := pcm[i:min(i+maxFrame*2, len(pcm))]
		if err := encode(c.conn, object{"type": "input_audio", "operation_id": c.op, "utterance_id": turn, "start_sample": i / 2, "pcm_base64": base64.StdEncoding.EncodeToString(frame)}); err != nil {
			return 0, err
		}
		// Wait after each completed write so a slow write cannot cause a burst.
		time.Sleep(time.Duration(len(frame)/2) * time.Second / 24000)
	}
	if err := c.conn.SetDeadline(time.Now().Add(45 * time.Second)); err != nil {
		return 0, err
	}
	end, err := json.Marshal(object{"type": "utterance_end", "request_id": req + 1, "operation_id": c.op, "utterance_id": turn, "final_samples": len(pcm) / 2})
	if err != nil || len(end)+1 > maxLine {
		return 0, errors.New("invalid utterance_end")
	}
	end = append(end, '\n')
	started := time.Now()
	n, err := c.conn.Write(end)
	if err != nil || n != len(end) {
		return 0, errors.New("utterance_end write failed")
	}
	if _, err := c.reply(req + 1); err != nil {
		return 0, err
	}
	var elapsed time.Duration
	output, samples := 0, 0
	for {
		m, err := c.next()
		if err != nil {
			return 0, fmt.Errorf("missing reply PCM or completion: %w", err)
		}
		switch m["type"] {
		case "status":
			if m["operation_id"] != c.op || m["mode"] != "training" || m["core"] != "not_applicable" || m["provider"] != "ready" {
				return 0, errors.New("operation ended before reply")
			}
		case "transcript":
			if m["operation_id"] != c.op {
				return 0, errors.New("wrong-operation transcript")
			}
		case "output_audio":
			id, validID := m["output_id"].(float64)
			offset, validOffset := m["start_sample"].(float64)
			encoded, validPCM := m["pcm_base64"].(string)
			data, e := base64.StdEncoding.Strict().DecodeString(encoded)
			if !fields(m, "type operation_id output_id start_sample pcm_base64", "") || m["operation_id"] != c.op || !validID || !integer(id, 1, maxID) || int(id) <= c.lastOutput || !validOffset || offset != float64(samples) || !validPCM || e != nil || base64.StdEncoding.EncodeToString(data) != encoded || len(data) == 0 || len(data)%2 != 0 || len(data) > maxFrame*2 || samples+len(data)/2 > maxRolePCM/2 || (output != 0 && output != int(id)) {
				return 0, errors.New("invalid or ambiguous reply PCM")
			}
			if output == 0 {
				output = int(id)
				elapsed = c.received.Sub(started)
			}
			samples += len(data) / 2
		case "output_done":
			if !fields(m, "type operation_id output_id final_samples", "") || output == 0 || m["operation_id"] != c.op || m["output_id"] != float64(output) || m["final_samples"] != float64(samples) {
				return 0, errors.New("missing or mismatched reply completion")
			}
			if err := encode(c.conn, object{"type": "playback", "operation_id": c.op, "output_id": output, "played_samples": samples, "state": "complete"}); err != nil {
				return 0, err
			}
			if _, err := c.status(false, false, c.op); err != nil {
				return 0, err
			}
			c.lastOutput = output
			return elapsed, nil
		case "output_abort":
			return 0, errors.New("reply aborted")
		default:
			return 0, errors.New("unexpected message during reply")
		}
	}
}

func measurementFixture(t *testing.T, fault string) string {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	go func() {
		conn, err := ln.Accept()
		if err != nil {
			return
		}
		defer conn.Close()
		conn.SetDeadline(time.Now().Add(5 * time.Second))
		r := bufio.NewReaderSize(conn, maxLine)
		read := func(kind string) (command, bool) {
			raw, e := readLine(r)
			if e != nil {
				return command{}, false
			}
			c, e := decode(raw)
			return c, e == nil && c.kind == kind
		}
		write := func(m object) bool { return encode(conn, m) == nil }
		status := func(op any, input, output bool) bool {
			return write(object{"type": "status", "mode": "training", "provider": "ready", "core": "not_applicable", "operation_id": op, "input_active": input, "output_active": output, "reason": "fixture"})
		}
		reply := func(id int, op any) bool {
			return write(object{"type": "reply", "request_id": id, "operation_id": op, "result": "ok", "reason": "fixture"})
		}
		if _, ok := read("hello"); !ok || !write(object{"type": "hello_reply", "request_id": 1, "version": 3, "result": "ok", "mode": "training", "reason": "fixture"}) || !status(nil, false, false) {
			return
		}
		if _, ok := read("media_ready"); !ok || !reply(2, nil) || !status(nil, false, false) {
			return
		}
		if _, ok := read("start"); !ok || !reply(3, "0123456789abcdef0123456789abcdef") || !status("0123456789abcdef0123456789abcdef", false, false) {
			return
		}
		for turn := 1; turn <= 2; turn++ {
			start, ok := read("utterance_start")
			if !ok || start.num("utterance_id") != turn || !reply(2*turn+2, "0123456789abcdef0123456789abcdef") || !status("0123456789abcdef0123456789abcdef", true, false) {
				return
			}
			samples := 0
			for {
				raw, e := readLine(r)
				if e != nil {
					return
				}
				c, e := decode(raw)
				if e != nil {
					return
				}
				if c.kind == "utterance_end" {
					if c.num("final_samples") != samples || samples != 2400 {
						return
					}
					break
				}
				if c.kind != "input_audio" || c.num("start_sample") != samples || c.num("utterance_id") != turn {
					return
				}
				samples += len(c.pcm) / 2
			}
			if !reply(2*turn+3, "0123456789abcdef0123456789abcdef") || !status("0123456789abcdef0123456789abcdef", false, true) {
				return
			}
			id := turn
			op := "0123456789abcdef0123456789abcdef"
			pcm := "AQI="
			if fault == "wrong-operation" {
				op = "other"
			}
			if fault == "old-output" && turn == 2 {
				id = 1
			}
			if fault == "malformed" {
				pcm = "***"
			}
			if fault == "duplicate" {
				conn.Write([]byte(`{"type":"output_audio","operation_id":"0123456789abcdef0123456789abcdef","output_id":1,"output_id":2,"start_sample":0,"pcm_base64":"AQI="}` + "\n"))
				return
			}
			if fault != "missing" && !write(object{"type": "output_audio", "operation_id": op, "output_id": id, "start_sample": 0, "pcm_base64": pcm}) {
				return
			}
			if !write(object{"type": "output_done", "operation_id": "0123456789abcdef0123456789abcdef", "output_id": id, "final_samples": 1}) {
				return
			}
			if fault != "" && (fault != "old-output" || turn == 2) {
				return
			}
			play, ok := read("playback")
			if !ok || play.num("output_id") != id || play.num("played_samples") != 1 || play.data["state"] != "complete" || !status("0123456789abcdef0123456789abcdef", false, false) {
				return
			}
		}
		if _, ok := read("end"); ok {
			reply(8, nil)
		}
	}()
	return ln.Addr().String()
}

func TestTrainingMeasurementOfflineCorrelation(t *testing.T) {
	for _, fault := range []string{"", "wrong-operation", "old-output", "missing", "malformed", "duplicate"} {
		t.Run(fault, func(t *testing.T) {
			var observations []error
			err := measureTraining(measurementFixture(t, fault), [][]byte{testPCM(2400, 13), testPCM(2400, 17)}, func(_ int, _ time.Duration, e error) { observations = append(observations, e) })
			if fault == "" {
				if err != nil || len(observations) != 2 || observations[0] != nil || observations[1] != nil {
					t.Fatalf("valid fixture: %v %v", err, observations)
				}
				return
			}
			if err == nil || len(observations) == 0 || observations[len(observations)-1] == nil {
				t.Fatalf("%s counted as successful: %v %v", fault, err, observations)
			}
		})
	}
}

func TestTrainingMeasurementCompiledCLI(t *testing.T) {
	path := t.TempDir() + string(os.PathSeparator) + "prepared.pcm"
	if err := os.WriteFile(path, testPCM(2400, 13), 0600); err != nil {
		t.Fatal(err)
	}
	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, exe, "-test.run=^TestTrainingMeasureCLI$", "-training-measure", "-training-target="+measurementFixture(t, ""), "-training-pcm="+path, "-training-pcm="+path)
	out, err := cmd.CombinedOutput()
	if err != nil || !strings.Contains(string(out), "turn 2: first reply PCM arrival") {
		t.Fatalf("CLI: %v %s", err, out)
	}
}

func TestTrainingMeasurementAudibilityThreshold(t *testing.T) {
	for _, sample := range []int16{-33, -32, -1, 0, 1, 32, 33} {
		pcm := make([]byte, 2)
		binary.LittleEndian.PutUint16(pcm, uint16(sample))
		if got := trainingMeasurementAudible(pcm); got != (sample < -32 || sample > 32) {
			t.Fatalf("sample %d: %v", sample, got)
		}
	}
}

func TestTrainingMeasurementLongInputUsesStreamingOwner(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		c, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer c.CloseNow()
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		if r.URL.RawQuery == "instructor" {
			c.Read(ctx)
			return
		}
		_, raw, err := c.Read(ctx)
		if err != nil {
			return
		}
		var request object
		if json.Unmarshal(raw, &request) != nil {
			return
		}
		id := request["response"].(map[string]any)["metadata"].(map[string]any)["request"]
		for _, event := range []object{
			{"type": "response.created", "response": object{"id": "director-response", "metadata": object{"request": id}}},
			{"type": "conversation.item.done", "item": object{"type": "function_call", "id": "director-call", "name": "radio_scene"}},
			{"type": "response.done", "response": object{"id": "director-response", "status": "completed", "metadata": object{"request": id}, "output": []object{{"type": "function_call", "id": "director-call", "name": "radio_scene", "arguments": `{"action":"clarify","speaker":"tower","slow":false,"context":"","dialogue":"Repeat the call."}`}}}},
		} {
			b, _ := json.Marshal(event)
			if c.Write(ctx, websocket.MessageText, b) != nil {
				return
			}
		}
		c.Read(ctx)
	}))
	defer server.Close()
	f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		setup := cfg.setup
		cfg.setup = func(ctx context.Context, prompts object) (streamingProvider, error) {
			base, err := setup(ctx, prompts)
			if err != nil {
				return nil, err
			}
			sockets := map[string]*websocket.Conn{"transcription": base.(*realtimeProvider).conn}
			for _, role := range []string{"director", "instructor"} {
				c, _, e := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http")+"?"+role, nil)
				if e != nil {
					for _, socket := range sockets {
						socket.CloseNow()
					}
					return nil, e
				}
				sockets[role] = c
			}
			return newTrainingProvider(sockets)
		}
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) {
			return &closingTrainingRole{closed: make(chan struct{})}, nil
		}
	})
	pcm := testPCM(64*maxFrame+120, 13)
	path := t.TempDir() + string(os.PathSeparator) + "long.pcm"
	if err := os.WriteFile(path, pcm, 0600); err != nil {
		t.Fatal(err)
	}
	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	cmd := exec.CommandContext(f.ctx, exe, "-test.run=^TestTrainingMeasureCLI$", "-training-measure", "-training-target="+f.ln.Addr().String(), "-training-pcm="+path)
	var output bytes.Buffer
	cmd.Stdout = &output
	cmd.Stderr = &output
	started := time.Now()
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	waited := false
	wait := func() error {
		waited = true
		return cmd.Wait()
	}
	defer func() {
		if !waited {
			_ = cmd.Process.Kill()
			_ = wait()
		}
	}()
	f.watch(f.peers)
	frames := 0
	for {
		select {
		case m, ok := <-f.commands:
			if !ok {
				t.Fatal("streaming provider closed before commit")
			}
			switch m["type"] {
			case "input_audio_buffer.append":
				frames++
			case "input_audio_buffer.commit":
				if frames <= 62 || !bytes.Equal(m["captured_pcm"].([]byte), pcm) {
					t.Fatalf("frames=%d or PCM mismatch", frames)
				}
				f.provider(f.committed("pilot-long"))
				f.provider(pilotFinal("pilot-long", "repeat the call"))
				if err := wait(); err != nil || !strings.Contains(output.String(), "first reply PCM arrival") {
					t.Fatalf("compiled CLI: %v %s", err, output.String())
				}
				if time.Since(started) < time.Duration(len(pcm)/2)*time.Second/24000 {
					t.Fatal("input arrived faster than audio duration")
				}
				return
			}
		case <-f.ctx.Done():
			err := wait()
			t.Fatalf("streaming owner did not commit: %v %s", err, output.String())
		}
	}
}
