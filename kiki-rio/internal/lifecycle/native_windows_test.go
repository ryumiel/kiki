package lifecycle

import (
	"context"
	"errors"
	"os"
	"os/exec"
	"syscall"
	"testing"
	"time"
	"unsafe"
)

func TestDetachedChildRefusesEnclosingJobs(t *testing.T) {
	const child = "KIKI_RIO_TEST_JOB_CHILD"
	if os.Getenv(child) == "1" {
		var ready [1]byte
		if _, err := os.Stdin.Read(ready[:]); err != nil {
			t.Fatal(err)
		}
		if err := requireDetached(); !errors.Is(err, ErrEnclosingJob) {
			t.Fatalf("job-contained child claimed independence: %v", err)
		}
		return
	}
	t.Setenv(child, "1")
	executable, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, executable, "-test.run=^TestDetachedChildRefusesEnclosingJobs$")
	input, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	defer input.Close()
	cmd.Stdout, cmd.Stderr = os.Stdout, os.Stderr
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() {
		if cmd.ProcessState == nil {
			cancel()
			cmd.Wait()
		}
	}()
	process, err := syscall.OpenProcess(0x0101, false, uint32(cmd.Process.Pid))
	if err != nil {
		t.Fatal(err)
	}
	defer syscall.CloseHandle(process)
	createJob := kernel.NewProc("CreateJobObjectW")
	assignJob := kernel.NewProc("AssignProcessToJobObject")
	for range 2 {
		job, _, err := createJob.Call(0, 0)
		if job == 0 {
			t.Fatal(err)
		}
		defer syscall.CloseHandle(syscall.Handle(job))
		if ok, _, err := assignJob.Call(job, uintptr(process)); ok == 0 {
			t.Fatalf("cannot create nested test jobs: %v", err)
		}
	}
	if _, err := input.Write([]byte{1}); err != nil {
		t.Fatal(err)
	}
	input.Close()
	if err := cmd.Wait(); err != nil {
		t.Fatal(err)
	}
}

func TestWindowsDoesNotReuseUnprotectedPipe(t *testing.T) {
	n := isolatedNative(t)
	name, err := syscall.UTF16PtrFromString(n.pipeName())
	if err != nil {
		t.Fatal(err)
	}
	handle, _, err := createPipe.Call(uintptr(unsafe.Pointer(name)), 3|pipeFirstInstance, pipeRejectRemote, 1, 512, 512, 0, 0)
	if syscall.Handle(handle) == syscall.InvalidHandle {
		t.Fatal(err)
	}
	defer syscall.CloseHandle(syscall.Handle(handle))
	if c, _, err := n.dial(context.Background(), false); err == nil {
		c.Close()
		t.Fatal("accepted a pipe without the private Rio DACL")
	}
	if listener, err := n.listen(); err == nil {
		listener.Close()
		t.Fatal("replaced an existing unverified pipe")
	}
}
