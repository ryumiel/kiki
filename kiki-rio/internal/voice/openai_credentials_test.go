package voice

import (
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
