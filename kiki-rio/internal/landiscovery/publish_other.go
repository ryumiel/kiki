//go:build !windows && (!darwin || !cgo)

package landiscovery

import "context"

func publish(context.Context, advertisement) error { return nil }
