import type { UnifiedState } from "../core/coreApi";

export function coreContext(id: string): NonNullable<UnifiedState["context"]> {
  const binding = {
    core_instance_id: id,
    generation: 0,
    mission_id: null,
    player_revision: 0,
  };
  return {
    version: 1,
    context_protocol: 1,
    binding,
    lifecycle: {
      ...binding,
      status: "unknown",
      producer_epoch: null,
      reason: "startup",
      reference_revision: 0,
    },
    observation_id: "startup",
    aircraft: null,
    sources: [],
    reference_revision: 0,
  };
}
