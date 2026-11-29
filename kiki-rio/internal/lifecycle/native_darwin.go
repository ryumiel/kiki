//go:build cgo

package lifecycle

/*
#include <errno.h>
#include <stdlib.h>
#include <sys/acl.h>
#include <sys/event.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/mount.h>
#include <unistd.h>

static int rio_peer(int fd, uid_t *uid, int *pid) {
	gid_t gid;
	socklen_t size = sizeof(*pid);
	if (getpeereid(fd, uid, &gid) != 0) return errno;
	if (getsockopt(fd, SOL_LOCAL, LOCAL_PEERPID, pid, &size) != 0) return errno;
	return size == sizeof(*pid) && *pid > 0 ? 0 : EINVAL;
}

static int rio_safe_acl(const char *path) {
	acl_t acl = acl_get_link_np(path, ACL_TYPE_EXTENDED);
	if (!acl) return errno == ENOENT ? 0 : errno;
	acl_entry_t entry;
	int which = ACL_FIRST_ENTRY;
	int result = 0;
	for (;;) {
		if (acl_get_entry(acl, which, &entry) != 0) {
			if (errno != EINVAL) result = errno;
			break;
		}
		acl_tag_t tag;
		if (acl_get_tag_type(entry, &tag) != 0 || tag != ACL_EXTENDED_DENY) {
			result = EACCES;
			break;
		}
		which = ACL_NEXT_ENTRY;
	}
	acl_free(acl);
	return result;
}

static int rio_local_fs(const char *path) {
	struct statfs fs;
	if (statfs(path, &fs) != 0) return errno;
	return (fs.f_flags & MNT_LOCAL) ? 0 : EACCES;
}
*/
import "C"

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/exec"
	"os/user"
	"path/filepath"
	"strconv"
	"syscall"
	"time"
	"unsafe"
)

func newNative() (native, error) {
	account, err := user.Current()
	if err != nil {
		return native{}, err
	}
	if account.Uid != strconv.Itoa(os.Geteuid()) || !filepath.IsAbs(account.HomeDir) {
		return native{}, errors.New("Rio requires the effective account's absolute home directory")
	}
	home := filepath.Clean(account.HomeDir)
	parents := []string{filepath.Join(home, "Library")}
	for path := home; ; path = filepath.Dir(path) {
		parents = append(parents, path)
		if path == "/" {
			break
		}
	}
	// All ancestors are checked before a directory is created or a socket is used.
	for i := len(parents) - 1; i >= 0; i-- {
		if err := safeDirectory(parents[i], false); err != nil {
			return native{}, err
		}
	}
	path := filepath.Join(home, "Library", "KikiRio")
	if err := os.Mkdir(path, 0700); err != nil && !errors.Is(err, os.ErrExist) {
		return native{}, err
	}
	if err := safeDirectory(path, true); err != nil {
		return native{}, err
	}
	if err := macPathCheck(path, func(p *C.char) C.int { return C.rio_local_fs(p) }); err != nil {
		return native{}, err
	}
	n := native{name: path}
	if len(n.socketPath()) >= 104 {
		return native{}, errors.New("Rio control socket path exceeds the native limit")
	}
	return n, nil
}

func safeDirectory(path string, private bool) error {
	fi, err := os.Lstat(path)
	if err != nil {
		return err
	}
	stat, ok := fi.Sys().(*syscall.Stat_t)
	uid := uint32(os.Geteuid())
	if !fi.IsDir() || !ok || (stat.Uid != uid && stat.Uid != 0) || fi.Mode().Perm()&0022 != 0 ||
		(private && (stat.Uid != uid || fi.Mode().Perm() != 0700)) {
		return fmt.Errorf("unverified Rio directory %s", path)
	}
	return checkACL(path)
}

func checkACL(path string) error {
	return macPathCheck(path, func(p *C.char) C.int { return C.rio_safe_acl(p) })
}

func macPathCheck(path string, call func(*C.char) C.int) error {
	name := C.CString(path)
	defer C.free(unsafe.Pointer(name))
	if code := call(name); code != 0 {
		return fmt.Errorf("verify Rio path %s: %w", path, syscall.Errno(code))
	}
	return nil
}

func (n native) socketPath() string { return filepath.Join(n.name, "control.sock") }

func (n native) lock(kind string) (io.Closer, error) {
	path := filepath.Join(n.name, kind+".lock")
	f, err := os.OpenFile(path, os.O_RDWR|os.O_CREATE|syscall.O_NOFOLLOW, 0600)
	if err != nil {
		return nil, err
	}
	fi, err := f.Stat()
	if err != nil {
		f.Close()
		return nil, err
	}
	stat, ok := fi.Sys().(*syscall.Stat_t)
	if !fi.Mode().IsRegular() || !ok || stat.Uid != uint32(os.Geteuid()) || stat.Nlink != 1 || fi.Mode().Perm() != 0600 {
		f.Close()
		return nil, errors.New("unverified Rio lock file")
	}
	if err := checkACL(path); err != nil {
		f.Close()
		return nil, err
	}
	if err := syscall.Flock(int(f.Fd()), syscall.LOCK_EX|syscall.LOCK_NB); err != nil {
		f.Close()
		if errors.Is(err, syscall.EWOULDBLOCK) {
			return nil, errBusy
		}
		return nil, err
	}
	named, err := os.Lstat(path)
	if err != nil || !os.SameFile(fi, named) {
		f.Close()
		return nil, errors.New("Rio lock identity changed")
	}
	return f, nil
}

