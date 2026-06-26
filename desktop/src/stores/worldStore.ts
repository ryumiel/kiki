import { create } from "zustand";
import type { UnifiedState } from "../core/coreApi";

export interface WorldState {
  coreState: UnifiedState | null;
  _worldRevision: number;

  commitRawState: (coreState: UnifiedState) => boolean;
  reset: () => void;
}

const initialState = {
  coreState: null,
  _worldRevision: 0,
};

export const useWorldStore = create<WorldState>((set, get) => ({
  ...initialState,

  commitRawState: (coreState) => {
    if (coreState.revision >= get()._worldRevision) {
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
