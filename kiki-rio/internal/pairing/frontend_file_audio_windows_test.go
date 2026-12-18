package pairing

import (
	"bufio"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"os"
	"path/filepath"
	"sync"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/rioapp"
	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

// This subprocess binds only the runner's loopback listener. Its pipe provides
// invitation and test evidence without involving a managed Rio instance.
func TestFrontendFileAudioRio(t *testing.T) {
	root := os.Getenv("KIKI_FILE_AUDIO_RIO_PROFILE")
	if root == "" {
		t.Skip("run only as a child of the Frontend file-audio runner")
	}
	if !filepath.IsAbs(root) || filepath.Base(root) != "rio-profile" {
		t.Fatal("expected an absolute rio-profile directory")
	}
	if err := privateDirectory(root); err != nil {
		t.Fatal(err)
	}
	host, err := OpenHost(Profile{directory: root, name: "fixture-frontend-file-audio"})
	if err != nil {
		t.Fatal(err)
	}
	defer func() {
		if err := host.Close(); err != nil {
			t.Error(err)
		}
	}()

	address := os.Getenv("KIKI_FILE_AUDIO_RIO_LISTEN")
	requested, err := net.ResolveTCPAddr("tcp4", address)
	if err != nil || !requested.IP.Equal(net.IPv4(127, 0, 0, 1)) {
		t.Fatal("expected an explicit IPv4 loopback address")
	}
	listener, err := net.ListenTCP("tcp4", requested)
	if err != nil {
		t.Fatal(err)
	}
	protected := host.Protect(listener, func(admit func() string) string { return admit() })
	defer protected.Close()

	var outputMu sync.Mutex
	encoder := json.NewEncoder(os.Stdout)
	emit := func(message map[string]any) error {
		outputMu.Lock()
		defer outputMu.Unlock()
		return encoder.Encode(message)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	done := make(chan error, 1)
	go func() {
		done <- rioapp.Serve(ctx, protected, func(ctx context.Context, input []byte) ([]byte, error) {
			digest := sha256.Sum256(input)
			err := emit(map[string]any{"event": "rio_commit", "samples": len(input) / 2, "sha256": hex.EncodeToString(digest[:])})
			if err != nil {
				return nil, err
			}
			return voice.DeterministicReply(ctx, input)
		})
	}()
	lines := make(chan string)
	readErr := make(chan error, 1)
	go func() {
		reader := bufio.NewScanner(os.Stdin)
		reader.Buffer(make([]byte, 64), 64)
		for reader.Scan() {
			select {
			case lines <- reader.Text():
			case <-ctx.Done():
				return
			}
		}
		readErr <- reader.Err()
		close(lines)
	}()
	if err := emit(map[string]any{"event": "rio_listening", "address": listener.Addr().String()}); err != nil {
		t.Fatal(err)
	}
	if err := runFileAudioRioPipe(lines, done, host, emit); err != nil {
		t.Fatal(err)
	}
	if err := <-readErr; err != nil {
		t.Fatal(err)
	}
	cancel()
	select {
	case err := <-done:
		if err != nil && !errors.Is(err, context.Canceled) {
			t.Fatal(err)
		}
	case <-time.After(10 * time.Second):
		t.Fatal("protected Rio did not stop after closing its command pipe")
	}
}

func runFileAudioRioPipe(lines <-chan string, done <-chan error, host *Host, emit func(map[string]any) error) error {
	for {
		select {
		case err := <-done:
			return fmt.Errorf("protected Rio exited before its command pipe closed: %v", err)
		case command, open := <-lines:
			if !open {
				return nil
			}
			switch command {
			case "invite":
				code, err := host.IssueCode()
				if err != nil {
					return err
				}
				if err := emit(map[string]any{"event": "rio_invitation", "code": code}); err != nil {
					return err
				}
			case "installations":
				installed, err := host.Installations()
				if err != nil {
					return err
				}
				if err := emit(map[string]any{"event": "rio_installations", "installations": installed}); err != nil {
					return err
				}
			default:
				return errors.New("unknown file-audio Rio command")
			}
		}
	}
}
