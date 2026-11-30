//go:build kiki_keyless_fixture

package main

import (
	"context"
	"errors"
	"io"
	"net"
	"os"
	"testing"
)

// TestKeylessFixtureChild runs the existing test server in a process owned by
// one integration scenario. runTest binds its own loopback listener.
func TestKeylessFixtureChild(t *testing.T) {
	if os.Getenv("KIKI_RIO_TEST_KEYLESS_CHILD") != "1" {
		t.Skip("subprocess for Windows keyless Integration verification")
	}
	rejectProvider := func(context.Context, net.Listener, string) error {
		return errors.New("keyless fixture activated a live provider")
	}
	err := runTest(context.Background(), []string{"-provider", "deterministic", "-listen", "127.0.0.1:0"},
		os.Stdout, io.Discard, func(string) string {
			t.Error("keyless fixture looked up a provider setting")
			return ""
		}, rejectProvider, rejectProvider)
	if err != nil {
		t.Fatal(err)
	}
}
