//go:build !windows && (!darwin || !cgo)

package lifecycle

import (
	"context"
	"io"
)

func requireDetached() error { return errUnsupported }

func newNative() (native, error)                { return native{}, errUnsupported }
func (n native) listen() (localListener, error) { return nil, errUnsupported }
func (n native) lock(string) (io.Closer, error) { return nil, errUnsupported }
func (n native) dial(context.Context, bool) (stream, retirement, error) {
	return nil, nil, errUnsupported
}
func (n native) spawn(string, []string) (<-chan error, error) { return nil, errUnsupported }
