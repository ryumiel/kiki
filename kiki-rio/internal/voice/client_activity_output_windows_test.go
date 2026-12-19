package voice

import (
	"bufio"
	"bytes"
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
	"golang.org/x/sys/windows"
)

func TestNativeClientActivityIncrementalOutput(t *testing.T) {
	const phraseSamples = 1440 // Above the software device's initial playback reserve.
	worker := os.Getenv("KIKI_RIO_TEST_DESKTOP_WORKER")
	if worker == "" {
		t.Skip("set KIKI_RIO_TEST_DESKTOP_WORKER to the built Windows desktop test executable")
	}
	if !filepath.IsAbs(worker) {
		t.Fatal("the desktop test executable path must be absolute")
	}
	host := incrementalFixtureHost(t)
	src, card := fallonSource(t)
	reg := memoryFixture(t, src)
	snap := fallonSnapshot("fixture", card)
	var calls, syntheses atomic.Int32
	var held sync.Once
	directorHeld := make(chan struct{})
	advisoryHeld, directorRelease := make(chan struct{}), make(chan struct{})
	f := newRealtimeTransportFixture(t, func(ln net.Listener) net.Listener {
		return host.Protect(ln, func(admit func() string) string { return admit() })
	}, nil, func(cfg *serviceConfig) {
		cfg.fixtureMemory = reg
		cfg.activityModel = func(ctx context.Context, lane int, instructions, input string, _ object, emit func(string) bool) (object, error) {
			if emit != nil {
				return nil, errors.New("unexpected partial lesson speech")
			}
			if strings.Contains(instructions, separateTraining) {
				var data struct{ Utterance string }
				if err := json.Unmarshal([]byte(input), &data); err != nil {
					return nil, err
				}
				return object{"answer": data.Utterance, "request": "", "clarify": false, "coaching": false, "tool": "", "arguments": ""}, nil
			}
			if lane == 1 {
				held.Do(func() { close(advisoryHeld) })
				<-ctx.Done()
				return nil, ctx.Err()
			}
			switch calls.Add(1) {
			case 1:
				return object{"action": "brief", "line": "Contact tower."}, nil
			case 2:
				return object{"action": "clear", "line": snap.Clearance}, nil
			case 3:
				close(directorHeld)
				select {
				case <-directorRelease:
					return object{"action": "finish", "line": snap.Completion}, nil
				case <-ctx.Done():
					return nil, ctx.Err()
				}
			}
			return nil, errors.New("unexpected lesson request")
		}
		cfg.activitySpeech = func(context.Context, string, bool) ([]byte, error) {
			syntheses.Add(1)
			return testPCM(phraseSamples, 9), nil
		}
	}, realtimeTestTransport{timeout: 25 * time.Second})
	ctx := f.ctx
	code, err := host.IssueCode()
	if err != nil {
		t.Fatal(err)
	}
	root := filepath.Join(t.TempDir(), "A")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	for name, data := range map[string][]byte{"input.wav": activityFixtureWAV(testPCM(3001, 2)), "file-audio-profile": []byte("incremental fixture")} {
		if err := os.WriteFile(filepath.Join(root, name), data, 0600); err != nil {
			t.Fatal(err)
		}
	}

	cmd := exec.CommandContext(ctx, worker, "--ignored", "--exact", "--nocapture",
		"client_transport::client_transport_file_audio_driver::file_audio_frontend_driver")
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
			t.Errorf("native worker: %v\n%s", err, stderr.String())
		}
	}()
	reader := bufio.NewScanner(output)
	event := func(name string) object {
		t.Helper()
		for reader.Scan() {
			var frame object
			if json.Unmarshal(reader.Bytes(), &frame) == nil && frame["event"] == name {
				return frame
			}
		}
		t.Fatalf("native worker did not report %q: %v", name, reader.Err())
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
			t.Fatalf("native %s failed: %v", command, frame)
		}
		return frame
	}
	waitFor := func(predicate func(object) bool) {
		t.Helper()
		var last object
		// observe blocks for a real publication. Bound the entire sequence,
		// including the last blocked read, with the original failure budget.
		guard, cancelWait := context.WithTimeout(ctx, 5*time.Second)
		defer cancelWait()
		stop := context.AfterFunc(guard, func() { _ = output.Close() })
		defer stop()
		for guard.Err() == nil {
			last = request("observe")
			if predicate(last) && guard.Err() == nil {
				return
			}
		}
		t.Fatalf("native Frontend state did not settle with %d model calls and %d speech jobs: %v", calls.Load(), syntheses.Load(), last)
	}
	played := func(frame object, samples, receipts int) bool {
		media := frame["media"].(object)
		complete := 0
		for _, stage := range media["stages"].([]any) {
			if stage.(object)["stage"] == "playback_complete_queued" {
				complete++
			}
		}
		return media["played_samples"] == float64(samples) && complete == receipts
	}

	event("profile")
	send(code)
	event("enrolled")
	waitFor(func(frame object) bool {
		view := frame["snapshot"].(object)
		return view["shared_voice_role"] == "owner" && view["input_ready"] == true &&
			view["output_ready"] == true && view["shared_activity"] != nil
	})
	request("workspace training-start")
	request("start")
	f.watch(f.peers)
	for i, text := range []string{"brief", "call", "readback"} {
		request("press")
		send("release")
	capture:
		for {
			select {
			case frame := <-f.commands:
				switch frame["type"] {
				case "input_audio_buffer.commit":
					break capture
				case "input_audio_buffer.append", "session.update":
				default:
					t.Fatal("unexpected input", frame["type"])
				}
			case <-ctx.Done():
				t.Fatal("capture timeout")
			}
		}
		item := fmt.Sprintf("lesson-%d", i)
		f.provider(f.committed(item))
		if reply := event("release"); reply["ok"] != true {
			t.Fatal(reply)
		}
		f.provider(pilotFinal(item, text))
		if i == 2 {
			awaitActivityTiming(t, ctx, directorHeld, "final instruction")
			awaitActivityTiming(t, ctx, advisoryHeld, "private evaluation")
			if !played(request("snapshot"), phraseSamples*2, 2) || syntheses.Load() != 2 {
				t.Fatal("unfinalized output played")
			}
			close(directorRelease)
		}
		waitFor(func(frame object) bool { return played(frame, phraseSamples*(i+1), i+1) })
	}
	request("workspace training-end")
	input.Close()
	for reader.Scan() {
	}
}

