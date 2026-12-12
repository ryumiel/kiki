import { create } from "zustand";
import type { UnifiedState } from "../core/coreApi";

export function coreId(state: UnifiedState | null) {
  return state?.context?.lifecycle.core_instance_id || undefined;
}

export interface WorldState {
  coreState: UnifiedState | null;
  _worldRevision: number;

  commitRawState: (
    coreState: UnifiedState,
    beforeCommit?: () => void,
    source?: "snapshot" | "event",
  ) => boolean;
  reset: () => void;
}

const initialState = {
  coreState: null,
  _worldRevision: 0,
};

export const useWorldStore = create<WorldState>((set, get) => ({
  ...initialState,

  commitRawState: (coreState, beforeCommit, source = "event") => {
    const current = coreId(get().coreState);
    const incoming = coreId(coreState);
    const accepted =
      incoming === current
        ? coreState.revision >= get()._worldRevision
        : source === "snapshot" && incoming !== undefined;
    if (accepted) {
      beforeCommit?.();
      set({
        coreState,
        _worldRevision: coreState.revision,
      });
      return true;
    }
    return false;
  },

  reset: () => {
    set(initialState);
  },
}));
