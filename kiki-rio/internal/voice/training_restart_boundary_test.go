package voice

import (
	"bufio"
	"context"
	"net"
	"sync"
	"sync/atomic"
	"testing"
	"testing/synctest"
	"time"
)

type restartProvider struct{ *responderProvider }

func (*restartProvider) writeAction(context.Context, providerAction) error { return nil }

// restartFixture uses the service's normal command loop with an in-memory
// connection and a gated native call. All timers use the synctest clock.
type restartFixture struct {
	listener     *pipeListener
	peer         peer
	cancel       context.CancelFunc
	done         chan error
	old          *gatedSwiftSession
	release      func()
	waits        chan struct{}
	waitResults  chan error
	opens        atomic.Int32
	blockSetup   atomic.Bool
	setupEntered chan struct{}
	setupRelease chan struct{}
}

func newRestartFixture(t *testing.T) *restartFixture {
	t.Helper()
	r := &restartFixture{
		listener:     &pipeListener{conn: make(chan net.Conn, 1), closed: make(chan struct{})},
		done:         make(chan error, 1),
		old:          &gatedSwiftSession{entered: make(chan string, 1), drain: make(chan struct{}), closed: make(chan struct{})},
		waits:        make(chan struct{}, 8),
		waitResults:  make(chan error, 8),
		setupEntered: make(chan struct{}, 1),
		setupRelease: make(chan struct{}),
	}
	r.release = sync.OnceFunc(func() { close(r.old.drain) })
	cues := make(chan roleCue)
	lease := make(chan struct{}, 1)
	cfg := trainingServiceConfig(func(context.Context, object) (streamingProvider, error) {
		return &restartProvider{&responderProvider{}}, nil
	}, func(ctx context.Context) (trainingRoleVoice, error) {
		if r.blockSetup.Load() {
			r.setupEntered <- struct{}{}
			select {
			case <-r.setupRelease:
			case <-ctx.Done():
				return nil, ctx.Err()
			}
		}
		return newSwiftRoleVoice(ctx, func() (swiftSpeechSession, error) {
			if r.opens.Add(1) == 1 {
				return r.old, nil
			}
			return swiftChunkFunc(func(string, bool, int) ([]byte, error) { return []byte{1, 0}, nil }), nil
		})
	})
	cfg.roleCues = cues
	cfg.waitRole = func(ctx context.Context) (func(), error) {
		r.waits <- struct{}{}
		select {
		case lease <- struct{}{}:
			r.waitResults <- nil
			return func() { <-lease }, nil
		case <-ctx.Done():
			r.waitResults <- ctx.Err()
			return nil, ctx.Err()
		}
	}
	ctx, cancel := context.WithCancel(context.Background())
	r.cancel = cancel
	go func() { r.done <- serveTestVoice(ctx, r.listener, cfg) }()
	r.peer = r.attach(t)
	readyPeer(r.peer, nil)
	r.peer.send(object{"type": "start", "request_id": 3})
	op := r.peer.reply(3)["operation_id"]
	r.peer.status(op, false, false)
	restartWait(t, r.waits)
	restartWait(t, r.waitResults)
	cues <- roleCue{operationID: op.(string), phrase: "old voice"}
	restartWait(t, r.old.entered)
	r.peer.send(object{"type": "end", "request_id": 4, "operation_id": op})
	r.peer.reply(4)
	r.peer.status(nil, false, false)
	return r
}

func restartWait[T any](t *testing.T, ch <-chan T) T {
	t.Helper()
	select {
	case value := <-ch:
		return value
	case <-time.After(2 * time.Minute):
		t.Fatal("timed out waiting for restart fixture")
		var zero T
		return zero
	}
}

func (r *restartFixture) attach(t *testing.T) peer {
	t.Helper()
	server, client := net.Pipe()
	if err := client.SetDeadline(time.Now().Add(2 * time.Minute)); err != nil {
		t.Fatal(err)
	}
	r.listener.conn <- server
	p := peer{t, client, bufio.NewReaderSize(client, maxLine)}
	p.send(object{"type": "hello", "request_id": 1, "version": 3})
	p.read("hello_reply")
	return p
}

func (r *restartFixture) close(t *testing.T) {
	t.Helper()
	r.release()
	r.peer.c.Close()
	r.cancel()
	if err := <-r.done; err != nil {
		t.Fatal(err)
	}
}

func (r *restartFixture) startPending(t *testing.T) {
	r.peer.send(object{"type": "start", "request_id": 5})
	restartWait(t, r.waits)
	synctest.Wait()
}

func (r *restartFixture) expectReady(id int) {
	op := r.peer.reply(id)["operation_id"]
	r.peer.status(op, false, false)
	heartbeat(r.peer)
}

