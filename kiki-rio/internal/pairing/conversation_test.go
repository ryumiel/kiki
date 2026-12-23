package pairing

import (
	"context"
	"crypto/ed25519"
	"encoding/json"
	"errors"
	"github.com/ryumiel/kiki/kiki-rio/internal/voicetest"
	"net"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/rioapp"
	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

type conversationListeners struct {
	closed   chan struct{}
	accepted chan net.Conn
	local    *protectedListener
	claimed  chan struct{}
}

type observedClaim struct {
	*installationConn
	claimed chan struct{}
}

func (c observedClaim) ClaimPairingAttachment() bool {
	if !c.installationConn.ClaimPairingAttachment() {
		return false
	}
	select {
	case c.claimed <- struct{}{}:
	default:
	}
	return true
}

func (l conversationListeners) Accept() (net.Conn, error) {
	select {
	case conn := <-l.accepted:
		if l.claimed != nil {
			return observedClaim{conn.(*installationConn), l.claimed}, nil
		}
		return conn, nil
	case <-l.closed:
		return nil, net.ErrClosed
	}
}

func (l conversationListeners) Addr() net.Addr { return l.local.Addr() }
func (l conversationListeners) Close() error {
	close(l.closed)
	return l.local.Close()
}

func (l conversationListeners) watch(ingress *protectedListener) {
	for {
		conn, err := ingress.Accept()
		if err != nil {
			return
		}
		select {
		case l.accepted <- conn:
		case <-l.closed:
			conn.Close()
			return
		}
	}
}

func newConversationIngress(t *testing.T, host *Host) *protectedListener {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	ingress := host.Protect(ln, func(next func() string) string { return next() })
	t.Cleanup(func() { ingress.Close() })
	return ingress
}

func serveConversationFixture(t *testing.T, ctx context.Context, host *Host, lifecycle voice.Lifecycle) (conversationListeners, func()) {
	return serveObservedConversation(t, ctx, host, lifecycle, nil)
}
func serveObservedConversation(t *testing.T, ctx context.Context, host *Host, lifecycle voice.Lifecycle, claimed chan struct{}) (conversationListeners, func()) {
	t.Helper()
	ctx, cancel := context.WithCancel(ctx)
	listeners := conversationListeners{make(chan struct{}), make(chan net.Conn), newConversationIngress(t, host), claimed}
	go listeners.watch(listeners.local)
	done := make(chan error, 1)
	go func() { done <- rioapp.ServeManaged(ctx, listeners, voice.DeterministicReply, lifecycle) }()
	stopped := false
	stop := func() {
		if stopped {
			return
		}
		stopped = true
		cancel()
		select {
		case err := <-done:
			if err != nil {
				t.Error(err)
			}
		case <-time.After(2 * time.Second):
			t.Error("conversation service did not stop")
		}
	}
	t.Cleanup(stop)
	return listeners, stop
}

type protectedConversationPeer struct {
	t      *testing.T
	conn   net.Conn
	reader *voicetest.Peer
}

func connectConversationFixture(t *testing.T, ctx context.Context, ingress *protectedListener, pin [32]byte, req request, protocols ...string) (protectedConversationPeer, string, error) {
	t.Helper()
	conn, err := dialPinned(ctx, ingress.Addr().String(), pin, protocols...)
	if err != nil {
		return protectedConversationPeer{}, "", err
	}
	if !deviceAware(conn.ConnectionState().NegotiatedProtocol) {
		req.DeviceID = nil
	}
	reader, err := exchange(ctx, conn, req, ErrCredentialRejected)
	if err != nil {
		conn.Close()
		return protectedConversationPeer{}, "", err
	}
	t.Cleanup(func() { conn.Close() })
	if reader.Buffered() != 0 {
		t.Fatal("unexpected bytes before upgrade")
	}
	return protectedConversationPeer{t, conn, voicetest.Upgrade(t, conn)}, conn.ConnectionState().NegotiatedProtocol, nil
}

func (p protectedConversationPeer) send(message map[string]any) {
	p.t.Helper()
	if err := p.reader.Encode(message); err != nil {
		p.t.Fatal(err)
	}
}

func (p protectedConversationPeer) read(kind string) map[string]any {
	p.t.Helper()
	line, err := p.reader.Message()
	if err != nil {
		p.t.Fatal(err)
	}
	var message map[string]any
	if err := json.Unmarshal(line, &message); err != nil || message["type"] != kind {
		p.t.Fatalf("expected %s, got %s (%v)", kind, line, err)
	}
	return message
}

func (p protectedConversationPeer) hello() {
	p.t.Helper()
	p.send(map[string]any{"type": "hello", "request_id": 1, "version": 4})
	p.read("hello_reply")
	p.read("status")
}

func (p protectedConversationPeer) heartbeat() {
	p.t.Helper()
	p.send(map[string]any{"type": "heartbeat"})
	p.read("heartbeat")
}

func expectRetiredConversationPeer(t *testing.T, peer protectedConversationPeer, retired []<-chan struct{}) {
	t.Helper()
	if len(retired) != 1 {
		t.Fatalf("expected one claimed attachment retirement, got %d", len(retired))
	}
	select {
	case <-retired[0]:
	case <-time.After(2 * time.Second):
		t.Fatal("application did not retire the connection")
	}
	if err := peer.conn.SetReadDeadline(time.Now().Add(time.Second)); err != nil {
		t.Fatal(err)
	}
	if line, err := peer.reader.Message(); err == nil {
		t.Fatalf("retired connection received %s", line)
	} else if timeout, ok := err.(net.Error); ok && timeout.Timeout() {
		t.Fatal("retired connection remained open")
	}
}

func TestProtectedSharedConversationIngressAndRevocation(t *testing.T) {
	host, localCredential, lanCredential := managementFixture(t)
	cert, pin, err := hostCertificate(make([]byte, ed25519.SeedSize))
	if err != nil {
		t.Fatal(err)
	}
	host.tls, host.pin = hostTLSConfig(cert), pin
	ctx, cancel := context.WithTimeout(context.Background(), 12*time.Second)
	defer cancel()

	admissions := make(chan struct{}, 2)
	listeners, stop := serveConversationFixture(t, ctx, host, voice.Lifecycle{
		Admit: func(_ net.Conn, reply func() error) (func(), error) {
			admissions <- struct{}{}
			return nil, reply()
		},
	})
	connect := func(ingress *protectedListener, credential request) protectedConversationPeer {
		t.Helper()
		p, protocol, err := connectConversationFixture(t, ctx, ingress, pin, credential, deviceConversationProtocol, devicePairProtocol)
		if err != nil || protocol != deviceConversationProtocol {
			t.Fatalf("unexpected protected connect: %s, %v", protocol, err)
		}
		p.hello()
		return p
	}
	local := connect(listeners.local, localCredential)
	initial := local.read("conversation_snapshot")
	local.read("conversation_ready")
	<-admissions

	lan := newConversationIngress(t, host)
	go listeners.watch(lan)
	remote := connect(lan, lanCredential)
	if m := remote.read("conversation_snapshot"); m["conversation_id"] != initial["conversation_id"] {
		t.Fatal(m)
	}
	remote.read("conversation_ready")
	<-admissions

	expectRetiredConversationPeer(t, remote, lan.Retire())
	local.heartbeat()
	lan = newConversationIngress(t, host)
	go listeners.watch(lan)
	rejoined := connect(lan, lanCredential)
	if m := rejoined.read("conversation_snapshot"); m["conversation_id"] != initial["conversation_id"] {
		t.Fatal(m)
	}
	rejoined.read("conversation_ready")
	<-admissions

	retired, err := host.Revoke(host.revocationHandle(localCredential.ID, host.store.state.Installations[localCredential.ID].Generation))
	if err != nil {
		t.Fatal(err)
	}
	expectRetiredConversationPeer(t, local, retired)
	rejoined.heartbeat()
	if _, _, err := connectConversationFixture(t, ctx, listeners.local, pin, localCredential, deviceConversationProtocol, devicePairProtocol); !errors.Is(err, ErrCredentialRejected) {
		t.Fatalf("revoked installation reconnected: %v", err)
	}
	stop()

	fresh, _ := serveConversationFixture(t, ctx, host, voice.Lifecycle{})
	p := connect(fresh.local, lanCredential)
	if snapshot := p.read("conversation_snapshot"); snapshot["conversation_id"] == initial["conversation_id"] || snapshot["seq"] != "0" {
		t.Fatalf("new service reused the prior conversation: %v", snapshot)
	}
	p.read("conversation_ready")
}

func TestRevokingNonAdmittingLegacyEnrollmentPreservesItsReplacement(t *testing.T) {
	host, _, _ := managementFixture(t)
	cert, pin, err := hostCertificate(make([]byte, ed25519.SeedSize))
	requireError(t, err, nil)
	host.tls, host.pin = hostTLSConfig(cert), pin
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()

	const label = "Legacy migration fixture"
	old := clientRecord{Installation: [16]byte{7}, Credential: [32]byte{8}}
	device := base64url.EncodeToString(make([]byte, 16))
	oldRequest := old.request("reconnect")
	oldRequest.DeviceID = &device
	code := fixtureVerifier("legacy invitation")
	sequence, err := host.store.issue(code)
	requireError(t, err, nil)
	requireError(t, host.store.redeem(sequence, code, oldRequest.ID, installation{
		DeviceName: label, AppName: label, Verifier: proof("installation", old.Credential[:]),
	}), nil)
	listeners, _ := serveConversationFixture(t, ctx, host, voice.Lifecycle{})
	list := func() []string {
		t.Helper()
		records, err := host.Installations()
		requireError(t, err, nil)
		var handles []string
		for _, record := range records {
			if record.Device == label && record.App == label {
				handles = append(handles, record.ID)
			}
		}
		return handles
	}
	legacyHandles := list()
	if len(legacyHandles) != 1 {
		t.Fatal("legacy enrollment is missing from the management list")
	}
	legacyHandle := legacyHandles[0]
	_, _, err = connectConversationFixture(t, ctx, listeners.local, pin, oldRequest, deviceConversationProtocol)
	requireError(t, err, ErrReenrollmentRequired)

	freshCode, err := host.IssueCode()
	requireError(t, err, nil)
	shortCode, err := normalizeShortCode(freshCode)
	requireError(t, err, nil)
	defer clear(shortCode)
	enrollment, _, err := proveShortHost(ctx, listeners.local.Addr().String(), shortCode)
	requireError(t, err, nil)
	defer enrollment.Close()
	fresh := clientRecord{Installation: [16]byte{9}, Credential: [32]byte{10}}
	enroll := fresh.request("enroll")
	enroll.Device, enroll.App, enroll.DeviceID = label, label, &device
	_, err = exchange(ctx, enrollment, enroll, ErrInvalidCode)
	requireError(t, err, nil)
	freshRequest := fresh.request("reconnect")
	freshRequest.DeviceID = &device
	connectFresh := func() protectedConversationPeer {
		t.Helper()
		p, _, err := connectConversationFixture(t, ctx, listeners.local, pin, freshRequest, deviceConversationProtocol)
		requireError(t, err, nil)
		p.hello()
		p.read("conversation_snapshot")
		p.read("conversation_ready")
		return p
	}
	live := connectFresh()
	if handles := list(); len(handles) != 2 {
		t.Fatal("re-enrollment did not preserve the independently managed legacy row")
	}

	retired, err := host.Revoke(legacyHandle)
	requireError(t, err, nil)
	if len(retired) != 0 {
		t.Fatal("revoking a non-admitting enrollment retired an attachment")
	}
	if handles := list(); len(handles) != 1 || handles[0] == legacyHandle {
		t.Fatal("revocation did not remove only the legacy row")
	}
	live.heartbeat()
	connectFresh().heartbeat()
	_, _, err = connectConversationFixture(t, ctx, listeners.local, pin, oldRequest, deviceConversationProtocol)
	requireError(t, err, ErrCredentialRejected)
	_, err = host.Revoke(legacyHandle)
	requireError(t, err, ErrInstallationNotFound)
	live.heartbeat()
}

func TestProtectedConversationALPNPrefersDeviceAwareModes(t *testing.T) {
	for _, trial := range []struct {
		name           string
		clientProtocol []string
		want           string
	}{
		{name: "legacy only", clientProtocol: []string{conversationProtocol, pairProtocol}},
		{name: "device pairing", clientProtocol: []string{conversationProtocol, devicePairProtocol}, want: devicePairProtocol},
		{name: "device shared", clientProtocol: []string{pairProtocol, devicePairProtocol, deviceConversationProtocol}, want: deviceConversationProtocol},
	} {
		t.Run(trial.name, func(t *testing.T) {
			host, client, _ := managementFixture(t)
			cert, pin, err := hostCertificate(make([]byte, ed25519.SeedSize))
			if err != nil {
				t.Fatal(err)
			}
			host.tls = hostTLSConfig(cert)
			ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
			defer cancel()
			listeners, _ := serveConversationFixture(t, ctx, host, voice.Lifecycle{})
			p, protocol, err := connectConversationFixture(t, ctx, listeners.local, pin, client, trial.clientProtocol...)
			if trial.want == "" {
				requireError(t, err, ErrCredentialRejected)
				return
			}
			if err != nil || protocol != trial.want {
				t.Fatalf("unexpected pairing protocol: %s, %v", protocol, err)
			}
			p.hello()
			if protocol == deviceConversationProtocol {
				p.read("conversation_snapshot")
				p.read("conversation_ready")
			}
			p.heartbeat()
		})
	}
}
