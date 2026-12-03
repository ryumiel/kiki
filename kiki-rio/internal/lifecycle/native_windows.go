package lifecycle

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/exec"
	"sync"
	"syscall"
	"unsafe"
)

const (
	overlappedFlag    = 0x40000000
	pipeFirstInstance = 0x00080000
	pipeRejectRemote  = 0x8
	readControl       = 0x00020000
	synchronize       = 0x00100000
	waitTimeout       = 258
)

var (
	kernel        = syscall.NewLazyDLL("kernel32.dll")
	advapi        = syscall.NewLazyDLL("advapi32.dll")
	createPipe    = kernel.NewProc("CreateNamedPipeW")
	connectPipe   = kernel.NewProc("ConnectNamedPipe")
	createEvent   = kernel.NewProc("CreateEventW")
	getOverlapped = kernel.NewProc("GetOverlappedResult")
	getServerPID  = kernel.NewProc("GetNamedPipeServerProcessId")
	getClientPID  = kernel.NewProc("GetNamedPipeClientProcessId")
	isInJob       = kernel.NewProc("IsProcessInJob")
	convertSD     = advapi.NewProc("ConvertStringSecurityDescriptorToSecurityDescriptorW")
	getSecurity   = advapi.NewProc("GetSecurityInfo")
	sdControl     = advapi.NewProc("GetSecurityDescriptorControl")
	getACE        = advapi.NewProc("GetAce")
	equalSID      = advapi.NewProc("EqualSid")
)

func userSID(process syscall.Handle) (string, error) {
	var token syscall.Token
	if err := syscall.OpenProcessToken(process, syscall.TOKEN_QUERY, &token); err != nil {
		return "", err
	}
	defer token.Close()
	user, err := token.GetTokenUser()
	if err != nil {
		return "", err
	}
	return user.User.Sid.String()
}

const verificationNamespaceEnv = "KIKI_RIO_TEST_MANAGEMENT_NAMESPACE"

func newNative() (native, error) {
	namespace, present := os.LookupEnv(verificationNamespaceEnv)
	suffix, err := managementSuffix(namespace, present, verificationBuild)
	if err != nil {
		return native{}, err
	}
	process, err := syscall.GetCurrentProcess()
	if err != nil {
		return native{}, err
	}
	sid, err := userSID(process)
	if err != nil {
		return native{}, err
	}
	n := native{name: managementNamePrefix + sid + suffix, sid: sid}
	if verificationBuild {
		n.verificationLaunch = &verificationLaunch{}
	}
	return n, nil
}

// The verification build has no route to the account-default namespace.
func managementSuffix(namespace string, present, verification bool) (string, error) {
	if !verification {
		if present {
			return "", errors.New("Rio management namespace requires a verification build")
		}
		return "", nil
	}
	const invalid = "Rio verification management namespace must be 32 lowercase hexadecimal characters"
	if !present || len(namespace) != 32 {
		return "", errors.New(invalid)
	}
	for i := range len(namespace) {
		if c := namespace[i]; !(c >= '0' && c <= '9' || c >= 'a' && c <= 'f') {
			return "", errors.New(invalid)
		}
	}
	return "-verify-" + namespace, nil
}

