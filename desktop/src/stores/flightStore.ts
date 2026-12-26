import { create } from "zustand";
import type { CommsChangedPayload } from "../contracts/CommsChangedPayload";
import type { FlightContextChangedPayload } from "../contracts/FlightContextChangedPayload";
import type { PttState } from "../core/pttApi";
import type { AudioHealthPayload } from "./types";

export interface FlightState {
  comms: CommsChangedPayload | null;
  flightContext: FlightContextChangedPayload | null;
  pttState: PttState | null;
  audioHealth: AudioHealthPayload | null;

  commitHydratedComms: (comms: CommsChangedPayload) => void;
  clearComms: () => void;
  commitHydratedFlightContext: (
    flightContext: FlightContextChangedPayload,
  ) => void;
  commitHydratedPttState: (pttState: PttState) => void;
  commitHydratedAudioHealth: (audioHealth: AudioHealthPayload) => void;
  applyCommsEvent: (comms: CommsChangedPayload, shouldApply: boolean) => void;
  applyFlightContextEvent: (
    flightContext: FlightContextChangedPayload,
    shouldApply: boolean,
  ) => void;
  applyPttStateEvent: (pttState: PttState, shouldApply: boolean) => void;
  applyAudioHealthEvent: (audioHealth: AudioHealthPayload) => void;
  reset: () => void;
}

const initialState = {
  comms: null,
  flightContext: null,
  pttState: null,
  audioHealth: null,
};

export const useFlightStore = create<FlightState>((set) => ({
  ...initialState,

  commitHydratedComms: (comms) => {
    set({ comms });
  },

  clearComms: () => {
    set({ comms: null });
  },

  commitHydratedFlightContext: (flightContext) => {
    set({ flightContext });
  },

  commitHydratedPttState: (pttState) => {
    set({ pttState });
  },

  commitHydratedAudioHealth: (audioHealth) => {
    set({ audioHealth });
  },

  applyCommsEvent: (comms, shouldApply) => {
    if (shouldApply) {
      set({ comms });
    }
  },

  applyFlightContextEvent: (flightContext, shouldApply) => {
    if (shouldApply) {
      set({ flightContext });
    }
  },

  applyPttStateEvent: (pttState, shouldApply) => {
    if (shouldApply) {
      set({ pttState });
    }
  },

  applyAudioHealthEvent: (audioHealth) => {
    set({ audioHealth });
  },

  reset: () => {
    set(initialState);
  },
}));