func TestTrainingRestartWaitsBeyondSetupBudget(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		r := newRestartFixture(t)
		defer r.close(t)
		r.blockSetup.Store(true)
		r.startPending(t)
		time.Sleep(trainingRoleDrainTimeout - time.Nanosecond)
		r.peer.send(object{"type": "start", "request_id": 6})
		if reply := r.peer.read("reply"); reply["request_id"] != float64(6) || reply["result"] != "busy" {
			t.Fatalf("duplicate Start: %v", reply)
		}
		if count := r.opens.Load(); count != 1 {
			t.Fatalf("opened %d sessions while old synthesis was held", count)
		}
		r.release()
		restartWait(t, r.setupEntered)
		time.Sleep(realtimeSetupTimeout - time.Nanosecond)
		heartbeat(r.peer)
		close(r.setupRelease)
		r.expectReady(5)
		if count := r.opens.Load(); count != 2 {
			t.Fatalf("opened %d sessions, want one successor", count)
		}
	})
}

func TestTrainingPendingRestartCancellation(t *testing.T) {
	for _, reason := range []string{"end", "disconnect"} {
		t.Run(reason, func(t *testing.T) {
			synctest.Test(t, func(t *testing.T) {
				r := newRestartFixture(t)
				defer r.close(t)
				r.startPending(t)
				if reason == "end" {
					r.peer.send(object{"type": "end", "request_id": 6, "operation_id": nil})
					if reply := r.peer.read("reply"); reply["request_id"] != float64(5) || reply["result"] != "not_ready" || reply["reason"] != "operation_ended" {
						t.Fatalf("pending Start reply: %v", reply)
					}
					r.peer.reply(6)
					r.peer.status(nil, false, false)
				} else {
					r.peer.c.Close()
					synctest.Wait()
					r.peer = r.attach(t)
					r.peer.status(nil, false, false)
				}
				if err := restartWait(t, r.waitResults); err == nil {
					t.Fatal("canceled pending Start acquired the lease")
				}
				r.release()
				restartWait(t, r.old.closed)
				synctest.Wait()
				heartbeat(r.peer)
				if count := r.opens.Load(); count != 1 {
					t.Fatalf("canceled Start opened successor session, count %d", count)
				}
				if reason == "disconnect" {
					r.peer.send(object{"type": "media_ready", "request_id": 2, "ready": true})
					r.peer.reply(2)
					r.peer.status(nil, false, false)
				}
				r.peer.send(object{"type": "start", "request_id": 7})
				r.expectReady(7)
			})
		})
	}
}

func TestTrainingRestartDrainDeadline(t *testing.T) {
	for _, expire := range []bool{false, true} {
		name := "release-before-deadline"
		if expire {
			name = "expiry-and-recovery"
		}
		t.Run(name, func(t *testing.T) {
			synctest.Test(t, func(t *testing.T) {
				r := newRestartFixture(t)
				defer r.close(t)
				r.startPending(t)
				time.Sleep(trainingRoleDrainTimeout - time.Nanosecond)
				heartbeat(r.peer)
				if expire {
					time.Sleep(time.Nanosecond)
					if reply := r.peer.read("reply"); reply["request_id"] != float64(5) || reply["result"] != "not_ready" || reply["reason"] != "training_voice_unavailable" {
						t.Fatalf("drain timeout reply: %v", reply)
					}
					r.peer.read("status")
				}
				r.release()
				restartWait(t, r.old.closed)
				if expire {
					synctest.Wait()
					heartbeat(r.peer)
					r.peer.send(object{"type": "start", "request_id": 7})
					r.expectReady(7)
				} else {
					r.expectReady(5)
				}
			})
		})
	}
}

func TestTrainingRestartSetupExpiresAfterDrain(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		r := newRestartFixture(t)
		defer r.close(t)
		r.blockSetup.Store(true)
		r.startPending(t)
		r.release()
		restartWait(t, r.setupEntered)
		time.Sleep(realtimeSetupTimeout - time.Nanosecond)
		heartbeat(r.peer)
		time.Sleep(time.Nanosecond)
		if reply := r.peer.read("reply"); reply["request_id"] != float64(5) || reply["result"] != "not_ready" || reply["reason"] != "training_voice_unavailable" {
			t.Fatalf("setup timeout reply: %v", reply)
		}
		r.peer.read("status")
		heartbeat(r.peer)
	})
}

func TestTrainingPendingRestartEndDuringSetup(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		r := newRestartFixture(t)
		defer r.close(t)
		r.blockSetup.Store(true)
		r.startPending(t)
		r.release()
		restartWait(t, r.setupEntered)
		r.peer.send(object{"type": "end", "request_id": 6, "operation_id": nil})
		if reply := r.peer.read("reply"); reply["request_id"] != float64(5) || reply["result"] != "not_ready" || reply["reason"] != "operation_ended" {
			t.Fatalf("pending Start reply: %v", reply)
		}
		r.peer.reply(6)
		r.peer.status(nil, false, false)
		close(r.setupRelease)
		synctest.Wait()
		heartbeat(r.peer)
	})
}

