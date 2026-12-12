package voice

import (
	"context"
	"fmt"
	"io"
	"net"
	"os"
	"testing"
	"time"
)

// TestFeedbackDesktopPeers coordinates the Windows native worker fixture.
// The only information sent to the client process is the loopback address.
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
	for _, name := range []string{"write", "restart"} {
		if !t.Run(name, func(t *testing.T) {
			f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(c *serviceConfig) {
				c.feedbackDir = dir
				if name == "restart" {
					// Script an ordinary answer, then an explicit report tool call.
					var turns int
					c.textModel = func(_ context.Context, _ textRequest) (object, error) {
						turns++
						if turns == 1 {
							return textTerminal(textAnswer()), nil
						}
						call := reportCall()
						call["arguments"] = `{"observation":"Panel froze."}`
						return textTerminal(call), nil
					}
				}
			})
			conn.SetDeadline(time.Now().Add(10 * time.Second))
			if _, err := fmt.Fprintln(conn, f.ln.Addr().String()); err != nil {
				t.Fatal(err)
			}
			var done [1]byte
			if _, err := io.ReadFull(conn, done[:]); err != nil {
				t.Fatal(err)
			}
		}) {
			return
		}
	}
}
