//go:build windows

package voice

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"net"
	"os"
	"path/filepath"
	"slices"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
	"golang.org/x/sys/windows"
)

func TestProtectedSavedProgramListenerRetirementOrdersWriter(t *testing.T) {
	for _, policy := range []string{"always", "never", "inherit"} {
		for _, order := range []string{"close_first", "retire_first", "unrelated_first", "writer_first", "writer_first_unknown"} {
			t.Run(policy+"/"+order, func(t *testing.T) {
				host := protectedGeneralHost(t)
				originProfile := protectedGeneralProfile(t)
				providerProfile := protectedGeneralProfile(t)
				ctx, cancel := context.WithTimeout(context.Background(), 8*time.Second)
				t.Cleanup(cancel)
				newListener := func() net.Listener {
					t.Helper()
					listener, err := net.Listen("tcp", "127.0.0.1:0")
					if err != nil {
						t.Fatal(err)
					}
					protected := host.Protect(listener, func(admit func() string) string { return admit() })
					t.Cleanup(func() { _ = protected.Close() })
					return protected
				}
				connect := func(listener net.Listener, profile pairing.Profile) (*voiceAttachment, net.Conn) {
					t.Helper()
					type admission struct {
						conn net.Conn
						err  error
					}
					admissions := make(chan admission)
					go func() {
						conn, err := listener.Accept()
						select {
						case admissions <- admission{conn, err}:
						case <-ctx.Done():
							if conn != nil {
								_ = conn.Close()
							}
						}
					}()
					code, err := host.IssueCode()
					if err != nil || profile.Enroll(ctx, listener.Addr().String(), code, "Synthetic device", "Saved-program fixture") != nil {
						t.Fatal("could not enroll protected fixture")
					}
					client, err := profile.ConnectSharedConversation(ctx)
					if err != nil {
						t.Fatal(err)
					}
					t.Cleanup(func() { _ = client.Close() })
					var conn net.Conn
					select {
					case accepted := <-admissions:
						if accepted.err != nil {
							t.Fatal(accepted.err)
						}
						conn = accepted.conn
					case <-ctx.Done():
						t.Fatal("protected attachment did not connect")
					}
					lifecycle := conn.(interface {
						ClaimPairingAttachment() bool
						PairingAttachmentRetired()
					})
					if !lifecycle.ClaimPairingAttachment() {
						t.Fatal("could not claim protected fixture attachment")
					}
					t.Cleanup(func() {
						_ = conn.Close()
						lifecycle.PairingAttachmentRetired()
					})
					device, revoked := conn.(capabilityPairing).PairingCapabilityEnrollment()
					p := &voiceAttachment{
						attachment: &attachment{hello: true}, conn: conn, epoch: &deliveryEpoch{},
						out: make(chan deliveryItem, 1), capabilityNegotiated: true, capabilityProvider: newConversationID(),
						capabilityEnrollment: capabilityEnrollment{device: device, revoked: revoked},
					}
					p.programAuthority.Store(true)
					return p, client
				}
				originListener, providerListener := newListener(), newListener()
				origin, _ := connect(originListener, originProfile)
				provider, providerClient := connect(providerListener, providerProfile)
				op := &voiceOperation{ctx: ctx}
				s := &voiceService{
					ctx: ctx, events: make(chan any, 2), current: origin,
					peers: map[*voiceAttachment]struct{}{origin: {}, provider: {}},
				}
				s.shared.Open()
				publication := &capabilityPublication{peer: provider, revision: newConversationID()}
				provider.publication = publication
				definition := object{
					"id": "test_program", "readOnly": false, "saved_program": object{"confirmation": policy, "success": "started"},
					"tool": object{"parameters": object{"properties": object{}, "required": []any{}}},
				}
				authorization := &capabilityAuthorization{origin: origin, operation: op, epoch: origin.epoch, expires: time.Now().Add(time.Minute)}
				if policy == "inherit" {
					expected, err := origin.conn.(confirmationSettings).CommandConfirmationDefault(nil)
					if err != nil || !expected {
						t.Fatalf("expected inherited confirmation enabled: %t, %v", expected, err)
					}
					claimant := origin.conn.(confirmationWriteClaim)
					authorization.claimWithPolicy = func(claim func() bool) bool {
						return claimant.ClaimCommandConfirmationDefault(expected, claim)
					}
				}
				var outcomes []string
				if !s.invokeDeviceCapability(capabilitySelection{publication, definition}, s.shared.ID(), newConversationID(), object{},
					func(result, _ string, _ object) { outcomes = append(outcomes, result) }, authorization) {
					t.Fatal("could not queue a fixture invoke")
				}
				call := s.capabilityCalls["1"]
				defer call.timer.Stop()
				retire := func(listener net.Listener) {
					t.Helper()
					if len(listener.(interface{ Retire() []<-chan struct{} }).Retire()) != 1 {
						t.Fatal("expected one claimed connection to retire")
					}
				}
				switch order {
				case "close_first":
					if err := originListener.Close(); err != nil {
						t.Fatal(err)
					}
					if pairingRevoked(origin.conn) {
						t.Fatal("close-first must precede the per-connection retirement flag")
					}
				case "retire_first":
					retire(originListener)
				case "unrelated_first":
					unrelated := newListener()
					unrelated.(interface{ Retire() []<-chan struct{} }).Retire()
				}
				if !origin.capabilityEnrollment.active() || !provider.capabilityEnrollment.active() ||
					!origin.programAuthority.Load() || origin.epoch.revoked.Load() || pairingRevoked(provider.conn) {
					t.Fatal("fixture must isolate the listener fence from enrollment, epoch, and provider")
				}
				writerFirst := order == "writer_first" || order == "writer_first_unknown"
				var client peer
				if writerFirst {
					conn := provider.conn
					writing, resume := make(chan struct{}), make(chan struct{})
					writer := &savedProgramWriterConn{Conn: conn, write: func(data []byte) (int, error) {
						if !bytes.Contains(data, []byte("capability_invoke")) {
							return conn.Write(data)
						}
						close(writing)
						select {
						case <-resume:
							return conn.Write(data)
						case <-ctx.Done():
							return 0, ctx.Err()
						}
					}}
					provider.conn = struct {
						*savedProgramWriterConn
						protectedAttachment
					}{writer, conn.(protectedAttachment)}
					client = deliveryPeer(t, provider, providerClient)
					close(provider.out)
					done := make(chan error, 1)
					go func() { done <- s.writeDelivery(provider) }()
					waitForFrontendSignal(t, writing, "writer did not reach transport after claiming")
					retire(originListener)
					close(resume)
					select {
					case err := <-done:
						if err != nil {
							t.Fatal(err)
						}
					case <-ctx.Done():
						t.Fatal("provider writer did not stop")
					}
				} else {
					client = deliveryPeer(t, provider, providerClient)
					close(provider.out)
					if err := s.writeDelivery(provider); err != nil {
						t.Fatal(err)
					}
				}
				if order == "close_first" || order == "retire_first" {
					if call.state.Load() != capabilityQueued {
						t.Fatal("writer claimed a call after the origin listener closed")
					}
					select {
					case event := <-s.events:
						if event != (capabilityExpired{call.id}) {
							t.Fatal(event)
						}
					default:
						t.Fatal("no settlement for the skipped write")
					}
					s.retireCapability(call, true)
					if !slices.Equal(outcomes, []string{"rejected"}) || len(s.capabilityCalls) != 0 {
						t.Fatalf("unexpected skipped-write settlement: %v", outcomes)
					}
					return
				}
				if err := providerClient.SetReadDeadline(time.Now().Add(time.Second)); err != nil {
					t.Fatal(err)
				}
				wire, err := client.readRaw()
				var frame object
				if err != nil || json.Unmarshal(wire, &frame) != nil || frame["type"] != "capability_invoke" ||
					frame["call_id"] != call.id || frame["provider_id"] != provider.capabilityProvider ||
					frame["publication_id"] != publication.revision || frame["read_only"] != false {
					t.Fatalf("unexpected invoke %s: %v", wire, err)
				}
				result := command{data: object{
					"call_id": call.id, "conversation_id": s.shared.ID(), "provider_id": provider.capabilityProvider,
					"publication_id": publication.revision, "result": "executed", "output": object{"status": "started"},
				}}
				want := "executed"
				if order == "writer_first_unknown" {
					want = "unknown"
					s.retireCapability(call, true)
				}
				s.receiveCapabilityResult(origin, result)
				s.receiveCapabilityResult(provider, result)
				s.receiveCapabilityResult(provider, result)
				if !slices.Equal(outcomes, []string{want}) || len(s.capabilityCalls) != 0 || s.nextCapabilityCall != 1 {
					t.Fatalf("outcomes=%v pending=%d calls=%d", outcomes, len(s.capabilityCalls), s.nextCapabilityCall)
				}
			})
		}
	}
}

