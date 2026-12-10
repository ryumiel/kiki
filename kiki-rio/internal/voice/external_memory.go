package voice

import (
	"context"

	"github.com/ryumiel/kiki/kiki-rio/internal/externalmemory"
)

type externalMemoryKey struct{}

// WithExternalMemory binds the private worker's snapshot to foreground General
// OpenAI. The voice service never performs Git or custody I/O.
func WithExternalMemory(ctx context.Context, memory *externalmemory.Runtime) context.Context {
	return context.WithValue(ctx, externalMemoryKey{}, memory)
}

func externalReplyDetail(detail externalmemory.Detail) string {
	switch detail {
	case externalmemory.Brief:
		return "\n\nFor this reply, prefer a concise answer when the user's request permits it."
	case externalmemory.Detailed:
		return "\n\nFor this reply, use the external detail preference in place of the default brief style. Prefer a detailed explanation when the user's request permits it."
	default:
		return ""
	}
}
