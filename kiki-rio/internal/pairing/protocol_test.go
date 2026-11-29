package pairing

import (
	"bufio"
	"errors"
	"strings"
	"testing"
)

func TestPairingFrameRequiresCanonicalKeys(t *testing.T) {
	var reply result
	valid := `{"type":"reconnect","status":"ok"}` + "\n"
	invalid := `{"type":"reconnect","\u017ftatus":"ok"}` + "\n"
	if fields, err := readPairFrame(bufio.NewReader(strings.NewReader(valid)), &reply); err != nil || fields != 2 || reply.Status != "ok" {
		t.Fatal("canonical pairing reply was rejected")
	}
	if _, err := readPairFrame(bufio.NewReader(strings.NewReader(invalid)), &reply); !errors.Is(err, ErrUnavailable) {
		t.Fatal("noncanonical pairing field was accepted")
	}
}
