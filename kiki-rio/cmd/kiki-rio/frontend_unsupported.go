//go:build !windows && (!darwin || !cgo)

package main

import "errors"

func nativeFrontendPeer() (frontendPeer, error) {
	return nil, errors.New("Frontend General process ownership is unavailable on this build")
}
