package main

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"os"

	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

type frontendPeer interface {
	owns(net.Conn) bool
	ownsCore(net.Conn) bool
	close()
}

func frontendLifetime(stdin io.Reader) (*os.File, error) {
	pipe, ok := stdin.(*os.File)
	if !ok {
		return nil, errors.New("Frontend General requires an inherited stdin pipe")
	}
	info, err := pipe.Stat()
	if err != nil || info.Mode()&os.ModeNamedPipe == 0 {
		return nil, errors.New("Frontend General requires an inherited stdin pipe")
	}
	return pipe, nil
}

func serveFrontend(ctx context.Context, address, credential string, stdin io.Reader, stdout io.Writer, serve providerServer) error {
	return serveSupervised(ctx, address, stdin, stdout, func(ctx context.Context, ln net.Listener, _ frontendPeer) error {
		return serve(ctx, ln, credential)
	})
}

func serveIntegrationDCS(ctx context.Context, address string, stdin io.Reader, stdout io.Writer, route *voice.DCSRoute, serve func(context.Context, net.Listener) error) error {
	return serveSupervised(ctx, address, stdin, stdout, func(ctx context.Context, ln net.Listener, parent frontendPeer) error {
		return serve(ctx, voice.IntegrationDCSListener(ctx, ln, route, parent.owns, parent.ownsCore))
	})
}

func serveSupervised(ctx context.Context, address string, stdin io.Reader, stdout io.Writer, serve func(context.Context, net.Listener, frontendPeer) error) error {
	pipe, err := frontendLifetime(stdin)
	if err != nil {
		return err
	}
	defer pipe.Close()
	parent, err := nativeFrontendPeer()
	if err != nil {
		return err
	}
	defer parent.close()

	ctx, retire := voice.WithFrontendLifetime(ctx, pipe, parent.owns)
	defer retire()
	ln, err := net.Listen("tcp4", address)
	if err != nil {
		return err
	}
	defer ln.Close()
	if _, err := fmt.Fprintf(stdout, "Kiki Rio v3 listening on %s\n", ln.Addr()); err != nil {
		return err
	}
	return serve(ctx, ln, parent)
}

func frontendTCPAddrs(conn net.Conn) (local, remote *net.TCPAddr, ok bool) {
	local, remote, ok = ipv4TCPAddrs(conn)
	return local, remote, ok && local.IP.IsLoopback() && remote.IP.IsLoopback()
}

func ipv4TCPAddrs(conn net.Conn) (local, remote *net.TCPAddr, ok bool) {
	local, localOK := conn.LocalAddr().(*net.TCPAddr)
	remote, remoteOK := conn.RemoteAddr().(*net.TCPAddr)
	if !localOK || !remoteOK {
		return nil, nil, false
	}
	return local, remote, local.IP.To4() != nil && remote.IP.To4() != nil &&
		local.Port != 0 && remote.Port != 0
}
