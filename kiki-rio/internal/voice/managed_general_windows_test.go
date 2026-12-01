//go:build windows

package voice

import (
	"crypto/rand"
	"encoding/base64"
	"encoding/hex"
	"errors"
	"net"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
	"golang.org/x/sys/windows"
)

func TestProtectedManagedGeneralAdapters(t *testing.T) {
	for _, provider := range []string{"openai", "grok"} {
		t.Run(provider, func(t *testing.T) {
			host, client := protectedGeneralProfiles(t)
			admitted, detached := make(chan struct{}, 2), make(chan struct{}, 2)
			lifecycle := &Lifecycle{
				Admit: func(_ net.Conn, reply func() error) (func(), error) {
					if err := reply(); err != nil {
						return nil, err
					}
					admitted <- struct{}{}
					return func() { detached <- struct{}{} }, nil
				},
			}
			var protected interface{ Retire() []<-chan struct{} }
			wrap := func(raw net.Listener) net.Listener {
				listener := host.Protect(raw, func(admit func() string) string { return admit() })
				protected = listener
				return &fixtureOptionalIngress{Listener: listener, stop: make(chan struct{})}
			}
			var f *realtimeFixture
			var openAI *setupFixture
			if provider == "openai" {
				openAI = newSetupFixture(t, setupFixtureOptions{wrapListener: wrap, lifecycle: lifecycle})
				f = openAI.realtimeFixture
			} else {
				f = newGrokFixtureWithListener(t, generalInstructions, nil, nil, wrap, lifecycle)
			}
			code, err := host.IssueCode()
			if err != nil || client.Enroll(f.ctx, f.ln.Addr().String(), code, "Synthetic device", "Synthetic client") != nil {
				t.Fatal("could not enroll protected fixture client")
			}
			wait := func(ch <-chan struct{}, want string) {
				t.Helper()
				select {
				case <-ch:
				case <-f.ctx.Done():
					t.Fatalf("missing %s", want)
				}
			}
			connect := func() peer {
				t.Helper()
				conn, err := client.Connect(f.ctx)
				if err != nil {
					t.Fatal(err)
				}
				p := connectedPeer(t, conn)
				wait(admitted, "managed admission")
				return p
			}

			first := connect()
			readyPeer(first, nil)
			if openAI != nil {
				openAI.expectCounts(0, 0, 0)
			}
			select {
			case <-f.peers:
				t.Fatal("provider started before explicit General Start")
			default:
			}
			first.send(object{"type": "start", "request_id": 3})
			f.watch(f.peers)
			if openAI != nil {
				openAI.expectEffectiveUpdate(nil)
				openAI.confirm(nil)
			}
			op := first.reply(3)["operation_id"]
			if !operation(op) {
				t.Fatal("explicit Start did not open a General operation")
			}
			first.status(op, false, false)
			input := testPCM(19, 7)
			sendTurn(first, op, 4, 1, input)
			var output []byte
			if openAI != nil {
				token := f.create(input)
				first.reply(5)
				output = testPCM(23, 17)
				f.provider(responseCreated("fixture-reply", token))
				f.provider(responsePCM("fixture-reply", output))
			} else {
				grokRequest(f, input, "fixture-pilot")
				first.reply(5)
				f.provider(object{"type": "response.created", "response": object{"id": "fixture-reply"}})
				output = grokAudio(f, "fixture-reply", 0)
			}
			first.status(op, false, true)
			audio := first.read("output_audio")
			if audio["pcm_base64"] != base64.StdEncoding.EncodeToString(output) {
				t.Fatal("unexpected v3 output PCM over the protected stream")
			}
			f.provider(responsePartDone("fixture-reply"))
			f.provider(responseTerminal("fixture-reply"))
			first.read("output_done")
			first.send(object{"type": "playback", "operation_id": op, "output_id": audio["output_id"],
				"state": "complete", "played_samples": len(output) / 2})
			first.status(op, false, false)
			_ = first.c.Close()
			wait(detached, "managed detach")

			next := connect()
			readyPeer(next, op)
			if openAI != nil {
				openAI.expectCounts(1, 1, 1)
			}

			for _, ack := range protected.Retire() {
				wait(ack, "protected transport retirement")
			}
			wait(detached, "managed detach after retirement")
			if list, err := host.Installations(); err != nil || len(list) != 1 {
				t.Fatal("retiring the protected ingress changed the pairing")
			}
			if err := next.c.SetReadDeadline(time.Now().Add(time.Second)); err == nil {
				if _, err := next.c.Read(make([]byte, 1)); err == nil {
					t.Fatal("retired transport stayed open")
				} else if timeout, ok := err.(net.Error); ok && timeout.Timeout() {
					t.Fatal("retired transport did not close")
				}
			}
		})
	}
}

// Model an optional ingress closing while its voice service stays alive.
// The host lifecycle tests cover the production LAN/local listener fan-in.
type fixtureOptionalIngress struct {
	net.Listener
	stop chan struct{}
}

func (l *fixtureOptionalIngress) Accept() (net.Conn, error) {
	conn, err := l.Listener.Accept()
	if errors.Is(err, net.ErrClosed) {
		<-l.stop
	}
	return conn, err
}

func (l *fixtureOptionalIngress) Close() error {
	close(l.stop)
	return l.Listener.Close()
}

func protectedGeneralProfiles(t *testing.T) (*pairing.Host, pairing.Profile) {
	t.Helper()
	root, err := windows.KnownFolderPath(windows.FOLDERID_LocalAppData, 0)
	if err != nil {
		t.Fatal(err)
	}
	var nonce [8]byte
	if _, err := rand.Read(nonce[:]); err != nil {
		t.Fatal(err)
	}
	prefix := "fixture-general-" + hex.EncodeToString(nonce[:])
	names := []string{prefix + "-host", prefix + "-client"}
	t.Cleanup(func() {
		for _, name := range names {
			if err := os.RemoveAll(filepath.Join(root, "KikiRioPairing", name)); err != nil {
				t.Error(err)
			}
		}
	})
	hostProfile, err := pairing.OpenProfile(names[0])
	if err != nil {
		t.Fatal(err)
	}
	client, err := pairing.OpenProfile(names[1])
	if err != nil {
		t.Fatal(err)
	}
	host, err := pairing.OpenHost(hostProfile)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if err := host.Close(); err != nil {
			t.Error(err)
		}
	})
	return host, client
}
