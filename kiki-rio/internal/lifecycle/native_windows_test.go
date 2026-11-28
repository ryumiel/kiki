package lifecycle

import (
	"context"
	"syscall"
	"testing"
	"unsafe"
)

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
