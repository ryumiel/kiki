package main

import (
	"context"
	"errors"
	"io"
	"testing"
	"time"
)

func TestConfirmationExpiresWithIdleInput(t *testing.T) {
	input, writer := io.Pipe()
	defer input.Close()
	defer writer.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Millisecond)
	defer cancel()
	if ok, err := readConfirmation(ctx, input); ok || !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("idle prompt result: %v, %v", ok, err)
	}
}
