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

	"golang.org/x/sys/windows"
)

func launchServiceFixture(n native, executable string) (<-chan error, error) {
	done, err := n.spawn(executable, []string{"-test.run=^TestNativeServiceChild$"})
	if !errors.Is(err, windows.ERROR_ACCESS_DENIED) || !errors.Is(requireDetached(), ErrEnclosingJob) {
		return done, err
	}
	var limits windows.JOBOBJECT_EXTENDED_LIMIT_INFORMATION
	if queryErr := windows.QueryInformationJobObject(0, windows.JobObjectExtendedLimitInformation,
		uintptr(unsafe.Pointer(&limits)), uint32(unsafe.Sizeof(limits)), nil); queryErr != nil {
		return nil, errors.Join(err, queryErr)
	}
	if limits.BasicLimitInformation.LimitFlags&(windows.JOB_OBJECT_LIMIT_BREAKAWAY_OK|windows.JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK) != 0 {
		return nil, err
	}
	// The host forbids an independent child. Keep the service fixture in the
	// same job to exercise the real peer, lease, restart and Stop protocol.
	cmd := exec.Command(executable, "-test.run=^TestJobContainedServiceChild$")
	if err := cmd.Start(); err != nil {
		return nil, err
	}
	exited := make(chan error, 1)
	waited := make(chan struct{})
	if launch := n.verificationLaunch; launch != nil {
		*launch = verificationLaunch{process: cmd.Process, exited: waited}
	}
	go func() {
		defer close(waited)
		exited <- cmd.Wait()
	}()
	return exited, nil
}

func TestJobContainedServiceChild(t *testing.T) {
	if os.Getenv(childNamespace) == "" {
		return
	}
	if err := requireDetached(); !errors.Is(err, ErrEnclosingJob) {
		t.Fatalf("expected a job-contained service fixture: %v", err)
	}
	runServiceFixture(t, true)
}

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
		executable, err := os.Executable()
		if err != nil {
			t.Fatal(err)
		}
		n := isolatedNative(t)
		done, err := n.spawn(executable, []string{"-test.run=^$"})
		if err == nil {
			t.Fatalf("restricted job unexpectedly created an independent child: %v", <-done)
		}
		if !errors.Is(err, windows.ERROR_ACCESS_DENIED) {
			t.Fatalf("expected independent creation to be denied: %v", err)
		}
		t.Setenv(childNamespace, n.name)
		t.Setenv(childListen, "127.0.0.1:00")
		ctx, cancel := context.WithTimeout(t.Context(), 8*time.Second)
		defer cancel()
		if err := run(ctx, n, Config{Listen: "127.0.0.1:0", Provider: "deterministic"}, true, false,
			spawnNativeTestChild(n, executable), func(string) {}); err != nil {
			t.Fatal(err)
		}
		status, err := inspect(ctx, n)
		if err != nil {
			t.Fatal(err)
		}
		assertStops(t, ctx, n, status.Instance)
		if status.Listen != "127.0.0.1:0" {
			t.Fatalf("contained service published noncanonical listen address %q", status.Listen)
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
