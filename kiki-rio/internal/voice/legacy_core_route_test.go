package voice

import (
	"context"
	"errors"
	"net/http"
	"strings"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
	"github.com/ryumiel/kiki/kiki-rio/internal/corewire"
)

type coreBinding = corewire.Binding
type coreContext = corewire.Snapshot
type observationProof = corewire.Proof
type dcsObservation = corewire.Observation

func decodeObservationProof(value any) (observationProof, bool) {
	return corewire.DecodeProof(value)
}

// The module tests use authenticated HTTP independently of the voice service.
type moduleHTTP struct {
	state, stateAddr, token string
	client                  *http.Client
}

func newModuleHTTP(state, token string) (*moduleHTTP, error) {
	endpoint, err := coremodule.Endpoint(state, "http", false)
	if err != nil || strings.TrimSpace(token) == "" {
		return nil, errors.New("invalid fixture endpoint or token")
	}
	client, _ := coremodule.HTTPClients(providerIOTimeout)
	return &moduleHTTP{state: strings.TrimSuffix(endpoint.String(), "/"), stateAddr: endpoint.Host, token: token, client: client}, nil
}

func (d *moduleHTTP) readContext(ctx context.Context) (coreContext, error) {
	return corewire.ReadSnapshot(ctx, d.readJSON)
}

func (d *moduleHTTP) readJSON(ctx context.Context, path string, request object, limit int64, result any) error {
	return coremodule.ReadJSON(ctx, d.client, d.state, d.token, path, request, limit, result)
}

func (t *moduleFixture) callCoreTool(ctx, settlement context.Context, call calls.Call, args object, baseline coreContext, pending **dcsObservation) object {
	return t.core.Call(ctx, t.route.readJSON, t.writePermit(settlement), t.invocation(call), args, baseline, pending)
}

func (t *moduleFixture) qualifyResult(ctx context.Context, call calls.Call, result object, pending *dcsObservation) object {
	if !t.readOnly(call.Name) || pending == nil {
		return result
	}
	return t.core.QualifyResult(ctx, t.route.readJSON, result, pending)
}

func (t *moduleFixture) loadCoreCatalog(ctx context.Context, baseline coreContext) error {
	return t.core.LoadCatalog(ctx, t.route.readJSON, baseline)
}

type ownedCoreCatalog = coremodule.Catalog

type moduleFixture struct {
	core      coremodule.Turn
	route     *moduleHTTP
	ctx       context.Context
	actions   bool
	authority context.Context
	dispatch  providerDispatch
}

func (t *moduleFixture) verifyBinding() (*coreContext, error) {
	return t.core.Verify(t.ctx, t.route.readJSON, nil)
}
func (t *moduleFixture) availableTools(followup, read bool) []object {
	return t.core.Tools(followup, read, t.writePermit(nil))
}
func (t *moduleFixture) observationCurrent() bool {
	return t.core.ObservationCurrent(t.ctx, t.route.readJSON)
}
func (t *moduleFixture) readOnly(name string) bool {
	descriptor, ok := t.core.Bind(name)
	return ok && descriptor["readOnly"] == true
}
func (t *moduleFixture) writePermit(settlement context.Context) corewire.WritePermit {
	permit := corewire.WritePermit{Granted: t.actions, Authority: t.authority, Claim: t.dispatch.start}
	if t.authority != nil {
		permit.Settlement = func() (context.Context, context.CancelFunc) {
			ctx, cancel := context.WithCancel(settlement)
			stop := context.AfterFunc(t.authority, cancel)
			return ctx, func() {
				stop()
				cancel()
			}
		}
	}
	return permit
}

func (t *moduleFixture) handle(settlement context.Context, call calls.Call) object {
	return t.core.Invoke(t.ctx, t.route.readJSON, providerIOTimeout, t.writePermit(settlement), t.invocation(call))
}

func (t *moduleFixture) currentResult(call calls.Call, result object) object {
	return t.core.CurrentResult(t.ctx, t.route.readJSON, t.invocation(call), result)
}

func (t *moduleFixture) invocation(c calls.Call) corewire.Invocation {
	return corewire.Invocation{Name: c.Name, ID: c.Native().Call, Arguments: c.Arguments, ReadOnly: t.readOnly(c.Name)}
}
