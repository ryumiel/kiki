import { getVersion } from "@tauri-apps/api/app";
import { create } from "zustand";
import type { ViewTab } from "../components/layout/Sidebar";
import * as processApi from "../core/processApi";
import type { PttTxSlot } from "../core/pttApi";
import * as pttApi from "../core/pttApi";
import { showToast } from "./toastStore";

export interface UiState {
  // Local UI state
  activeTab: ViewTab;
  appVersion: string;
  appMode: string;
  stateViewerOpen: boolean;
  stateViewerData: Record<string, unknown> | null;
  copyFeedback: string;
  devPttOverrides: Record<PttTxSlot, boolean>;
  settingsScrollTarget: string | null;

  // Actions
  setActiveTab: (tab: ViewTab) => void;
  setStateViewerOpen: (open: boolean) => void;
  setStateViewerData: (data: Record<string, unknown> | null) => void;
  setCopyFeedback: (msg: string) => void;
  setSettingsScrollTarget: (target: string | null) => void;
  toggleDevPtt: (channel: PttTxSlot) => Promise<void>;
  initialize: () => Promise<void>;
}

export const useUiStore = create<UiState>((set, get) => ({
  activeTab: "launch-readiness",
  appVersion: "",
  appMode: "",
  stateViewerOpen: false,
  stateViewerData: null,
  copyFeedback: "Copy JSON",
  devPttOverrides: { TX1: false, TX2: false, TX3: false, TX4: false },
  settingsScrollTarget: null,

  setActiveTab: (tab: ViewTab) => set({ activeTab: tab }),
  setStateViewerOpen: (open) => set({ stateViewerOpen: open }),
  setStateViewerData: (data) => set({ stateViewerData: data }),
  setCopyFeedback: (msg) => set({ copyFeedback: msg }),
  setSettingsScrollTarget: (target) => set({ settingsScrollTarget: target }),

  toggleDevPtt: async (channel) => {
    const current = get().devPttOverrides[channel];
    const newState = !current;
    set((state) => ({
      devPttOverrides: { ...state.devPttOverrides, [channel]: newState },
    }));
    try {
      await pttApi.simulatePtt(channel, newState);
    } catch (e) {
      console.error("Failed to simulate PTT:", e);
      showToast("error", "Failed to simulate PTT");
      set((state) => ({
        devPttOverrides: { ...state.devPttOverrides, [channel]: current },
      }));
    }
  },

  initialize: async () => {
    try {
      const version = await getVersion();
      set({ appVersion: version });
    } catch (e) {
      console.error("Failed to get app version:", e);
      showToast("error", "Failed to get app version");
    }

    try {
      const mode = await processApi.getAppMode();
      set({ appMode: mode });
    } catch (e) {
      console.error("Failed to get app mode:", e);
      showToast("error", "Failed to get app mode");
    }
  },
}));
