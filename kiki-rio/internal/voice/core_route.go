package voice

import (
	"context"
	"sync/atomic"

	"github.com/coder/websocket"
)

// coreRoute supplies the Core activity with state, control readiness, and
// optional peer proof. Provider adapters consume the bound turn instead.
type coreRoute interface {
	composeTurn(coreTurnInput) *dcsTurn
	readJSON(context.Context, string, object, int64, any) error
	readContext(context.Context) (coreContext, error)
	watchContext(context.Context, chan<- struct{}, func(*coreContext) bool, ...func(string, string) bool)
	connect(context.Context, *integrationDCSConn) (*websocket.Conn, error)
	coreReadyAt() *atomic.Int64
	coreControlGate() chan struct{}
	manualProof() func([]byte, string) bool
}
