package lifecycle

import (
	"bufio"
	"fmt"
	"net"
	"strings"
	"testing"
)

func TestMemoryStartupReport(t *testing.T) {
	s := &service{state: "ready", instance: "123456789abcdeffedcba98765432100", address: "127.0.0.1:1234", config: Config{Provider: "deterministic", Listen: "127.0.0.1:0"}}
	read := func(instance string) []memoryReport {
		t.Helper()
		a, b := net.Pipe()
		defer b.Close()
		go func() {
			defer a.Close()
			if s.handle(a) {
				t.Error("report acquired Stop ownership")
			}
		}()
		r := bufio.NewReaderSize(b, maxFrame)
		if _, err := query(b, r); err != nil {
			t.Fatal(err)
		}
		if err := writeFrame(b, request{Type: "memorystartup", Version: wireVersion, Instance: instance}); err != nil {
			t.Fatal(err)
		}
		var pages []memoryReport
		for {
			var page memoryReport
			if _, err := readFrame(r, &page); err != nil {
				if instance == s.instance {
					t.Fatal(err)
				}
				return pages
			}
			if page.Type != "memorystartup" || page.Version != 1 || page.Instance != instance || page.Results == nil {
				t.Fatal(page)
			}
			pages = append(pages, page)
			if page.State != "more" {
				return pages
			}
		}
	}
	if got := read(s.instance); got[0].State != "pending" {
		t.Fatal(got)
	}
	s.recordMemoryStartup(map[string]string{"guide": "sync_failed", "notes": "unavailable", "other": "private Git error"})
	s.recordMemoryStartup(map[string]string{"reloaded": "pulled"})
	if got := read(strings.Repeat("0", 32)); len(got) != 0 {
		t.Fatal("wrong process", got)
	}
	for range 2 {
		page := read(s.instance)[0]
		if page.State != "complete" || len(page.Results) != 3 || page.Results[0] != (memoryOutcome{"guide", "sync_failed"}) ||
			page.Results[1] != (memoryOutcome{"notes", "unavailable"}) || page.Results[2].Code != "unavailable" {
			t.Fatal(page)
		}
	}
	s = &service{state: "ready", instance: strings.Repeat("a", 32), address: s.address, config: s.config}
	many := map[string]string{}
	for i := range 513 {
		many[fmt.Sprintf("%064d", i)] = "origin_unavailable"
	}
	s.recordMemoryStartup(many)
	got := read(s.instance)
	if len(got) != 2 || len(got[0].Results) != 512 || len(got[1].Results) != 1 || got[1].State != "complete" {
		t.Fatal("incomplete report")
	}
}
