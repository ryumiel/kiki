package voice

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"testing/synctest"
	"time"
)

const syntheticPrivateSource = `{"tokens":{"access_token":"example.synthetic+/=","refresh_token":"ignore-synthetic-refresh"}}`
const syntheticPersonalToken = "example.synthetic+/="

func TestPersonalSourceDecoding(t *testing.T) {
	if got, err := decodePersonalSource([]byte(syntheticPrivateSource)); err != nil || got != syntheticPersonalToken {
		t.Fatal("synthetic access token did not decode")
	}
	for _, raw := range []string{
		"null", "{}", `{"tokens":{"ACCESS_TOKEN":"example"}}`,
		`{"tokens":{"access_token":"==="}}`, `{"tokens":{"access_token":"with space"}}`,
		`{"tokens":{"access_token":"embedded=padding"}}`,
		`{"tokens":{"access_token":"` + strings.Repeat("a", maxPersonalTokenBytes+1) + `"}}`,
		syntheticPrivateSource + strings.Repeat(" ", maxPersonalSourceBytes),
	} {
		if got, err := decodePersonalSource([]byte(raw)); err == nil || got != "" {
			t.Fatal("invalid synthetic source accepted")
		}
	}
}

func TestPersonalSourceSeparatesConfirmedAuthFromTransientFailure(t *testing.T) {
	ctx := context.Background()
	for _, tc := range []struct {
		name, path string
		read       sourceReader
		want       error
	}{
		{"unconfigured", "", nil, errOpenAIAuthRequired},
		{"malformed", "synthetic", func(context.Context, string) (string, error) {
			return decodePersonalSource([]byte("{}"))
		}, errOpenAIAuthRequired},
		{"ambiguous reader error", "synthetic", func(context.Context, string) (string, error) {
			return "", errPersonalSource
		}, errPersonalSource},
	} {
		t.Run(tc.name, func(t *testing.T) {
			source := personalSource{read: tc.read, slot: make(chan struct{}, 1)}
			if _, err := source.load(ctx, tc.path); !errors.Is(err, tc.want) {
				t.Fatalf("unexpected source classification: %v", err)
			}
		})
	}
	occupied := personalSource{slot: make(chan struct{}, 1)}
	occupied.slot <- struct{}{}
	if _, err := occupied.load(ctx, "synthetic"); !errors.Is(err, errPersonalSource) {
		t.Fatalf("busy source was classified as a credential error: %v", err)
	}
	cancelled, cancel := context.WithCancel(ctx)
	cancel()
	if _, err := occupied.load(cancelled, ""); !errors.Is(err, errPersonalSource) {
		t.Fatalf("cancelled source was classified as a credential error: %v", err)
	}
}

func TestCredentialPreflightBoundsStalledReadAcrossRetries(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		release := make(chan struct{})
		reads := 0
		source := personalSource{
			slot: make(chan struct{}, 1),
			read: func(context.Context, string) (string, error) {
				reads++
				<-release // Model a native read that ignores context cancellation.
				return syntheticPersonalToken, nil
			},
		}
		start := time.Now()
		err := source.checkCredential(t.Context(), "synthetic")
		synctest.Wait()
		if !errors.Is(err, errPersonalSource) || time.Since(start) != 8*time.Second || reads != 1 {
			t.Errorf("stalled preflight: error=%v elapsed=%v reads=%d", err, time.Since(start), reads)
		}
		start = time.Now()
		for range 10 {
			if err := source.checkCredential(t.Context(), "synthetic"); !errors.Is(err, errPersonalSource) {
				t.Errorf("retry while read is blocked: %v", err)
			}
		}
		synctest.Wait()
		if time.Since(start) != 0 || reads != 1 {
			t.Errorf("blocked retries: elapsed=%v reads=%d", time.Since(start), reads)
		}
		close(release)
		synctest.Wait()
		if err := source.checkCredential(t.Context(), "synthetic"); err != nil || reads != 2 {
			t.Fatalf("fresh preflight after late completion: error=%v reads=%d", err, reads)
		}
	})
}

func invalidNativeSourceFixtures() []struct{ name, data string } {
	return []struct{ name, data string }{
		{"malformed", "{"},
		{"single-quoted", "{'tokens':{'access_token':'synthetic'}}"},
		{"trailing-comma", `{"tokens":{"access_token":"synthetic",}}`},
		{"extra-value", syntheticPrivateSource + `{}`},
		{"invalid-number", `{"tokens":{"access_token":"synthetic"},"other":01}`},
		{"wrong-keys", `{"tokens":{"ACCESS_TOKEN":"synthetic"}}`},
		{"invalid-bearer", `{"tokens":{"access_token":"synthetic with space"}}`},
		{"oversized", syntheticPrivateSource + strings.Repeat(" ", maxPersonalSourceBytes)},
	}
}

const nativeSourceWithUnrelatedFields = `{"other":[true,false,null,{"n":-1.25e+2,"s":"escaped \"quote\""}],"tokens":{"access_token":"\u0065xample.synthetic+/="}}`

func rejectInvalidNativeSource(t *testing.T, ctx context.Context, path string) {
	t.Helper()
	for _, tc := range invalidNativeSourceFixtures() {
		if err := os.WriteFile(path, []byte(tc.data), 0600); err != nil {
			t.Fatal(err)
		}
		if token, err := readPlatformPersonalSource(ctx, path); err == nil || token != "" {
			t.Fatalf("native reader accepted invalid source %s", tc.name)
		}
	}
	if token, err := readPlatformPersonalSource(ctx, filepath.Dir(path)); err == nil || token != "" {
		t.Fatal("native reader accepted a directory as the source")
	}
	if err := os.WriteFile(path, []byte(nativeSourceWithUnrelatedFields), 0600); err != nil {
		t.Fatal(err)
	}
	if token, err := readPlatformPersonalSource(ctx, path); err != nil || token != syntheticPersonalToken {
		t.Fatal("native reader rejected valid JSON with unrelated fields")
	}
}