func incrementalFixtureHost(t *testing.T) *pairing.Host {
	return openFixtureHost(t, incrementalFixtureProfile(t, "fixture-stream-"+newConversationID()))
}

func incrementalFixtureProfile(t *testing.T, name string) pairing.Profile {
	t.Helper()
	local, err := windows.KnownFolderPath(windows.FOLDERID_LocalAppData, 0)
	if err != nil || !filepath.IsAbs(local) {
		t.Fatal("the Windows fixture profile root is unavailable")
	}

	root := filepath.Join(local, "KikiRioPairing", name)
	if _, err := os.Lstat(root); !errors.Is(err, os.ErrNotExist) {
		t.Fatal("the isolated fixture profile already exists")
	}
	t.Cleanup(func() {
		for _, path := range []string{filepath.Join(root, "pairing.db"), filepath.Join(root, "host.dpapi"), root} {
			if err := os.Remove(path); err != nil && !errors.Is(err, os.ErrNotExist) {
				t.Error(fmt.Errorf("retire fixture profile: %w", err))
			}
		}
	})
	profile, err := pairing.OpenProfile(name)
	if err != nil {
		t.Fatal(err)
	}
	return profile
}

func openFixtureHost(t *testing.T, profile pairing.Profile) *pairing.Host {
	t.Helper()
	host, err := pairing.OpenHost(profile)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if err := host.Close(); err != nil {
			t.Error(err)
		}
	})
	return host
}

func incrementalFixtureWAV() []byte {
	return activityFixtureWAV(testPCM(1501, 1))
}

func activityFixtureWAV(pcm []byte) []byte {
	wav := make([]byte, 44+len(pcm))
	copy(wav, "RIFF")
	binary.LittleEndian.PutUint32(wav[4:], uint32(len(wav)-8))
	copy(wav[8:], "WAVEfmt ")
	binary.LittleEndian.PutUint32(wav[16:], 16)
	binary.LittleEndian.PutUint16(wav[20:], 1)
	binary.LittleEndian.PutUint16(wav[22:], 1)
	binary.LittleEndian.PutUint32(wav[24:], 24_000)
	binary.LittleEndian.PutUint32(wav[28:], 48_000)
	binary.LittleEndian.PutUint16(wav[32:], 2)
	binary.LittleEndian.PutUint16(wav[34:], 16)
	copy(wav[36:], "data")
	binary.LittleEndian.PutUint32(wav[40:], uint32(len(pcm)))
	copy(wav[44:], pcm)
	return wav
}