func (n native) socketInfo() (os.FileInfo, error) {
	path := n.socketPath()
	fi, err := os.Lstat(path)
	if errors.Is(err, os.ErrNotExist) {
		return nil, errAbsent
	}
	if err != nil {
		return nil, err
	}
	stat, ok := fi.Sys().(*syscall.Stat_t)
	if !ok || stat.Uid != uint32(os.Geteuid()) || fi.Mode()&os.ModeSocket == 0 {
		return nil, errors.New("unverified Rio control socket")
	}
	if err := checkACL(path); err != nil {
		return nil, err
	}
	return fi, nil
}

type unixListener struct {
	n        native
	socket   *net.UnixListener
	identity os.FileInfo
}

func (n native) listen() (localListener, error) {
	if _, err := n.socketInfo(); !errors.Is(err, errAbsent) {
		return nil, errors.Join(errors.New("Rio control socket already exists or is unverifiable"), err)
	}
	socket, err := net.ListenUnix("unix", &net.UnixAddr{Name: n.socketPath(), Net: "unix"})
	if err != nil {
		return nil, err
	}
	socket.SetUnlinkOnClose(false)
	fi, err := n.socketInfo()
	if err != nil {
		return nil, errors.Join(err, socket.Close())
	}
	listener := &unixListener{n, socket, fi}
	if err := os.Chmod(n.socketPath(), 0600); err != nil {
		return nil, errors.Join(err, listener.Close())
	}
	return listener, nil
}

func (u *unixListener) Close() error {
	err := u.socket.Close()
	fi, statErr := u.n.socketInfo()
	if statErr != nil || !os.SameFile(fi, u.identity) {
		return errors.Join(err, statErr, errors.New("Rio socket ownership changed during retirement"))
	}
	return errors.Join(err, os.Remove(u.n.socketPath()))
}

func (u *unixListener) Accept() (stream, error) {
	for {
		c, err := u.socket.AcceptUnix()
		if err != nil {
			return nil, err
		}
		if _, err := verifiedPID(c); err == nil {
			return c, nil
		}
		c.Close()
	}
}

func verifiedPID(c *net.UnixConn) (int, error) {
	raw, err := c.SyscallConn()
	if err != nil {
		return 0, err
	}
	var uid C.uid_t
	var pid C.int
	var code C.int
	err = raw.Control(func(fd uintptr) { code = C.rio_peer(C.int(fd), &uid, &pid) })
	if err != nil {
		return 0, err
	}
	if code != 0 {
		return 0, syscall.Errno(code)
	}
	if int(uid) != os.Geteuid() {
		return 0, errors.New("Rio control peer belongs to a different account")
	}
	return int(pid), nil
}

func (n native) dial(ctx context.Context, observe bool) (stream, retirement, error) {
	fi, err := n.socketInfo()
	if err != nil {
		return nil, nil, err
	}
	if fi.Mode().Perm() != 0600 {
		return nil, nil, errBusy // bind-to-chmod publication interval
	}
	connection, err := (&net.Dialer{}).DialContext(ctx, "unix", n.socketPath())
	if err != nil {
		if errors.Is(err, syscall.ENOENT) {
			return nil, nil, errBusy
		}
		return nil, nil, err
	}
	c := connection.(*net.UnixConn)
	again, err := n.socketInfo()
	if err != nil || !os.SameFile(fi, again) {
		c.Close()
		return nil, nil, errors.New("Rio socket identity changed during connect")
	}
	pid, err := verifiedPID(c)
	if err != nil {
		c.Close()
		return nil, nil, err
	}
	if !observe {
		return c, nil, nil
	}
	watcher, err := watchExit(pid)
	if err != nil {
		c.Close()
		return nil, nil, err
	}
	return c, watcher, nil
}

type exitWatch struct{ fd, pid int }

func watchExit(pid int) (retirement, error) {
	fd, err := syscall.Kqueue()
	if err != nil {
		return nil, err
	}
	syscall.CloseOnExec(fd)
	// Darwin allows exit status for a parent or a caller authorized to
	// signal the target. A denied watch must fail before Stop is submitted.
	change := syscall.Kevent_t{Ident: uint64(pid), Filter: syscall.EVFILT_PROC,
		Flags: syscall.EV_ADD | syscall.EV_ONESHOT, Fflags: syscall.NOTE_EXIT | uint32(C.NOTE_EXITSTATUS)}
	if _, err := syscall.Kevent(fd, []syscall.Kevent_t{change}, nil, nil); err != nil {
		syscall.Close(fd)
		return nil, err
	}
	return exitWatch{fd, pid}, nil
}

func (w exitWatch) Close() error { return syscall.Close(w.fd) }

func (w exitWatch) Wait(ctx context.Context) (bool, error) {
	for ctx.Err() == nil {
		timeout := syscall.NsecToTimespec(int64(20 * time.Millisecond))
		var events [1]syscall.Kevent_t
		count, err := syscall.Kevent(w.fd, nil, events[:], &timeout)
		if err != nil && !errors.Is(err, syscall.EINTR) {
			return false, err
		}
		if count > 0 {
			event := events[0]
			if event.Ident == uint64(w.pid) && event.Filter == syscall.EVFILT_PROC && event.Fflags&syscall.NOTE_EXIT != 0 {
				if event.Fflags&uint32(C.NOTE_EXITSTATUS) == 0 {
					return false, errors.New("Rio process exited without a verified exit status")
				}
				status := syscall.WaitStatus(event.Data)
				return status.Exited() && status.ExitStatus() == 0, nil
			}
			return false, errors.New("unverified Rio process retirement event")
		}
	}
	return false, ctx.Err()
}

func requireDetached() error { return nil }

func (n native) spawn(executable string, args []string) (<-chan error, error) {
	cmd := exec.Command(executable, args...)
	cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true}
	if err := cmd.Start(); err != nil {
		return nil, err
	}
	done := make(chan error, 1)
	go func() { done <- cmd.Wait() }()
	return done, nil
}
