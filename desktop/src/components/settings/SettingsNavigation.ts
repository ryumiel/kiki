import { createContext, useContext } from "react";
import { createStore } from "zustand";
import type { XaiSettings } from "../../contracts/XaiSettings";
import type { ProcessStatus, RioPreferences } from "../../core/processApi";
import type { RioProviderControls } from "../views/RioProviderControls";

export class ProviderSaveUnchanged extends Error {}

export interface ProviderApplyRecord {
  sessionId: string | null;
  expectedRevision: string;
  preferences: RioPreferences;
  grok: XaiSettings | null;
  previousGrok: XaiSettings;
  launch: string | undefined;
  savedRevision: string | null;
  previousPreferences: RioPreferences;
  rioStep: "pending" | "submitted" | "confirmed";
  needsAttention: boolean;
  retiredForApply: boolean;
  rejectedUnchanged: boolean;
}

// The Integration shell retains only admitted work across Settings presentations.
export const createProviderApplyStore = () =>
  createStore<{
    operation: ProviderApplyRecord | null;
    unknownActivation: {
      firstLaunch?: string;
      acknowledged?: {
        provider: RioPreferences["provider"];
        priorObservation?: ProcessStatus;
      };
    } | null;
  }>(() => ({
    operation: null,
    unknownActivation: null,
  }));

export const settingsSections = [
  "Audio",
  "Push-to-talk",
  "Runtime",
  "AI provider",
] as const;
export type SettingsSection = (typeof settingsSections)[number];
export const SettingsNavigation = createContext<{
  section: SettingsSection;
  providerApply?: ReturnType<typeof createProviderApplyStore>;
  ProviderControls?: typeof RioProviderControls;
  select: (section: SettingsSection) => void;
} | null>(null);
export const useSettingsNavigation = () => useContext(SettingsNavigation);
