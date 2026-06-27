import { create } from "zustand";
import type { ConnectivityChangedPayload } from "../contracts/ConnectivityChangedPayload";
import type { ProcessStatus } from "../core/processApi";

export interface ConnectivityState {
  connectivity: ConnectivityChangedPayload | null;
  processStatus: ProcessStatus[];

  commitHydratedConnectivity: (
    connectivity: ConnectivityChangedPayload,
  ) => void;
  commitHydratedProcessStatus: (processStatus: ProcessStatus[]) => void;
  applyConnectivityEvent: (
    connectivity: ConnectivityChangedPayload,
    shouldApply: boolean,
  ) => void;
  applyProcessStatusEvent: (
    processStatus: ProcessStatus[],
    shouldApply: boolean,
  ) => void;
  reset: () => void;
}

const initialState = {
  connectivity: null,
  processStatus: [],
};

export const useConnectivityStore = create<ConnectivityState>((set) => ({
  ...initialState,

  commitHydratedConnectivity: (connectivity) => {
    set({ connectivity });
  },

  commitHydratedProcessStatus: (processStatus) => {
    set({ processStatus });
  },

  applyConnectivityEvent: (connectivity, shouldApply) => {
    if (shouldApply) {
      set({ connectivity });
    }
  },

  applyProcessStatusEvent: (processStatus, shouldApply) => {
    if (shouldApply) {
      set({ processStatus });
    }
  },

  reset: () => {
    set(initialState);
  },
}));