func TestSharedTrainingOwnerDetachDuringSetup(t *testing.T) {
	for _, pending := range []bool{true, false} {
		name := "acknowledged"
		if pending {
			name = "pending"
		}
		t.Run(name, func(t *testing.T) {
			synctest.Test(t, func(t *testing.T) {
				ctx, cancel := context.WithCancel(context.Background())
				defer cancel()
				server, client := net.Pipe()
				defer client.Close()
				s := &voiceService{
					ctx: ctx, config: serviceConfig{mode: "training"},
					peers: make(map[*voiceAttachment]struct{}), retiring: make(map[*voiceAttachment]struct{}),
				}
				p := &voiceAttachment{
					attachment: &attachment{shared: true, voiceHandoff: true, hello: true, session: &s.state, send: func(object) error { return nil }},
					conn:       server, epoch: &deliveryEpoch{}, out: make(chan deliveryItem, 4),
				}
				opCtx, stop := context.WithCancel(ctx)
				op := &voiceOperation{origin: p, ctx: opCtx, cancel: stop, pendingRoleStart: pending}
				if pending {
					op.setupCtx, op.stopSetup = context.WithCancel(opCtx)
					op.roleSetup = true
				} else {
					op.provider = &restartProvider{&responderProvider{}}
				}
				s.current, s.operation = p, op
				s.peers[p] = struct{}{}
				s.detach(p)
				if pending {
					if s.operation != nil || opCtx.Err() == nil {
						t.Fatal("pending setup survived the owner disconnect")
					}
					role := &closingTrainingRole{closed: make(chan struct{})}
					s.roleAcquired(roleAcquired{op: op, role: role})
					restartWait(t, role.closed)
					provider := &retiredSetupProvider{closed: make(chan struct{})}
					s.setupFinished(setupResult{operation: op, provider: provider})
					restartWait(t, provider.closed)
					if s.operation != nil {
						t.Fatal("late role resurrected the canceled operation")
					}
				} else if s.operation != op || opCtx.Err() != nil || !s.voicePaused {
					t.Fatal("acknowledged handoff operation did not remain paused")
				}
				s.end()
				s.workers.Wait()
			})
		})
	}
}

func TestSharedTrainingStartReplyAdmission(t *testing.T) {
	for _, tc := range []struct {
		name  string
		slots int
	}{{"reply blocked", 0}, {"reply admitted", 1}, {"reply and status admitted", 2}} {
		t.Run(tc.name, func(t *testing.T) {
			synctest.Test(t, func(t *testing.T) {
				ctx, cancel := context.WithCancel(context.Background())
				defer cancel()
				server, client := net.Pipe()
				defer client.Close()
				s := &voiceService{ctx: ctx, config: serviceConfig{mode: "training"},
					peers: make(map[*voiceAttachment]struct{}), retiring: make(map[*voiceAttachment]struct{})}
				p := &voiceAttachment{attachment: &attachment{shared: true, voiceHandoff: true, hello: true, session: &s.state},
					conn: server, epoch: &deliveryEpoch{}, out: make(chan deliveryItem, tc.slots)}
				p.send = func(m object) error { return p.enqueue(deliveryItem{message: m}) }
				opCtx, stop := context.WithCancel(ctx)
				setupCtx, stopSetup := context.WithTimeout(opCtx, 9*time.Second)
				op := &voiceOperation{origin: p, ctx: opCtx, cancel: stop, setupCtx: setupCtx, stopSetup: stopSetup,
					pendingRoleStart: true, start: command{data: object{"request_id": 5}}, state: conversation{id: "training"}}
				s.current, s.operation = p, op
				s.peers[p] = struct{}{}
				defer func() { s.detach(p); s.end(); s.workers.Wait() }()
				s.setupFinished(setupResult{operation: op, provider: &restartProvider{&responderProvider{}}})
				if tc.slots == 0 {
					if s.current != nil || s.operation != nil || opCtx.Err() == nil {
						t.Fatal("Training Start survived failure to enqueue its reply")
					}
					return
				}
				if reply := (<-p.out).message; reply["type"] != "reply" || reply["result"] != "ok" || reply["request_id"] != 5 {
					t.Fatalf("Start reply = %v", reply)
				}
				if s.operation != op || opCtx.Err() != nil || s.voicePaused != (tc.slots == 1) {
					t.Fatal("acknowledged Training operation lost its handoff state")
				}
			})
		})
	}
}
