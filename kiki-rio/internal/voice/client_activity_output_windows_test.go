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
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	protected := host.Protect(listener, func(run func() string) string { return run() })
	defer protected.Close()
	code, err := host.IssueCode()
	if err != nil {
		t.Fatal(err)
	}

	ctx, cancel := context.WithTimeout(t.Context(), 25*time.Second)
	defer cancel()
	advisoryHeld, directorRelease := make(chan struct{}), make(chan struct{})
	instructor := &fixtureActivityAudio{
		dispatch: make(chan string, 1), terminal: make(chan struct{}, 1),
		edit: make(chan int, 1), editAck: make(chan struct{}, 1), samples: phraseSamples,
	}
	instructor.terminal <- struct{}{}
	instructor.editAck <- struct{}{}
	var calls, syntheses atomic.Int32
	config := serviceConfig{
		mode: "general",
		immediate: &responderProvider{respond: func(context.Context, []byte) ([]byte, error) {
			return nil, errors.New("unexpected conversation generation")
		}, slot: make(chan struct{}, 1)},
		activityFixtureTranscript: func([]byte) string { return "Synthetic question for the fixture" },
		activityModel: func(ctx context.Context, lane int, _, _ string, _ object, emit func(string) bool) (object, error) {
			if lane == 1 {
				if emit != nil {
					return nil, errors.New("private task exposed an output callback")
				}
				close(advisoryHeld)
				<-ctx.Done()
				return nil, ctx.Err()
			}
			switch calls.Add(1) {
			case 1:
				return object{"action": "brief", "slow": false, "text": "Synthetic briefing request."}, nil
			case 2:
				return object{"action": "clarify", "slow": false, "text": "Please repeat the synthetic input."}, nil
			case 3:
				if emit == nil || !emit("{\"action\":\"clarify\",\"slow\":false,\"text\":\"The example is ready,") {
					return nil, errors.New("incremental model callback unavailable")
				}
				select {
				case <-directorRelease:
					return object{"action": "clarify", "slow": false, "text": "The example is ready, please repeat."}, nil
				case <-ctx.Done():
					return nil, ctx.Err()
				}
			}
			return nil, errors.New("unexpected Director request")
		},
		activitySpeech: func(context.Context, string, bool) ([]byte, error) {
			syntheses.Add(1)
			return testPCM(phraseSamples, 9), nil
		},
		activityAudio: func(context.Context) (activityAudioSession, error) { return instructor, nil },
	}
	stop := startTestVoice(t, ctx, func(ctx context.Context) error { return serveTestVoice(ctx, protected, config) })
	defer stop()

	root := filepath.Join(t.TempDir(), "A")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	for name, data := range map[string][]byte{"input.wav": incrementalFixtureWAV(), "file-audio-profile": []byte("incremental fixture")} {
		if err := os.WriteFile(filepath.Join(root, name), data, 0600); err != nil {
			t.Fatal(err)
		}
	}

	cmd := exec.CommandContext(ctx, worker, "--ignored", "--exact", "--nocapture",
		"client_transport::client_transport_file_audio_driver::file_audio_frontend_driver")
	cmd.Env = append(os.Environ(), "KIKI_FILE_AUDIO_FRONTEND="+root, "KIKI_FILE_AUDIO_PCM="+filepath.Join(root, "output.pcm"),
		"KIKI_FILE_AUDIO_ADDRESS="+listener.Addr().String(), "KIKI_FILE_AUDIO_LABEL=A")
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
	for turn := 1; turn <= 3; turn++ {
		request("press")
		request("release")
		if turn == 1 {
			select {
			case briefing := <-instructor.dispatch:
				var input object
				if json.Unmarshal([]byte(briefing), &input) != nil || input["action"] != "brief" {
					t.Fatal("fixture did not route the briefing to model audio")
				}
			case <-ctx.Done():
				t.Fatal("fixture did not dispatch the briefing")
			}
		}
		if turn < 3 {
			waitFor(func(frame object) bool { return played(frame, phraseSamples*turn, turn) })
			if turn == 1 && syntheses.Load() != 0 {
				t.Fatal("the Instructor briefing reached the Tower synthesizer")
			}
		}
	}
	awaitActivityTiming(t, ctx, advisoryHeld, "native private activity model dispatch")
	waitFor(func(frame object) bool { return played(frame, phraseSamples*3, 2) })
	t.Logf("native Frontend played %d new samples with no new receipt while Director completion and private advisory were held", phraseSamples)
	close(directorRelease)
	waitFor(func(frame object) bool { return played(frame, phraseSamples*4, 3) })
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
	pcm := testPCM(1501, 1)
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
