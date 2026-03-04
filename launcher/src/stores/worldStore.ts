import { create } from "zustand";
import { listen } from "@tauri-apps/api/event";
import * as coreApi from "../core/coreApi";
import * as pttApi from "../core/pttApi";
import type { UnifiedState } from "../core/coreApi";
import type { ProcessStatus } from "../core/processApi";
import type { PttState, CapturedBinding } from "../core/pttApi";
import type { AudioHealthPayload } from "./types";

export interface WorldState {
  // Server-authoritative world model
  coreState: UnifiedState | null;
  coreConnected: boolean;
  processStatus: ProcessStatus[];
  pttState: PttState | null;
  audioHealth: AudioHealthPayload | null;

  // Internal revision tracking for race-condition prevention
  _worldRevision: number;

  // Actions
  initialize: () => Promise<() => void>;
}

export const useWorldStore = create<WorldState>((set, get) => ({
  coreState: null,
  coreConnected: false,
  processStatus: [],
  pttState: null,
  audioHealth: null,
  _worldRevision: 0,

  initialize: async () => {
    const unlisteners: (() => void)[] = [];

    // Subscribe to world-model-changed push events
    const unlistenWorld = await listen<UnifiedState>("world-model-changed", (event) => {
      const incoming = event.payload;
      const current = get()._worldRevision;
      // Revision-gated merge: only apply if newer or same (server is authoritative)
      if (incoming.revision >= current) {
        set({
          coreState: incoming,
          coreConnected: true,
          _worldRevision: incoming.revision,
        });
      }
    });
    unlisteners.push(unlistenWorld);

    // Subscribe to process-status-changed push events
    const unlistenProcess = await listen<ProcessStatus[]>("process-status-changed", (event) => {
      set({ processStatus: event.payload });
    });
    unlisteners.push(unlistenProcess);

    // Subscribe to ptt-state-changed push events
    const unlistenPtt = await listen<PttState>("ptt-state-changed", (event) => {
      set({ pttState: event.payload });
    });
    unlisteners.push(unlistenPtt);

    // Subscribe to audio-health push events
    const unlistenAudio = await listen<AudioHealthPayload>("audio-health", (event) => {
      set({ audioHealth: event.payload });
    });
    unlisteners.push(unlistenAudio);

    // Subscribe to ptt-binding-captured push events
    // When a joystick button is captured during PTT bind mode, persist the binding
    const unlistenCaptured = await listen<CapturedBinding>("ptt-binding-captured", async (event) => {
      const { channel, binding } = event.payload;
      try {
        await pttApi.setPttBinding(channel, binding);
      } catch (e) {
        console.error("Failed to persist captured PTT binding:", e);
      }
    });
    unlisteners.push(unlistenCaptured);

    // Initial fetch with revision gating to prevent race conditions
    try {
      const state = await coreApi.getState();
      const current = get()._worldRevision;
      if (state.revision >= current) {
        set({
          coreState: state,
          coreConnected: true,
          _worldRevision: state.revision,
        });
      }
    } catch {
      set({ coreConnected: false, coreState: null });
    }

    return () => {
      unlisteners.forEach((u) => u());
    };
  },
}));