func TestVoiceSocketProtected(t *testing.T) {
	host := protectedGeneralHost(t)
	client := protectedGeneralProfile(t)
	f := newRealtimeFixtureWithConfig(t, func(raw net.Listener) net.Listener {
		return host.Protect(raw, func(admit func() string) string { return admit() })
	}, nil, nil)
	code, err := host.IssueCode()
	if err != nil {
		t.Fatal(err)
	}
	if err := client.Enroll(f.ctx, f.ln.Addr().String(), code, "Voice socket", "Synthetic client"); err != nil {
		t.Fatal(err)
	}
	for _, shared := range []bool{false, true} {
		connect := client.Connect
		if shared {
			connect = client.ConnectSharedConversation
		}
		conn, err := connect(f.ctx)
		if err != nil {
			t.Fatal(err)
		}
		p := upgradePeer(t, conn)
		if shared {
			h := socketHello(p, voiceHandoffFeature, "unknown/1")
			if features, ok := h["optional_features"].([]any); !ok || len(features) != 1 || features[0] != voiceHandoffFeature {
				t.Fatal(h)
			}
		} else {
			socketHello(p)
		}
		p.status(nil, false, false)
		if shared {
			snapshot := p.read("conversation_snapshot")
			expectSharedFrame(p, "conversation_ready", snapshot, "0")
			p.read(voiceStateType)
		}
		heartbeat(p)
		p.c.Close()
	}
	select {
	case <-f.peers:
		t.Fatal("hello started provider setup")
	default:
	}
}

