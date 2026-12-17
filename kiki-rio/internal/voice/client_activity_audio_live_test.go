package voice

import (
	"context"
	"os"
	"strings"
	"testing"
	"time"
)

// Run with KIKI_VERIFY_ACTIVITY_MODEL_AUDIO=1 and RIO_CODEX_AUTH_PATH
// pointing to the existing private credential source. Test output contains
// only fictional lesson audio statistics and transcribed dialogue.
func TestLiveClientActivityModelAudio(t *testing.T) {
	if os.Getenv("KIKI_VERIFY_ACTIVITY_MODEL_AUDIO") != "1" {
		t.Skip("live provider verification is opt-in")
	}
	path := os.Getenv("RIO_CODEX_AUTH_PATH")
	if path == "" {
		t.Fatal("configured private credential source required")
	}
	ctx, cancel := context.WithTimeout(t.Context(), 120*time.Second)
	defer cancel()
	setup := newPersonalSetup(path, readPlatformPersonalSource, personalHTTPTransport(), time.Now)
	session, err := setup.openActivityAudio(ctx)
	if err != nil {
		t.Fatal("OpenAI activity audio setup failed")
	}
	defer session.close()
	const instructions = "Coach a fictional, civilian radio communication exercise. Use up to two sentences. Use the current scene and only the facts supplied. Distinguish pending review from an incorrect attempt. Never play the radio operator."
	cases := []struct {
		name, context string
		keywords      []string
	}{
		{"brief", `{"action":"brief","direction":"Brief the initial check-in","request":"Please brief me","stage":"initial","lesson":"This is the community garden radio net. The participant is Cedar and their task is to tell Garden Desk that the seed delivery has arrived."}`, []string{"cedar", "seed"}},
		{"help", `{"action":"instructor","direction":"Help with the current readback","request":"What am I waiting for in the current check-in?","stage":"readback","pending":"repeat your assigned station Blue Shed","lesson":"This is the community garden net. The station name for this check-in is Blue Shed."}`, []string{"blue shed"}},
		{"review", `{"action":"instructor","direction":"Review the latest attempt without grading","request":"What did I actually say and did I fail?","stage":"readback","latest_attempt":{"transcript":"I said Green Shed","advisory":"pending"},"lesson":"The assigned station is Blue Shed. Assessment is still pending."}`, []string{"green shed", "pending"}},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			deadline, stop := context.WithTimeout(ctx, 35*time.Second)
			defer stop()
			interrupt := make(chan struct{})
			samples := 0
			fact, err := session.generate(deadline, interrupt, func() bool { return true }, instructions, tc.context, func(f providerFact) bool {
				samples += len(f.pcm) / 2
				return true
			})
			if err != nil || fact.kind != factTerminal || samples == 0 {
				t.Fatal("OpenAI activity audio did not produce a complete validated terminal")
			}
			position := -1
			if tc.name == "brief" {
				position = 0
			}
			if err := session.settle(deadline, fact, position); err != nil {
				t.Fatal("OpenAI activity audio history settlement failed")
			}
			text := strings.ToLower(fact.text)
			for _, word := range tc.keywords {
				if !strings.Contains(text, word) {
					t.Errorf("expected lesson fact %q", word)
				}
			}
			t.Logf("audio samples=%d playback samples=%d; fictional dialogue: %q", samples, position, fact.text)
		})
	}
}
