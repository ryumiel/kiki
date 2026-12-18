package voice

import (
	"context"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

const (
	observationPath   = "memories/observations.md"
	pendingName       = "rio-primary-pending.json"
	feedbackHeader    = "---\ncategory: feedback\n---\n\n"
	designationSuffix = ".instruction-designations.json"
)

var errMemory = sources.ErrInvalid
var errScanLimit = memory.ErrScanLimit

func loadMemory(ctx context.Context, name string) (*memory.Registry, error) {
	return memory.FixtureLocal(ctx, name, instructionPolicy)
}
func reloadMemory(ctx context.Context, name string, r *memory.Registry) (*memory.Registry, error) {
	return memory.Reload(ctx, name, r, instructionPolicy)
}
func applyFixture(j *memory.Job, ctx context.Context, raw string) string {
	return saveMemory(ctx, j, raw)["status"].(string)
}

// Compute the expected commit message from the admitted facts, before the
// worker runs. The command recorder then checks the complete argv and stdin.
type expectedCommit struct {
	Job, Repository, Grant, Branch, Base, Generation, Evidence, Path, Blob string
	Maintenance                                                            bool
}

func (c expectedCommit) identity() string {
	id := memory.Digest(c.Job, c.Repository, c.Grant, c.Branch, c.Base, c.Generation, c.Evidence, c.Path, c.Blob)
	if c.Maintenance {
		return memory.Digest("maintenance", id)
	}
	return id
}
