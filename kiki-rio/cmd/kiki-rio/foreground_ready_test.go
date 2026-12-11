//go:build windows || (darwin && cgo)

package main

import (
	"bufio"
	"os/exec"
	"strings"
	"testing"
	"time"
)

// The foreground CLI emits this line only after publishing the management endpoint.
// Keep the child under test custody even if it exits before announcing readiness.
func startAndAwaitRIO(t *testing.T, cmd *exec.Cmd, timeout time.Duration) string {
	t.Helper()
	out, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if cmd.ProcessState == nil {
			_ = cmd.Process.Kill()
			_ = cmd.Wait()
		}
	})
	ready := make(chan string, 1)
	go func() {
		scan := bufio.NewScanner(out)
		for scan.Scan() {
			if addr, ok := strings.CutPrefix(scan.Text(), "Kiki Rio v3 listening on "); ok {
				ready <- addr
				return
			}
		}
		close(ready)
	}()
	select {
	case addr := <-ready:
		if addr != "" {
			return addr
		}
		t.Fatal("Rio exited before publishing readiness")
	case <-time.After(timeout):
		t.Fatal("Rio never published readiness")
	}
	return ""
}
