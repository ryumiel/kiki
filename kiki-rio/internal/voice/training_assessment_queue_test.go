package voice

import (
	"context"
	"encoding/json"
	"net"
	"net/http"
	"net/http/httptest"
	"runtime"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
)

type archivedAssessmentReadGate struct {
	net.Conn
	upgraded         <-chan struct{}
	responseRead     func()
	armed            *atomic.Bool
	entered, release chan struct{}
}

func (c archivedAssessmentReadGate) Read(b []byte) (int, error) {
	select {
	case <-c.upgraded:
		c.responseRead()
	default:
	}
	n, err := c.Conn.Read(b)
	if err != nil && c.armed.CompareAndSwap(true, false) {
		close(c.entered)
		<-c.release
	}
	return n, err
}

func TestAssessmentCapacityOneWithActualSocket(t *testing.T) {
	for _, phase := range []string{"retired-buffer-still-occupied", "retired-buffer-worker-drained", "live-full"} {
		t.Run(phase, func(t *testing.T) {
			ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
			defer cancel()
			oldArrived, readReturned, release := make(chan struct{}), make(chan struct{}), make(chan struct{})
			oldUpgraded, oldResponseRead := make(chan struct{}), make(chan struct{})
			markUpgraded := sync.OnceFunc(func() { close(oldUpgraded) })
			markResponseRead := sync.OnceFunc(func() { close(oldResponseRead) })
			releaseRead := sync.OnceFunc(func() { close(release) })
			var arm atomic.Bool
			var accepted, dialed atomic.Int32
			server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				c, err := websocket.Accept(w, r, nil)
				if err != nil {
					return
				}
				defer c.CloseNow()
				num := accepted.Add(1)
				_, raw, err := c.Read(ctx)
				if err != nil {
					return
				}
				var request struct {
					EventID string `json:"event_id"`
				}
				if err := json.Unmarshal(raw, &request); err != nil {
					t.Error(err)
					return
				}
				if num == 1 {
					if request.EventID != "assessment-1" {
						t.Errorf("old request %q", request.EventID)
					}
					close(oldArrived)
					if _, _, err := c.Read(ctx); err == nil {
						t.Error("retired buffered job reached old socket")
					}
					return
				}
				if request.EventID != "assessment-3" {
					t.Errorf("replacement received %q", request.EventID)
					return
				}
				for _, event := range []object{
					{"type": "response.created", "response": object{"id": "new-response", "metadata": object{"request": request.EventID}}},
					{"type": "response.done", "response": object{"id": "new-response", "status": "completed", "metadata": object{"request": request.EventID}, "output": []object{{"type": "function_call", "id": "new-call", "name": "private_assessment", "arguments": `{"summary":"Fresh assessed.","result":"correct"}`}}}},
				} {
					raw, _ := json.Marshal(event)
					if err := c.Write(ctx, websocket.MessageText, raw); err != nil {
						t.Error(err)
						return
					}
				}
			}))
			defer server.Close()
			defer releaseRead()
			transport := &http.Transport{DialContext: func(c context.Context, n, a string) (net.Conn, error) {
				tcp, err := new(net.Dialer).DialContext(c, n, a)
				if err != nil {
					return nil, err
				}
				if dialed.Add(1) == 1 {
					return archivedAssessmentReadGate{
						Conn: tcp, upgraded: oldUpgraded, responseRead: markResponseRead,
						armed: &arm, entered: readReturned, release: release,
					}, nil
				}
				return tcp, nil
			}}
			defer transport.CloseIdleConnections()
			provider := &trainingProvider{scene: newTrainingScene()}
			provider.installAssessor(func(c context.Context) (*websocket.Conn, error) {
				conn, _, err := websocket.Dial(c, "ws"+strings.TrimPrefix(server.URL, "http"), &websocket.DialOptions{HTTPClient: &http.Client{Transport: transport}})
				if err == nil {
					markUpgraded()
				}
				return conn, err
			})
			facts := make(chan providerFact, 4)
			provider.startAssessor(ctx, func(f providerFact) bool { facts <- f; return true })
			op := &voiceOperation{ctx: ctx, provider: provider, state: conversation{id: "training"}}
			peer := &voiceAttachment{epoch: &deliveryEpoch{}, out: make(chan deliveryItem, 1)}
			service := &voiceService{operation: op, current: peer, fences: make(map[*deliveryEpoch]*voiceAttachment)}
			begin := func(turn uint64) {
				service.startTrainingAssessment(op, provider, trainingInput{Operation: op, Peer: peer, Epoch: peer.epoch, Turn: turn, Text: "Radio request"})
			}
			begin(1)
			waitSignal(t, ctx, oldArrived)
			// The first post-upgrade client read belongs to assessment-1.
			// Wait for its entry so cancellation cannot win before Read.
			waitSignal(t, ctx, oldResponseRead)
			begin(2)
			if !hasQueuedAssessment(provider) {
				t.Fatal("old pending slot not held")
			}
			if phase != "live-full" {
				arm.Store(true)
				if err := service.revokeDelivery(peer); err != nil {
					t.Fatal(err)
				}
				waitSignal(t, ctx, readReturned)
				if phase == "retired-buffer-worker-drained" {
					releaseRead()
					for hasQueuedAssessment(provider) && ctx.Err() == nil {
						runtime.Gosched()
					}
					if ctx.Err() != nil {
						t.Fatal("worker did not drain retired slot")
					}
				}
			}
			begin(3)
			if phase == "live-full" {
				if op.assessmentPending == nil || op.assessmentPending.result != "unavailable" || accepted.Load() != 1 {
					t.Fatal("live full slot was replaced")
				}
				t.Log("live full control: fresh result=unavailable, sockets=1")
				cancel()
				return
			}
			if op.assessmentPending != nil {
				t.Fatalf("RED: first fresh turn=%d result=%s; real sockets=%d", op.assessmentPending.job.input.Turn, op.assessmentPending.result, accepted.Load())
			}
			releaseRead()
			select {
			case got := <-facts:
				if got.assessment.job.input.Turn != 3 || got.assessment.result != "correct" || accepted.Load() != 2 {
					t.Fatal(got)
				}
				t.Log("fresh turn=3 result=correct; real sockets=2; retired slot skipped")
			case <-ctx.Done():
				t.Fatal("no fresh assessment")
			}
		})
	}
}

func hasQueuedAssessment(provider *trainingProvider) bool {
	provider.assessor.mu.Lock()
	defer provider.assessor.mu.Unlock()
	return provider.assessor.pending != nil
}
