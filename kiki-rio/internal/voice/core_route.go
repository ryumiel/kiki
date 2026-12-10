package voice

import (
	"context"
	"net/http"
	"sync/atomic"

	"github.com/coder/websocket"
	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
)

// coreRoute supplies the Core activity with state, control readiness, and
// optional peer proof. Provider adapters consume the bound turn instead.
type coreRoute interface {
	composeTurn(coreTurnInput) *dcsTurn
	readJSON(context.Context, string, object, int64, any) error
	openContextStream(context.Context) (*http.Response, error)
	connect(context.Context, *integrationDCSConn) (*websocket.Conn, error)
	coreReadyAt() *atomic.Int64
	coreControlGate() chan struct{}
	manualProof() func([]byte, string) bool
}

func readCoreContext(ctx context.Context, route coreRoute) (coreContext, error) {
	return coremodule.ReadSnapshot(ctx, route.readJSON)
}
