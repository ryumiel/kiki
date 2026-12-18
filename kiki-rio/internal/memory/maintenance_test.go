package memory

import (
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

// Decision tests use a live registration with stable directory identities.
// An unborn Primary also supports snapshot admission without a Git object.
func maintenancePin(t *testing.T) Reference {
	t.Helper()
	r := decisionRegistry(t, &Source{SourceRef: &sources.SourceRef{ID: "personal", Root: t.TempDir(), Kind: "primary", Branch: "main", Permission: "read_write"}})
	p := r.Sources[0]
	ref := Reference{source: p, branch: p.Branch, repository: "local", revision: "before"}
	if !ref.Valid() || !p.writeBound() {
		t.Fatal("missing live registration")
	}
	return ref
}

func (g *gitRequests) acceptExternal(r *Registry, previous, external string) {
	g.t.Helper()
	root := r.Sources[0].Root
	const dest = "https://example.invalid/profile"
	g.Expect(root, 1, "commit\n", "cat-file", "-t", previous)
	g.Tip(root, "main", external, 1)
	g.Clean(root, 1)
	g.Origin(root, dest, 1)
	done := g.transfers(r.Sources[0], listOrigin(dest, external))
	requestSync(g.t, r, "sync", "up_to_date")
	done()
	if r.Sources[0].baseline.Load().commit != external {
		g.t.Fatal("external edit not adopted")
	}
}