func (n native) pipeName() string { return `\\.\pipe\` + n.name }

func (n native) security() (syscall.SecurityAttributes, func(), error) {
	sddl, err := syscall.UTF16PtrFromString("O:" + n.sid + "D:P(A;;GA;;;" + n.sid + ")")
	if err != nil {
		return syscall.SecurityAttributes{}, nil, err
	}
	var descriptor uintptr
	result, _, callErr := convertSD.Call(uintptr(unsafe.Pointer(sddl)), 1, uintptr(unsafe.Pointer(&descriptor)), 0)
	if result == 0 {
		return syscall.SecurityAttributes{}, nil, callErr
	}
	return syscall.SecurityAttributes{
		Length: uint32(unsafe.Sizeof(syscall.SecurityAttributes{})), SecurityDescriptor: descriptor,
	}, func() { syscall.LocalFree(syscall.Handle(descriptor)) }, nil
}

type aclHeader struct {
	revision, reserved     byte
	size, count, reserved2 uint16
}

func (n native) verifySecurity(handle syscall.Handle) error {
	var owner, acl, sd unsafe.Pointer
	result, _, _ := getSecurity.Call(uintptr(handle), 6, 5, uintptr(unsafe.Pointer(&owner)), 0,
		uintptr(unsafe.Pointer(&acl)), 0, uintptr(unsafe.Pointer(&sd)))
	if result != 0 {
		return syscall.Errno(result)
	}
	defer syscall.LocalFree(syscall.Handle(uintptr(sd)))
	if owner == nil || acl == nil || sd == nil {
		return errors.New("Rio control object lacks an owner or DACL")
	}
	want, err := syscall.StringToSid(n.sid)
	if err != nil {
		return err
	}
	result, _, _ = equalSID.Call(uintptr(owner), uintptr(unsafe.Pointer(want)))
	if result == 0 {
		return errors.New("Rio control object has a different owner")
	}
	var control uint16
	var revision uint32
	result, _, _ = sdControl.Call(uintptr(sd), uintptr(unsafe.Pointer(&control)), uintptr(unsafe.Pointer(&revision)))
	if result == 0 || control&0x1000 == 0 || (*aclHeader)(acl).count != 1 {
		return errors.New("Rio control object is not protected by a single account DACL")
	}
	var ace unsafe.Pointer
	result, _, _ = getACE.Call(uintptr(acl), 0, uintptr(unsafe.Pointer(&ace)))
	if result == 0 || ace == nil || *(*byte)(ace) != 0 {
		return errors.New("Rio control DACL has an unsupported entry")
	}
	result, _, _ = equalSID.Call(uintptr(unsafe.Add(ace, 8)), uintptr(unsafe.Pointer(want)))
	if result == 0 {
		return errors.New("Rio control DACL grants a different account")
	}
	return nil
}

type winHandle syscall.Handle

func (h winHandle) Close() error { return syscall.CloseHandle(syscall.Handle(h)) }

func (n native) lock(kind string) (io.Closer, error) {
	name, err := syscall.UTF16PtrFromString(`Global\` + n.name + "-" + kind)
	if err != nil {
		return nil, err
	}
	sa, cleanup, err := n.security()
	if err != nil {
		return nil, err
	}
	defer cleanup()
	handle, _, callErr := createEvent.Call(uintptr(unsafe.Pointer(&sa)), 0, 0, uintptr(unsafe.Pointer(name)))
	if handle == 0 {
		return nil, fmt.Errorf("open Rio %s: %w", kind, callErr)
	}
	h := winHandle(handle)
	if err := n.verifySecurity(syscall.Handle(h)); err != nil {
		h.Close()
		return nil, err
	}
	if errors.Is(callErr, syscall.ERROR_ALREADY_EXISTS) {
		h.Close()
		return nil, errBusy
	}
	return h, nil
}

func (n native) peer(handle syscall.Handle, proc *syscall.LazyProc) (winHandle, error) {
	var pid uint32
	result, _, callErr := proc.Call(uintptr(handle), uintptr(unsafe.Pointer(&pid)))
	if result == 0 {
		return 0, callErr
	}
	process, err := syscall.OpenProcess(0x1000|synchronize, false, pid)
	if err != nil {
		return 0, err
	}
	peer := winHandle(process)
	sid, err := userSID(process)
	var again uint32
	result, _, _ = proc.Call(uintptr(handle), uintptr(unsafe.Pointer(&again)))
	if err != nil || sid != n.sid || result == 0 || again != pid {
		peer.Close()
		return 0, errors.New("Rio control peer account or process could not be verified")
	}
	return peer, nil
}

type winRetirement struct{ winHandle }

func (p winRetirement) Wait(ctx context.Context) (bool, error) {
	for ctx.Err() == nil {
		result, err := syscall.WaitForSingleObject(syscall.Handle(p.winHandle), 20)
		if err != nil {
			return false, err
		}
		if result == 0 {
			var code uint32
			err := syscall.GetExitCodeProcess(syscall.Handle(p.winHandle), &code)
			return code == 0, err
		}
		if result != waitTimeout {
			return false, fmt.Errorf("unexpected Rio process wait result %d", result)
		}
	}
	return false, ctx.Err()
}

func (n native) dial(ctx context.Context, observe bool) (stream, retirement, error) {
	if err := ctx.Err(); err != nil {
		return nil, nil, err
	}
	name, err := syscall.UTF16PtrFromString(n.pipeName())
	if err != nil {
		return nil, nil, err
	}
	// SQOS identification allows inspection of the account without delegation.
	handle, err := syscall.CreateFile(name, readControl|synchronize|0x83, 0, nil, syscall.OPEN_EXISTING,
		overlappedFlag|0x00110000, 0)
	if err != nil {
		switch {
		case errors.Is(err, syscall.ERROR_FILE_NOT_FOUND):
			return nil, nil, errAbsent
		case errors.Is(err, syscall.Errno(231)):
			return nil, nil, errBusy
		default:
			return nil, nil, err
		}
	}
	if err := n.verifySecurity(handle); err != nil {
		syscall.CloseHandle(handle)
		return nil, nil, err
	}
	peer, err := n.peer(handle, getServerPID)
	if err != nil {
		syscall.CloseHandle(handle)
		return nil, nil, err
	}
	file := os.NewFile(uintptr(handle), n.name)
	if observe {
		return file, winRetirement{peer}, nil
	}
	if err := peer.Close(); err != nil {
		file.Close()
		return nil, nil, err
	}
	return file, nil, nil
}

type pipeListener struct {
	n      native
	mu     sync.Mutex
	handle syscall.Handle
	active bool
	ctx    context.Context
	cancel context.CancelFunc
}

func (n native) pipe(first bool) (syscall.Handle, error) {
	name, err := syscall.UTF16PtrFromString(n.pipeName())
	if err != nil {
		return 0, err
	}
	sa, cleanup, err := n.security()
	if err != nil {
		return 0, err
	}
	defer cleanup()
	flags := uintptr(3 | overlappedFlag)
	if first {
		flags |= pipeFirstInstance
	}
	handle, _, callErr := createPipe.Call(uintptr(unsafe.Pointer(name)), flags, pipeRejectRemote, 255,
		maxFrame, maxFrame, 0, uintptr(unsafe.Pointer(&sa)))
	if syscall.Handle(handle) == syscall.InvalidHandle {
		return 0, callErr
	}
	if err := n.verifySecurity(syscall.Handle(handle)); err != nil {
		syscall.CloseHandle(syscall.Handle(handle))
		return 0, err
	}
	return syscall.Handle(handle), nil
}

func (n native) listen() (localListener, error) {
	handle, err := n.pipe(true)
	if err != nil {
		return nil, err
	}
	ctx, cancel := context.WithCancel(context.Background())
	return &pipeListener{n: n, handle: handle, ctx: ctx, cancel: cancel}, nil
}

func (p *pipeListener) Close() error {
	p.cancel()
	p.mu.Lock()
	defer p.mu.Unlock()
	if !p.active && p.handle != 0 {
		err := syscall.CloseHandle(p.handle)
		p.handle = 0
		return err
	}
	return nil
}

func (p *pipeListener) Accept() (stream, error) {
	for {
		p.mu.Lock()
		if err := p.ctx.Err(); err != nil {
			p.mu.Unlock()
			return nil, net.ErrClosed
		}
		p.active = true
		handle := p.handle
		p.mu.Unlock()

		err := connect(p.ctx, handle)
		dropped := errors.Is(err, syscall.Errno(232)) || errors.Is(err, syscall.Errno(233))
		p.mu.Lock()
		p.active = false
		p.handle = 0
		if (err == nil || dropped) && p.ctx.Err() == nil {
			// Keep a native instance pending before handing over the accepted one.
			p.handle, err = p.n.pipe(false)
		}
		closing := p.ctx.Err()
		p.mu.Unlock()
		if err != nil || closing != nil {
			closeErr := syscall.CloseHandle(handle)
			if closing != nil && (err == nil || errors.Is(err, context.Canceled)) {
				if closeErr != nil {
					return nil, closeErr
				}
				return nil, net.ErrClosed
			}
			return nil, errors.Join(err, closeErr)
		}
		if dropped {
			if err := syscall.CloseHandle(handle); err != nil {
				return nil, err
			}
			continue
		}
		peer, err := p.n.peer(handle, getClientPID)
		if err != nil {
			if err := syscall.CloseHandle(handle); err != nil {
				return nil, err
			}
			continue
		}
		peer.Close()
		return os.NewFile(uintptr(handle), p.n.name), nil
	}
}

func connect(ctx context.Context, handle syscall.Handle) error {
	event, _, callErr := createEvent.Call(0, 1, 0, 0)
	if event == 0 {
		return callErr
	}
	defer syscall.CloseHandle(syscall.Handle(event))
	pending := syscall.Overlapped{HEvent: syscall.Handle(event)}
	result, _, callErr := connectPipe.Call(uintptr(handle), uintptr(unsafe.Pointer(&pending)))
	if result != 0 || errors.Is(callErr, syscall.Errno(535)) { // ERROR_PIPE_CONNECTED
		return nil
	}
	if !errors.Is(callErr, syscall.ERROR_IO_PENDING) {
		return callErr
	}
	for ctx.Err() == nil {
		result, err := syscall.WaitForSingleObject(syscall.Handle(event), 25)
		if result == 0 && err == nil {
			var transferred uint32
			ok, _, resultErr := getOverlapped.Call(uintptr(handle), uintptr(unsafe.Pointer(&pending)),
				uintptr(unsafe.Pointer(&transferred)), 0)
			if ok == 0 {
				return resultErr
			}
			return nil
		}
		if err != nil {
			syscall.CancelIoEx(handle, &pending)
			syscall.WaitForSingleObject(syscall.Handle(event), syscall.INFINITE)
			return err
		}
	}
	syscall.CancelIoEx(handle, &pending)
	syscall.WaitForSingleObject(syscall.Handle(event), syscall.INFINITE)
	return ctx.Err()
}

func processInJob() (bool, error) {
	process, err := syscall.GetCurrentProcess()
	if err != nil {
		return false, err
	}
	var inJob int32
	ok, _, callErr := isInJob.Call(uintptr(process), 0, uintptr(unsafe.Pointer(&inJob)))
	if ok == 0 {
		return false, callErr
	}
	return inJob != 0, nil
}

// Breaking out of one job can leave a child in an outer job.
func requireDetached() error {
	inJob, err := processInJob()
	if err != nil {
		return err
	}
	if inJob {
		return ErrEnclosingJob
	}
	return nil
}

func (n native) spawn(executable string, args []string) (<-chan error, error) {
	inJob, err := processInJob()
	if err != nil {
		return nil, err
	}
	flags := uint32(0x00000008) // DETACHED_PROCESS
	if inJob {
		flags |= 0x01000000 // CREATE_BREAKAWAY_FROM_JOB
	}
	cmd := exec.Command(executable, args...)
	cmd.SysProcAttr = &syscall.SysProcAttr{CreationFlags: flags}
	if err := cmd.Start(); err != nil {
		return nil, fmt.Errorf("cannot launch Rio independently of the client: %w", err)
	}
	done := make(chan error, 1)
	var exited chan struct{}
	if launch := n.verificationLaunch; launch != nil {
		exited = make(chan struct{})
		*launch = verificationLaunch{process: cmd.Process, exited: exited}
	}
	go func() {
		if exited != nil {
			defer close(exited)
		}
		err := cmd.Wait()
		var exit *exec.ExitError
		if errors.As(err, &exit) {
			switch exit.ExitCode() {
			case EnclosingJobExitCode:
				err = ErrEnclosingJob
			case OpenAICredentialExitCode:
				err = ErrOpenAICredential
			}
		}
		done <- err
	}()
	return done, nil
}
