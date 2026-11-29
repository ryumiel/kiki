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
