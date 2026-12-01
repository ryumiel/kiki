//go:build darwin && cgo

package main

/*
#include <arpa/inet.h>
#include <libproc.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/proc_info.h>

struct process_start {
 uint64_t seconds;
 uint64_t micros;
};

static int process_start_time(int pid, struct process_start *start) {
 struct proc_bsdinfo info;
 if (proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, sizeof(info)) != sizeof(info) ||
     info.pbi_pid != pid) {
  return 0;
 }
 start->seconds = info.pbi_start_tvsec;
 start->micros = info.pbi_start_tvusec;
 return 1;
}

static int owns_accepted_peer(int pid, uint32_t local, uint16_t local_port,
                             uint32_t remote, uint16_t remote_port) {
 int required = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, NULL, 0);
 if (required <= 0 || required > 8 * 1024 * 1024) {
  return 0;
 }
 // Allow the Frontend to acquire a few descriptors between observations.
 int capacity = required + 32 * sizeof(struct proc_fdinfo);
 struct proc_fdinfo *fds = malloc(capacity);
 if (fds == NULL) {
  return 0;
 }
 int used = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, fds, capacity);
 int owned = 0;
 if (used > 0 && used < capacity && used % sizeof(*fds) == 0) {
  for (int i = 0; i < used / sizeof(*fds); ++i) {
   struct socket_fdinfo info;
   if (fds[i].proc_fdtype != PROX_FDTYPE_SOCKET ||
       proc_pidfdinfo(pid, fds[i].proc_fd, PROC_PIDFDSOCKETINFO,
                      &info, sizeof(info)) != sizeof(info)) {
    continue;
   }
   const struct socket_info *socket = &info.psi;
   if (socket->soi_protocol != IPPROTO_TCP || socket->soi_family != AF_INET ||
       socket->soi_kind != SOCKINFO_TCP) {
    continue;
   }
   const struct tcp_sockinfo *tcp = &socket->soi_proto.pri_tcp;
   const struct in_sockinfo *ip = &tcp->tcpsi_ini;
   if (tcp->tcpsi_state == TSI_S_ESTABLISHED &&
       ntohs((uint16_t)ip->insi_lport) == remote_port &&
       ntohs((uint16_t)ip->insi_fport) == local_port &&
       ntohl(ip->insi_laddr.ina_46.i46a_addr4.s_addr) == remote &&
       ntohl(ip->insi_faddr.ina_46.i46a_addr4.s_addr) == local) {
    owned = 1;
    break;
   }
  }
 }
 free(fds);
 return owned;
}
*/
import "C"

import (
	"encoding/binary"
	"errors"
	"net"
	"os"
)

type darwinFrontendPeer struct {
	pid   int
	start C.struct_process_start
}

func nativeFrontendPeer() (frontendPeer, error) {
	pid := os.Getppid()
	peer := &darwinFrontendPeer{pid: pid}
	var childStart C.struct_process_start
	if pid <= 1 ||
		C.process_start_time(C.int(pid), &peer.start) == 0 ||
		C.process_start_time(C.int(os.Getpid()), &childStart) == 0 ||
		!earlierProcess(peer.start, childStart) || !peer.alive() {
		return nil, errors.New("cannot establish the original Frontend process")
	}
	return peer, nil
}

func earlierProcess(first, second C.struct_process_start) bool {
	return first.seconds < second.seconds || first.seconds == second.seconds && first.micros < second.micros
}

func (p *darwinFrontendPeer) alive() bool {
	var observed C.struct_process_start
	return os.Getppid() == p.pid &&
		C.process_start_time(C.int(p.pid), &observed) != 0 &&
		p.start.seconds == observed.seconds && p.start.micros == observed.micros
}

func (p *darwinFrontendPeer) close() {}

func (p *darwinFrontendPeer) owns(conn net.Conn) bool {
	local, remote, ok := frontendTCPAddrs(conn)
	return ok && p.alive() && darwinOwnsReverseTCP(p.pid, local, remote) && p.alive()
}

func (p *darwinFrontendPeer) ownsCore(conn net.Conn) bool {
	local, remote, ok := ipv4TCPAddrs(conn)
	return ok && (local.IP.Equal(remote.IP) || local.IP.IsLoopback() && remote.IP.IsLoopback()) && p.alive() && darwinOwnsReverseTCP(p.pid, local, remote) &&
		darwinOwnsReverseTCP(os.Getpid(), remote, local) && p.alive()
}

func darwinOwnsReverseTCP(pid int, local, remote *net.TCPAddr) bool {
	return C.owns_accepted_peer(C.int(pid),
		C.uint32_t(binary.BigEndian.Uint32(local.IP.To4())), C.uint16_t(local.Port),
		C.uint32_t(binary.BigEndian.Uint32(remote.IP.To4())), C.uint16_t(remote.Port)) != 0
}
