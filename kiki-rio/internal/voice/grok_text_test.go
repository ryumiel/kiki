package voice

import (
	"bytes"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"testing"
	"testing/iotest"
)

func TestGrokTextResponseRead(t *testing.T) {
	proposal, err := json.Marshal(textTerminal(textToolCall()))
	if err != nil {
		t.Fatal(err)
	}
	oversized := append(proposal, bytes.Repeat([]byte(" "), maxLine+1-len(proposal))...)
	for _, tc := range []struct {
		name string
		body io.Reader
		want error
	}{
		{"interrupted", io.MultiReader(bytes.NewReader(proposal), iotest.ErrReader(io.ErrUnexpectedEOF)), errTextUnavailable},
		{"malformed", bytes.NewReader(proposal[:len(proposal)-1]), errTextInvalid},
		{"oversized", bytes.NewReader(oversized), errTextInvalid},
	} {
		t.Run(tc.name, func(t *testing.T) {
			s := grokTextFixture(func(*http.Request) (*http.Response, error) {
				return &http.Response{StatusCode: http.StatusOK, Body: io.NopCloser(tc.body)}, nil
			})
			reply, err := s.config.textModel.runTextTurn(t.Context(), sampleTextTurn())
			if !errors.Is(err, tc.want) || reply.Call != nil || reply.Text != "" {
				t.Fatalf("got reply %+v and error %v, want empty reply and %v", reply, err, tc.want)
			}
		})
	}
}