func TestProtectedManagedGeneralAdapters(t *testing.T) {
	for _, provider := range []string{"openai", "grok"} {
		t.Run(provider, func(t *testing.T) {
			host := protectedGeneralHost(t)
			client := protectedGeneralProfile(t)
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
				f = newGrokFixtureWithListener(t, nil, nil, wrap, lifecycle)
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
				openAI.expectEffectiveUpdate()
				openAI.confirm()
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
			if !bytes.Equal(outputBytes(t, audio), output) {
				t.Fatal("unexpected Voice v4 output PCM over the protected stream")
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

func protectedGeneralProfile(t *testing.T) pairing.Profile {
	t.Helper()
	root, err := windows.KnownFolderPath(windows.FOLDERID_LocalAppData, 0)
	if err != nil {
		t.Fatal(err)
	}
	var nonce [8]byte
	if _, err := rand.Read(nonce[:]); err != nil {
		t.Fatal(err)
	}
	name := "fixture-general-" + hex.EncodeToString(nonce[:])
	t.Cleanup(func() {
		if err := os.RemoveAll(filepath.Join(root, "KikiRioPairing", name)); err != nil {
			t.Error(err)
		}
	})
	profile, err := pairing.OpenProfile(name)
	if err != nil {
		t.Fatal(err)
	}
	return profile
}

func protectedGeneralHost(t *testing.T) *pairing.Host {
	t.Helper()
	host, err := pairing.OpenHost(protectedGeneralProfile(t))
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
