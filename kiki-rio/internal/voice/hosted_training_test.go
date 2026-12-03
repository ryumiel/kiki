package voice

import (
	"bufio"
	"context"
	"net"
	"testing"
	"time"
)

func TestActivityHostedTrainingKeepsSelectionUntilEnd(t *testing.T) {
	role := &closingTrainingRole{closed: make(chan struct{})}
	composers := make(chan string, 3)
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &sharedFixtureListener{Listener: ln}
	}, nil, func(config *serviceConfig) {
		setup := config.setup
		config.setup = func(ctx context.Context, prompts object) (streamingProvider, error) {
			composers <- "general"
			return setup(ctx, prompts)
		}
		config.hostedTraining = &hostedTraining{
			openRole: func(context.Context) (trainingRoleVoice, error) { return role, nil },
			setup: func(ctx context.Context, prompts object) (streamingProvider, error) {
				if prompts != nil {
					t.Error("General prompts reached the hosted lesson")
				}
				composers <- "fallon"
				return setup(ctx, prompts)
			},
		}
	})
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
	p.read("hello_reply")
	p.read("status")
	conversation := p.read("conversation_snapshot")["conversation_id"]
	p.read("conversation_ready")
	p.read("activity_state")
	p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	p.reply(2)
	p.read("status")
	startVoice := func(id int, target string) {
		t.Helper()
		p.send(object{"type": "start", "request_id": id})
		p.reply(id)
		p.read("status")
		p.read("conversation_event")
		if got := <-composers; got != target {
			t.Fatalf("started %q composer, want %q", got, target)
		}
	}
	selectTraining := func(id int, op, revision string) object {
		p.send(object{"type": activityRequest, "request_id": id, "op": op, "conversation_id": conversation,
			"activity_revision": revision, "activity": "flight_training"})
		p.read("status")
		p.read("conversation_event")
		state := p.read("activity_state")
		if reply := p.read("activity_reply"); reply["result"] != "ok" {
			t.Fatal(reply)
		}
		return state
	}
	startVoice(3, "general")
	if state := selectTraining(4, "start", "0"); state["selection"].(object)["activity"] != "flight_training" {
		t.Fatal(state)
	}
	startVoice(5, "fallon")
	p.send(object{"type": activityRequest, "request_id": 6, "op": "list", "conversation_id": conversation})
	p.read("activity_reply")
	if state := p.read("activity_state"); state["selection"].(object)["activity"] != "flight_training" {
		t.Fatal(state)
	}
	if state := selectTraining(7, "end", "1"); state["selection"] != nil {
		t.Fatal(state)
	}
	select {
	case <-role.closed:
	case <-time.After(time.Second):
		t.Fatal("End did not close the hosted role provider")
	}
	startVoice(8, "general")
}
