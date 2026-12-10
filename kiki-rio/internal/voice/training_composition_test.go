package voice

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"sync/atomic"
	"testing"
	"time"
)

// These opt-in deployments use the desktop transport test worker and the native
// headless executable. Rio uses fixture provider sockets and role voice.
func TestTrainingCompositionAgainstRio(t *testing.T) {
	for _, profile := range []struct {
		name, workerEnv string
		hosted          bool
	}{
		{name: "desktop", workerEnv: "KIKI_RIO_TEST_DESKTOP_WORKER"},
		{name: "headless", workerEnv: "KIKI_RIO_TEST_HEADLESS_BINARY", hosted: true},
	} {
		t.Run(profile.name, func(t *testing.T) {
			worker := os.Getenv(profile.workerEnv)
			if worker == "" {
				t.Skipf("set %s to the built executable", profile.workerEnv)
			}
			if !filepath.IsAbs(worker) {
				t.Fatal("the worker path must be absolute")
			}
			var writers atomic.Uint32
			var wrap func(net.Listener) net.Listener
			var route *DCSRoute
			if profile.hosted {
				route = nativeDCSFixture(t, worker, "ready")
				wrap = func(listener net.Listener) net.Listener {
					return &capabilityFixtureListener{Listener: listener}
				}
			}
			f := newRealtimeTransportFixture(t, wrap, nil, func(cfg *serviceConfig) {
				cfg.trainingWriter = func() trainingWriter {
					writers.Add(1)
					return newTrainingScene()
				}
				open := func(context.Context) (trainingRoleVoice, error) {
					return &closingTrainingRole{closed: make(chan struct{})}, nil
				}
				if profile.hosted {
					cfg.mode = "dcs"
					cfg.dcs = route
					cfg.hostedTraining = &hostedTraining{setup: cfg.setup, openRole: open}
				} else {
					cfg.openRole = open
				}
			}, realtimeTestTransport{training: !profile.hosted, timeout: 20 * time.Second})
			if profile.hosted {
				exerciseHeadlessTraining(t, f)
			} else {
				runDesktopTrainingWorker(t, f, worker, t.TempDir())
			}
			if got := writers.Load(); got != 1 {
				t.Fatalf("one admitted operation must create one Training writer, got %d", got)
			}
		})
	}
}

func exerciseHeadlessTraining(t *testing.T, f *realtimeFixture) {
	t.Helper()
	// In a headless deployment a paired endpoint operates Training. First
	// observe Core readiness through Rio to verify the configured deployment.
	conn, err := net.DialTimeout("tcp", f.ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	if err := conn.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
		t.Fatal(err)
	}
	p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
	p.send(object{"type": "hello", "request_id": 1, "version": 3, "optional_features": []string{activityFeature}})
	conversation := hostedRead(p, "conversation_snapshot", nil)["conversation_id"]
	hostedRead(p, "activity_state", nil)
	p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	p.reply(2)
	p.read("status")

	p.send(object{"type": "start", "request_id": 3})
	dcsOperation := p.reply(3)["operation_id"]
	waitProvider := func() {
		t.Helper()
		select {
		case provider := <-f.peers:
			t.Cleanup(func() { provider.CloseNow() })
		case <-f.ctx.Done():
			t.Fatal("Rio did not connect to the fixture provider")
		}
	}
	waitProvider()
	hostedRead(p, "status", func(status object) bool {
		return status["operation_id"] == dcsOperation && status["core"] == "ready"
	})
	p.send(object{"type": "end", "request_id": 4, "operation_id": dcsOperation})
	hostedRead(p, "reply", func(m object) bool {
		return m["request_id"] == float64(4) && m["result"] == "ok"
	})

	p.send(object{"type": activityRequest, "request_id": 5, "op": "start", "conversation_id": conversation,
		"activity_revision": "0", "activity": "flight_training"})
	if reply := hostedRead(p, "activity_reply", nil); reply["result"] != "ok" {
		t.Fatal(reply)
	}
	p.send(object{"type": "start", "request_id": 6})
	started := hostedRead(p, "reply", func(m object) bool { return m["request_id"] == float64(6) })
	trainingOperation := started["operation_id"]
	if started["result"] != "ok" || trainingOperation == nil || trainingOperation == dcsOperation {
		t.Fatalf("Training did not start in the headless deployment: %v", started)
	}
	waitProvider()
	p.send(object{"type": "end", "request_id": 7, "operation_id": trainingOperation})
	hostedRead(p, "reply", func(m object) bool {
		return m["request_id"] == float64(7) && m["result"] == "ok"
	})
}

func runDesktopTrainingWorker(t *testing.T, f *realtimeFixture, worker, dir string) {
	t.Helper()
	ctx, cancel := context.WithCancel(f.ctx)
	defer cancel()
	cmd := exec.CommandContext(ctx, worker, "--ignored", "--exact", "--nocapture",
		"client_transport::client_transport_offline_peer_driver::offline_native_peer_driver")
	cmd.Env = append(os.Environ(),
		"KIKI_DATA_DIR="+dir,
		"KIKI_NATIVE_ENDPOINT="+filepath.Join(dir, "fixture"),
		"KIKI_TEST_TRAINING_ENDPOINT="+f.ln.Addr().String(),
		"KIKI_APPLE_VOICE_ROUTE=local")
	stdin, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	var diagnostic bytes.Buffer
	cmd.Stderr = &diagnostic
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() {
		stdin.Close()
		if err := cmd.Wait(); err != nil {
			t.Errorf("desktop composition: %v\n%s", err, diagnostic.String())
		}
	}()
	scan := bufio.NewScanner(stdout)
	read := func(event string) object {
		t.Helper()
		var lastLine string
		for scan.Scan() {
			lastLine = scan.Text()
			var frame struct {
				Event    string
				Snapshot object
			}
			if json.Unmarshal(scan.Bytes(), &frame) == nil && frame.Event == event {
				return frame.Snapshot
			}
		}
		t.Fatalf("desktop worker did not report %q: %v (last line %q)", event, scan.Err(), lastLine)
		return nil
	}
	request := func(action string) object {
		t.Helper()
		if err := json.NewEncoder(stdin).Encode(object{"op": action}); err != nil {
			t.Fatal(err)
		}
		return read(action)
	}
	ready := read("ready")
	if ready["conversation_mode"] != "training" || ready["core_applicable"] != false {
		t.Fatalf("desktop did not bind to Core-free Training: %v", ready)
	}
	if started := request("start"); started["operation_active"] != true {
		t.Fatal("desktop Training did not start")
	}
	request("end")
	request("quit")
}
