package voice

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"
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

func rejectInvalidNativeSource(t *testing.T, ctx context.Context, path string) {
	t.Helper()
	for _, tc := range []struct{ name, data string }{
		{"malformed", "{"},
		{"wrong-keys", `{"tokens":{"ACCESS_TOKEN":"synthetic"}}`},
		{"invalid-bearer", `{"tokens":{"access_token":"synthetic with space"}}`},
		{"oversized", syntheticPrivateSource + strings.Repeat(" ", maxPersonalSourceBytes)},
	} {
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
}
