package voice

import (
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"math/big"
	"net"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
)

// Only the first connection uses the real Integration TLS adapter. Other
// peers use the existing authorized worker fixture on the same Rio service.
type feedbackPTTListener struct {
	net.Listener
	config *tls.Config
}

func (l *feedbackPTTListener) Accept() (net.Conn, error) {
	socket, err := l.Listener.Accept()
	if err != nil || l.config == nil {
		return socket, err
	}
	paired := tls.Server(socket, l.config)
	l.config = nil
	paired.SetDeadline(time.Now().Add(5 * time.Second))
	var reconnect object
	if err = json.NewDecoder(paired).Decode(&reconnect); err == nil && reconnect["type"] == "reconnect" {
		_, err = fmt.Fprintln(paired, `{"type":"reconnect","status":"ok"}`)
		if err == nil {
			return paired, nil
		}
	}
	paired.Close()
	return nil, fmt.Errorf("fixture reconnect failed: %v", err)
}

func feedbackPTTIdentity(t *testing.T) (*tls.Config, string) {
	pub, key, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	cert := &x509.Certificate{SerialNumber: big.NewInt(1), NotBefore: time.Now().Add(-time.Hour), NotAfter: time.Now().Add(time.Hour), KeyUsage: x509.KeyUsageDigitalSignature, ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth}}
	der, err := x509.CreateCertificate(rand.Reader, cert, cert, pub, key)
	if err != nil {
		t.Fatal(err)
	}
	spki, err := x509.MarshalPKIXPublicKey(pub)
	if err != nil {
		t.Fatal(err)
	}
	pin := sha256.Sum256(spki)
	return &tls.Config{MinVersion: tls.VersionTLS13, Certificates: []tls.Certificate{{Certificate: [][]byte{der}, PrivateKey: key}}, NextProtos: []string{"kiki-rio-pair/1+conversation/1"}}, base64.StdEncoding.EncodeToString(pin[:])
}

// TestFeedbackDesktopPeers coordinates the Windows native worker fixture.
// The control channel sends only loopback addresses and the test TLS pin.
func TestFeedbackDesktopPeers(t *testing.T) {
	port := os.Getenv("KIKI_FEEDBACK_FIXTURE_PORT")
	if port == "" {
		t.Skip("started by feedback_remote_rio")
	}
	conn, err := net.DialTimeout("tcp", "127.0.0.1:"+port, time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	dir := t.TempDir()
	reg, remote := changeFixture(t)
	t.Setenv("KIKI_RIO_MEMORY_SOURCES", reg.Path())
	commits := 1
	for _, name := range []string{"write", "restart", "voice", "recover", "lost", "recoverLost"} {
		if !t.Run(name, func(t *testing.T) {
			listener := privateTaskFixtureListener
			var pin string
			if name == "voice" || name == "lost" {
				config, identity := feedbackPTTIdentity(t)
				pin = identity
				listener = func(ln net.Listener) net.Listener {
					return privateTaskFixtureListener(&feedbackPTTListener{ln, config})
				}
			}
			f := newRealtimeFixtureWithConfig(t, listener, nil, func(c *serviceConfig) {
				c.feedbackDir = dir
				if name == "restart" {
					// Script an ordinary answer, then an explicit report tool call.
					var turns int
					c.textModel = func(_ context.Context, _ textRequest) (object, error) {
						turns++
						if turns == 1 {
							return textTerminal(textAnswer()), nil
						}
						call := feedbackChangeCall()
						call["arguments"] = `{"action":"add","category":"feedback","text":"Panel froze."}`
						return textTerminal(call), nil
					}
				}
			})
			conn.SetDeadline(time.Now().Add(40 * time.Second))
			if _, err := fmt.Fprintln(conn, f.ln.Addr().String()); err != nil {
				t.Fatal(err)
			}
			if pin != "" {
				if _, err := fmt.Fprintln(conn, pin); err != nil {
					t.Fatal(err)
				}
				f.watch(f.peers)
				f.commit(testPCM(17, 41))
				f.provider(f.committed("pilot-1"))
				response := f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("first-1", response["metadata"].(object)["turn"].(string)))
				f.provider(dcsToolTerminal("1", "memory_change", `{"action":"add","category":"feedback","text":"the panel went blank."}`))
				item := f.wsCommand("conversation.item.create")["item"].(object)
				if !strings.Contains(item["output"].(string), memory.Committed) {
					t.Fatal(item)
				}
				next := f.wsCommand("response.create")["response"].(object)
				f.provider(object{"type": "response.created", "response": object{"id": "answer", "metadata": next["metadata"]}})
				f.provider(pilotFinal("pilot-1", "Report the blank panel."))
				f.provider(responsePCM("answer", testPCM(17, 41)))
				f.provider(responsePartDone("answer"))
				terminal := responseTerminal("answer")
				terminal["response"].(object)["output"].([]object)[0]["content"].([]object)[0]["transcript"] = "Saved locally in Primary."
				f.provider(terminal)
			}
			var done [1]byte
			if _, err := io.ReadFull(conn, done[:]); err != nil {
				t.Fatal(err)
			}
			if name == "restart" || pin != "" {
				commits++
			}
			if commits > 1 {
				root := reg.Sources[0].Root
				if memoryGit(t, root, "rev-list", "--count", "main") != fmt.Sprint(commits) || memoryGit(t, remote, "rev-list", "--count", "main") != "1" {
					t.Fatal("unexpected Primary history")
				}
				path := memoryGit(t, root, "diff", "--name-only", "HEAD^", "HEAD")
				note := memoryGit(t, root, "show", "HEAD:"+path)
				want := "the panel went blank."
				if name == "restart" {
					want = "Panel froze."
				}
				if !strings.Contains(note, want) || !strings.HasPrefix(note, feedbackHeader) {
					t.Fatal(note)
				}
			}
		}) {
			return
		}
	}
}
