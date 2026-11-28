package lifecycle

import (
	"bufio"
	"context"
	"errors"
	"strings"
	"testing"
)

func TestControlRequestFraming(t *testing.T) {
	for _, input := range []string{
		"{\"type\":\"status\",\"Version\":1}\n",
		"{\"type\":\"status\",\"version\":2,\"version\":1}\n",
		"{\"type\":\"status\",\"version\":1,\"revision\":null}\n",
		"{\"type\":\"status\",\"version\":1} {}\n",
		"{\"type\":\"status\",\"version\":1,\"extra\":true}\n",
		strings.Repeat(" ", maxFrame) + "\n",
	} {
		var parsed request
		reader := bufio.NewReaderSize(strings.NewReader(input), maxFrame)
		if _, err := readFrame(reader, &parsed); err == nil {
			t.Fatalf("accepted malformed control request of size %d", len(input))
		}
	}
}

func TestShutdownFenceStopsNewHello(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	s := service{state: "ready", instance: "current", cancel: cancel}
	preview := s.snapshot()
	req := request{Instance: preview.Instance, Revision: preview.Revision}
	if !s.acceptStop(nil, preview, req) || ctx.Err() == nil {
		t.Fatal("valid preview did not fence service shutdown")
	}
	if err := s.join(func() error { t.Error("sent hello after Stop"); return nil }); !errors.Is(err, errNotReady) {
		t.Fatalf("unexpected hello result after Stop: %v", err)
	}
	if got := s.snapshot(); got.State != "stopping" || got.Address != "" || got.Clients != nil {
		t.Fatalf("retiring service returned readiness or an actionable roster: %#v", got)
	}
}
