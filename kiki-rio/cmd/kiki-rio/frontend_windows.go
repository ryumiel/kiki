package main

import (
	"encoding/binary"
	"errors"
	"net"
	"os"
	"syscall"
	"unsafe"

	"golang.org/x/sys/windows"
)

type windowsFrontendPeer struct {
	pid     uint32
	process windows.Handle
}

var getExtendedTCPTable = windows.NewLazySystemDLL("iphlpapi.dll").NewProc("GetExtendedTcpTable")

func nativeFrontendPeer() (frontendPeer, error) {
	pid := os.Getppid()
	if pid <= 0 {
		return nil, errors.New("cannot establish the original Frontend process")
	}
	process, err := windows.OpenProcess(windows.PROCESS_QUERY_LIMITED_INFORMATION|windows.SYNCHRONIZE, false, uint32(pid))
	if err != nil {
		return nil, err
	}
	peer := &windowsFrontendPeer{pid: uint32(pid), process: process}
	// A recycled parent PID could already name another process at startup.
	// The original launcher must have been created before this Rio child.
	parentTime, parentErr := processCreationTime(process)
	childTime, childErr := processCreationTime(windows.CurrentProcess())
	if parentErr != nil || childErr != nil || parentTime >= childTime || !peer.alive() {
		peer.close()
		return nil, errors.New("cannot establish the original Frontend process")
	}
	return peer, nil
}

func processCreationTime(process windows.Handle) (uint64, error) {
	var created, exited, kernel, user windows.Filetime
	if err := windows.GetProcessTimes(process, &created, &exited, &kernel, &user); err != nil {
		return 0, err
	}
	return uint64(created.HighDateTime)<<32 | uint64(created.LowDateTime), nil
}

func (p *windowsFrontendPeer) alive() bool {
	result, err := windows.WaitForSingleObject(p.process, 0)
	return err == nil && result == uint32(windows.WAIT_TIMEOUT)
}

func (p *windowsFrontendPeer) close() {
	windows.CloseHandle(p.process)
}

func (p *windowsFrontendPeer) owns(conn net.Conn) bool {
	local, remote, ok := frontendTCPAddrs(conn)
	if !ok || !p.alive() {
		return false
	}
	rows, err := frontendTCPRows()
	return err == nil && ownsFrontendTCPRow(rows, local, remote, p.pid) && p.alive()
}

func (p *windowsFrontendPeer) ownsCore(conn net.Conn) bool {
	local, remote, ok := ipv4TCPAddrs(conn)
	if !ok || !(local.IP.Equal(remote.IP) || local.IP.IsLoopback() && remote.IP.IsLoopback()) || !p.alive() {
		return false
	}
	rows, err := frontendTCPRows()
	return err == nil && ownsFrontendTCPRow(rows, local, remote, p.pid) &&
		ownsFrontendTCPRow(rows, remote, local, uint32(os.Getpid())) && p.alive()
}

func frontendTCPRows() ([]byte, error) {
	const connectionsWithOwnerPID = 4
	const maxTableBytes = 8 << 20
	var size uint32
	result, _, _ := getExtendedTCPTable.Call(0, uintptr(unsafe.Pointer(&size)), 0, windows.AF_INET, connectionsWithOwnerPID, 0)
	for attempts := 0; result == uintptr(windows.ERROR_INSUFFICIENT_BUFFER) && attempts < 3; attempts++ {
		if size < 4 || size > maxTableBytes {
			return nil, errors.New("invalid Windows TCP owner table size")
		}
		data := make([]byte, size)
		result, _, _ = getExtendedTCPTable.Call(uintptr(unsafe.Pointer(&data[0])), uintptr(unsafe.Pointer(&size)), 0, windows.AF_INET, connectionsWithOwnerPID, 0)
		if result == 0 {
			return data, nil
		}
	}
	return nil, syscall.Errno(result)
}

func ownsFrontendTCPRow(table []byte, local, remote *net.TCPAddr, pid uint32) bool {
	const rowSize = 24
	const established = 5
	if len(table) < 4 {
		return false
	}
	count := binary.LittleEndian.Uint32(table[:4])
	if count > uint32((len(table)-4)/rowSize) {
		return false
	}
	matched := false
	for i := uint32(0); i < count; i++ {
		offset := 4 + i*rowSize
		row := table[offset : offset+rowSize]
		// The client-owned row is the reverse of the accepted server socket.
		if binary.LittleEndian.Uint32(row[:4]) == established &&
			net.IP(row[4:8]).Equal(remote.IP) && binary.BigEndian.Uint16(row[8:10]) == uint16(remote.Port) &&
			net.IP(row[12:16]).Equal(local.IP) && binary.BigEndian.Uint16(row[16:18]) == uint16(local.Port) {
			if matched || binary.LittleEndian.Uint32(row[20:24]) != pid {
				return false
			}
			matched = true
		}
	}
	return matched
}
