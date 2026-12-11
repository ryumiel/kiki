package lifecycle

import (
	"bufio"
	"bytes"
	"context"
	"errors"
	"io"
	"net"
	"strings"
	"testing"
	"testing/synctest"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

func TestMalformedStatusCannotAuthorizeReuseOrStop(t *testing.T) {
	valid := `{"type":"status","version":1,"instance":"123456789abcdeffedcba98765432100","state":"ready","address":"127.0.0.1:1","listen":"127.0.0.1:0","provider":"deterministic","roster":"standalone","revision":"1","clients":[{"id":"1","label":"Unpaired"}],"impact":"Stopping Rio ends the conversation for everyone."}` + "\n"
	if _, err := readStatus(bufio.NewReaderSize(strings.NewReader(valid), maxFrame)); err != nil {
		t.Fatal(err)
	}
	for _, revision := range []string{"0", "18446744073709551615"} {
		input := strings.Replace(valid, `"revision":"1"`, `"revision":"`+revision+`"`, 1)
		if _, err := readStatus(bufio.NewReaderSize(strings.NewReader(input), maxFrame)); err != nil {
			t.Fatalf("rejected revision %s: %v", revision, err)
		}
	}
	for _, field := range []struct {
		name  string
		value string
		limit int
	}{
		{"address", "127.0.0.1:1", maxAddressLength},
		{"listen", "127.0.0.1:0", maxAddressLength},
		{"id", "1", 20},
		{"label", "Unpaired", 128},
	} {
		for _, length := range []int{field.limit, field.limit + 1} {
			key := `"` + field.name + `":"`
			input := strings.Replace(valid, key+field.value+`"`, key+strings.Repeat("😀", length)+`"`, 1)
			_, err := readStatus(bufio.NewReaderSize(strings.NewReader(input), maxFrame))
			if (err == nil) != (length == field.limit) {
				t.Fatalf("%s with %d Unicode code points returned %v", field.name, length, err)
			}
		}
	}
	for _, change := range [][2]string{
		{`"version"`, `"ver\u017fion"`},
		{"123456789abcdeffedcba98765432100", "unverified"},
		{`"revision":"1"`, `"revision":"001"`},
		{`"revision":"1"`, `"revision":"-1"`},
		{`"revision":"1"`, `"revision":"18446744073709551616"`},
		{`"standalone"`, `"unavailable"`},
		{`"ready"`, `"stopping"`},
		{`"id":"1"`, `"ID":"1"`},
		{`"id":"1"`, `"id":"1","id":"2"`},
		{`"label":"Unpaired"}`, `"label":"Unpaired"},{"id":"1","label":"Second"}`},
	} {
		input := strings.Replace(valid, change[0], change[1], 1)
		if _, err := readStatus(bufio.NewReaderSize(strings.NewReader(input), maxFrame)); err == nil {
			t.Fatalf("accepted malformed status: %s", input)
		}
	}
}

func TestReadyStatusProtectedGeneralProviders(t *testing.T) {
	for _, tc := range []struct {
		provider, profile string
		want              bool
	}{
		{"deterministic", "", true},
		{"deterministic", "fixture", true},
		{"openai", "", true},
		{"openai", "fixture", true},
		{"grok", "fixture", true},
		{"grok", "", false},
		{"grok", "INVALID", false},
		{"unknown", "fixture", false},
	} {
		t.Run(tc.provider+"/"+tc.profile, func(t *testing.T) {
			s := service{
				instance: "123456789abcdeffedcba98765432100",
				state:    "ready",
				address:  "127.0.0.1:7312",
				config:   Config{Provider: tc.provider, PairingProfile: tc.profile, Listen: "127.0.0.1:0"},
			}
			var frame bytes.Buffer
			if err := writeFrame(&frame, s.snapshot()); err != nil {
				t.Fatal(err)
			}
			status, err := readStatus(bufio.NewReader(&frame))
			if (err == nil) != tc.want || (tc.want && (status.Provider != tc.provider || status.PairingProfile != tc.profile)) {
				t.Fatalf("unexpected provider/profile status result: %v", err)
			}
		})
	}
}

type failureStream struct {
	bytes.Buffer
}

func (s *failureStream) SetDeadline(time.Time) error { return nil }
func (s *failureStream) Close() error                { return nil }

func TestStopWithholdsReceiptOnCleanupFailure(t *testing.T) {
	stream := &failureStream{}
	failure := errors.New("injected native cleanup failure")
	if err := finishStop(stream, "instance", failure); !errors.Is(err, failure) || stream.Len() != 0 {
		t.Fatalf("reported receipt despite cleanup failure: %q, %v", stream.String(), err)
	}
}

func TestControlRequestFraming(t *testing.T) {
	valid := `{"type":"status","version":1}` + "\n"
	var status request
	if _, err := readFrame(bufio.NewReaderSize(strings.NewReader(valid), maxFrame), &status); err != nil || status.Version != wireVersion {
		t.Fatalf("canonical version token returned %#v and %v", status, err)
	}
	for _, input := range []string{
		`{"type":"stop","ver\u017fion":1,"instance":"123456789abcdeffedcba98765432100","revision":"1"}` + "\n",
		"{\"type\":\"status\",\"Version\":1}\n",
		"{\"type\":\"status\",\"version\":2,\"version\":1}\n",
		"{\"type\":\"status\",\"version\":1.0}\n",
		"{\"type\":\"status\",\"version\":1e0}\n",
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
	if s.acceptStop(nil, preview, time.Now().Add(-time.Second), req) {
		t.Fatal("expired preview stopped Rio")
	}
	if !s.acceptStop(nil, preview, time.Now().Add(time.Second), req) || ctx.Err() == nil {
		t.Fatal("valid preview did not fence service shutdown")
	}
	if _, err := s.join(nil, func() error { t.Error("sent hello after Stop"); return nil }); !errors.Is(err, errNotReady) {
		t.Fatalf("unexpected hello result after Stop: %v", err)
	}
	if got := s.snapshot(); got.State != "stopping" || got.Address != "" || got.Clients != nil {
		t.Fatalf("retiring service returned readiness or an actionable roster: %#v", got)
	}
}

func TestManagedVoiceContextRetainsApplicationPolicyUntilRetirement(t *testing.T) {
	signal, stop := context.WithCancel(t.Context())
	defer stop()
	const instructions = "Synthetic managed policy"
	signal = interaction.WithPolicy(signal, interaction.Policy{
		Define: func(interaction.Turn) interaction.Definition {
			return interaction.Definition{Instructions: instructions}
		},
	})
	voice, retire := managedVoiceContext(signal)
	defer retire()
	stop()
	policy := interaction.PolicyFrom(voice)
	if voice.Err() != nil || policy.Define == nil || policy.Define(interaction.Turn{}).Instructions != instructions {
		t.Fatal("service context lost its installed policy or retired before the service fence")
	}
	retire()
	if voice.Err() == nil {
		t.Fatal("service retirement did not cancel the voice context")
	}
}

func TestRosterWaitOnPreviewConnection(t *testing.T) {
	for _, mode := range []string{"before", "after", "withdraw", "timeout", "disconnect", "wrong-instance", "wrong-revision", "missing-preview", "extra-field"} {
		t.Run(mode, func(t *testing.T) {
			synctest.Test(t, func(t *testing.T) {
				s := &service{state: "ready", instance: "123456789abcdeffedcba98765432100", address: "127.0.0.1:1234", config: Config{Provider: "deterministic", Listen: "127.0.0.1:0"}}
				leave, err := s.join(nil, func() error { return nil })
				if err != nil {
					t.Fatal(err)
				}
				a, b := net.Pipe()
				defer b.Close()
				handled := make(chan struct{})
				go func() {
					defer close(handled)
					defer a.Close()
					if s.handle(a) {
						t.Error("roster wait acquired Stop ownership")
					}
				}()
				r := bufio.NewReaderSize(b, maxFrame)
				preview := s.snapshot()
				if mode != "missing-preview" {
					preview, err = query(b, r)
					if err != nil {
						t.Fatal(err)
					}
				}
				req := request{Type: "waitroster", Version: wireVersion, Instance: preview.Instance, Revision: preview.Revision}
				switch mode {
				case "before":
					leave()
				case "wrong-instance":
					req.Instance = strings.Repeat("b", 32)
				case "wrong-revision":
					req.Revision = "2"
				case "extra-field":
					req.ID = "unexpected"
				}
				started := time.Now()
				if err := writeFrame(b, req); err != nil {
					t.Fatal(err)
				}
				synctest.Wait()
				switch mode {
				case "disconnect":
					b.Close()
					<-handled
					if elapsed := time.Since(started); elapsed != 0 {
						t.Fatalf("disconnected observer held control worker for %s", elapsed)
					}
					return
				case "after", "withdraw", "timeout":
					if s.rosterChanged == nil {
						t.Fatal("missing subscription for current preview")
					}
					switch mode {
					case "after":
						leave()
					case "withdraw":
						s.withdraw()
					}
				}
				if mode == "before" || mode == "after" {
					got, err := readStatus(r)
					if err != nil || got.Instance != preview.Instance || got.Revision != "2" || got.Clients == nil || len(*got.Clients) != 0 {
						t.Fatalf("changed roster = %#v, %v", got, err)
					}
				}
				if _, err := r.ReadByte(); !errors.Is(err, io.EOF) {
					t.Fatalf("expected closed control connection, got %v", err)
				}
				want := time.Duration(0)
				if mode == "timeout" {
					want = messageTimeout
				}
				if elapsed := time.Since(started); elapsed != want {
					t.Fatalf("wait duration %s, want %s", elapsed, want)
				}
			})
		})
	}
}
