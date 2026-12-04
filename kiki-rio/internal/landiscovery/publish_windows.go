package landiscovery

import (
	"context"
	"fmt"
	"runtime"
	"strings"
	"sync"
	"sync/atomic"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"
)

const dnsRequestPending = 9506

var (
	dnsapi             = windows.NewLazySystemDLL("dnsapi.dll")
	constructInstance  = dnsapi.NewProc("DnsServiceConstructInstance")
	freeInstance       = dnsapi.NewProc("DnsServiceFreeInstance")
	registerService    = dnsapi.NewProc("DnsServiceRegister")
	cancelRegistration = dnsapi.NewProc("DnsServiceRegisterCancel")
	deregisterService  = dnsapi.NewProc("DnsServiceDeRegister")
	completed          = windows.NewCallback(registrationComplete)
	requests           sync.Map // integer cookie to chan registrationResult
	nextRequest        atomic.Uintptr
)

type registrationRequest struct {
	version       uint32
	interfaceID   uint32
	instance      uintptr
	completion    uintptr
	context       uintptr
	credentials   uintptr
	enableUnicast int32
}

type registrationResult struct {
	status   uintptr
	instance uintptr
}

func registrationComplete(status, id, instance uintptr) uintptr {
	if request, ok := requests.LoadAndDelete(id); ok {
		request.(chan registrationResult) <- registrationResult{status, instance}
	} else if instance != 0 {
		freeInstance.Call(instance)
	}
	return 0
}

func publish(ctx context.Context, ad advertisement) error {
	for _, proc := range []*windows.LazyProc{
		constructInstance, freeInstance, registerService, cancelRegistration, deregisterService,
	} {
		if err := proc.Find(); err != nil {
			return err
		}
	}
	service, err := windows.UTF16PtrFromString(ad.label + "." + serviceType + ".local.")
	if err != nil {
		return err
	}
	host, _, _ := strings.Cut(ad.hostname, ".")
	if host == "" {
		return fmt.Errorf("Windows DNS-SD requires a system hostname")
	}
	target, err := windows.UTF16PtrFromString(host + ".local.")
	if err != nil {
		return err
	}
	key, err := windows.UTF16PtrFromString("addr")
	if err != nil {
		return err
	}
	value, err := windows.UTF16PtrFromString(ad.address.Addr().String())
	if err != nil {
		return err
	}
	keys, values := [1]*uint16{key}, [1]*uint16{value}
	ip := ad.address.Addr().AsSlice()
	var ipv4, ipv6 *byte
	if len(ip) == 4 {
		ipv4 = &ip[0]
	} else {
		ipv6 = &ip[0]
	}
	instance, _, _ := constructInstance.Call(uintptr(unsafe.Pointer(service)), uintptr(unsafe.Pointer(target)),
		uintptr(unsafe.Pointer(ipv4)), uintptr(unsafe.Pointer(ipv6)), uintptr(ad.address.Port()), 0, 0, 1,
		uintptr(unsafe.Pointer(&keys[0])), uintptr(unsafe.Pointer(&values[0])))
	runtime.KeepAlive(keys)
	runtime.KeepAlive(values)
	if instance == 0 {
		return fmt.Errorf("could not construct Windows DNS-SD service instance")
	}
	defer freeInstance.Call(instance)
	if ctx.Err() != nil {
		return nil
	}

	request := &registrationRequest{version: 1, interfaceID: uint32(ad.ifIndex), instance: instance, completion: completed}
	var cancelHandle uintptr
	var pin runtime.Pinner
	pin.Pin(request)
	pin.Pin(&cancelHandle)
	defer pin.Unpin()
	finished := make(chan registrationResult, 1)
	request.context = nextRequest.Add(1)
	requests.Store(request.context, finished)
	status, _, _ := registerService.Call(uintptr(unsafe.Pointer(request)), uintptr(unsafe.Pointer(&cancelHandle)))
	if status != dnsRequestPending {
		requests.Delete(request.context)
		return fmt.Errorf("Windows DNS-SD registration returned %d", status)
	}

	var result registrationResult
	select {
	case result = <-finished:
	case <-ctx.Done():
		// Cancellation can race successful registration. Consume the result
		// to learn whether this instance still needs deregistration.
		cancelRegistration.Call(uintptr(unsafe.Pointer(&cancelHandle)))
		result = <-finished
	}
	if result.instance != 0 && result.instance != instance {
		defer freeInstance.Call(result.instance)
	}
	if result.status != 0 {
		if ctx.Err() != nil {
			return nil
		}
		return fmt.Errorf("Windows DNS-SD registration completed with %d", result.status)
	}

	<-ctx.Done()
	if result.instance != 0 {
		request.instance = result.instance
	}
	withdrawService(request, instance, func(request *registrationRequest) uintptr {
		status, _, _ := deregisterService.Call(uintptr(unsafe.Pointer(request)), 0)
		return status
	}, func() { time.Sleep(250 * time.Millisecond) })
	return nil
}

func withdrawService(request *registrationRequest, original uintptr, submit func(*registrationRequest) uintptr, retry func()) {
	for {
		finished := make(chan registrationResult, 1)
		request.context = nextRequest.Add(1)
		requests.Store(request.context, finished)
		status := submit(request)
		if status == dnsRequestPending {
			// Retain this exact instance and wait for this attempt's callback.
			// Timing out a caller must never submit another pending request.
			withdrawal := <-finished
			status = withdrawal.status
			if withdrawal.instance != 0 && withdrawal.instance != request.instance && withdrawal.instance != original {
				freeInstance.Call(withdrawal.instance)
			}
			if status == 0 {
				return
			}
		} else {
			requests.Delete(request.context)
		}
		retry()
	}
}
