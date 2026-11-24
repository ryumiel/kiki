import { createContext, useContext } from "react";
import { createStore } from "zustand";
import type { XaiSettings } from "../../contracts/XaiSettings";
import type { ProcessStatus, RioPreferences } from "../../core/processApi";
import type { RioProviderControls } from "../views/RioProviderControls";

export class ProviderSaveUnchanged extends Error {}

type Edit<T> = { before: T; value: T };
export type GrokEdits = Partial<Record<keyof XaiSettings, Edit<string | null>>>;
type ServiceRecovery = {
  preferences: RioPreferences;
  grok: XaiSettings | null;
};
export interface ProviderApplyRecord extends ServiceRecovery {
  baseline?: {
    preferences: RioPreferences;
    grok: XaiSettings;
    recovery: ServiceRecovery | null;
  };
  phase:
    | "applying"
    | "check"
    | "unread"
    | "reset-unconfirmed"
    | "recovered"
    | "service";
  settled?: {
    outcome: "rejected" | "acknowledged" | "invalid-path";
    recovery: ServiceRecovery | null;
  };
}

export const createProviderApplyStore = (
  readProcessStatus: () => Promise<ProcessStatus[]>,
) => {
  let generation = 0;
  let inFlight: Promise<void> | undefined;
  let recheck = false;
  let lastInput: ProcessStatus[] | undefined;
  return createStore<{
    operation: ProviderApplyRecord | null;
    acknowledgedDefaultPath?: string | null;
    providerEdit?: Edit<RioPreferences["provider"]>;
    pathEdit?: Edit<string>;
    edits: GrokEdits;
    displayed?: ProcessStatus;
    invalidateRead: () => void;
    refresh: () => Promise<void>;
    receive: (rows: ProcessStatus[]) => void;
  }>((set, get) => ({
    operation: null,
    edits: {},
    invalidateRead: () => {
      ++generation;
    },
    refresh: () => {
      recheck = true;
      if (!inFlight) {
        inFlight = (async () => {
          try {
            do {
              recheck = false;
              const read = generation;
              const rows = await readProcessStatus().catch(() => null);
              if (read === generation && !recheck)
                set({ displayed: rows?.find((row) => row.name === "Rio") });
            } while (recheck);
          } finally {
            inFlight = undefined;
          }
        })();
      }
      return inFlight;
    },
    receive: (rows) => {
      if (rows === lastInput) return;
      const initial = lastInput === undefined;
      lastInput = rows;
      if (!initial || rows.length) void get().refresh();
    },
  }));
};

export const settingsSections = [
  "Audio & speech",
  "Push-to-talk",
  "AI provider",
  "DCS World",
  "VR overlay",
  "Services & startup",
] as const;
export type SettingsSection = (typeof settingsSections)[number];
export const SettingsNavigation = createContext<{
  section: SettingsSection;
  providerApply?: ReturnType<typeof createProviderApplyStore>;
  ProviderControls?: typeof RioProviderControls;
  select: (section: SettingsSection) => void;
} | null>(null);
export const useSettingsNavigation = () => useContext(SettingsNavigation);
