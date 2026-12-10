package riocomposition

import (
	"github.com/ryumiel/kiki/kiki-rio/internal/externalmemory"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
)

// MemoryPolicy snapshots the external reply preference at input admission.
func MemoryPolicy(memory *externalmemory.Runtime) interaction.Policy {
	policy := kikiapp.GeneralPolicy()
	policy.Capture = func() interaction.Preference {
		snapshot := memory.Snapshot()
		if snapshot.Revision == "" {
			return interaction.Preference{}
		}
		return interaction.Preference{
			Instructions: externalReplyDetail(snapshot.Detail),
			Observe:      func() { memory.Observe(snapshot) },
		}
	}
	return policy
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
