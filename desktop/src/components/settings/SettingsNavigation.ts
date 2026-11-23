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

type ActivationEvidence = {
  firstLaunch?: string;
  acknowledgedProvider?: RioPreferences["provider"];
  confirmedLaunch?: string;
};

function retiredAfter(retired: ReadonlySet<string>, launch?: string) {
  return launch ? new Set(retired).add(launch) : retired;
}

// The Integration shell retains admitted work and its launch evidence across presentations.
export const createProviderApplyStore = () =>
  createStore<{
    operation: ProviderApplyRecord | null;
    unknownActivation: ActivationEvidence | null;
    retired: ReadonlySet<string>;
    retire: (launch: string) => void;
    restore: (launch: string) => void;
    observe: (rio?: ProcessStatus, direct?: ActivationEvidence | null) => void;
    confirmRejection: (
      record: ProviderApplyRecord,
      prefs: RioPreferences,
      runtime: { revision: string; xai: XaiSettings },
      rio?: ProcessStatus,
    ) => "wait" | undefined;
  }>((set, get) => ({
    operation: null,
    unknownActivation: null,
    retired: new Set(),
    retire: (launch) =>
      set((s) => ({ retired: retiredAfter(s.retired, launch) })),
    restore: (launch) =>
      set((s) => {
        const retired = new Set(s.retired);
        retired.delete(launch);
        return { retired };
      }),
    confirmRejection: (record, prefs, runtime, rio) => {
      if (
        !record.rejectedUnchanged ||
        !record.retiredForApply ||
        !record.launch ||
        record.expectedRevision !== runtime.revision ||
        prefs.provider !== record.previousPreferences.provider ||
        prefs.openai_auth_path !==
          record.previousPreferences.openai_auth_path ||
        (["model", "voice", "reasoning_effort"] as const).some(
          (k) => record.previousGrok[k] !== runtime.xai[k],
        )
      )
        return;
      if (!rio || (rio.state === "Running" && !rio.rio_voice)) return "wait";
      if (
        rio.state === "Running" &&
        rio.rio_voice?.launch === record.launch &&
        get().operation === record
      ) {
        get().restore(record.launch);
        set({ operation: null });
      }
    },
    observe: (rio, direct) => {
      const { unknownActivation: evidence, operation, retired } = get();
      if (!evidence || !rio) return;
      const voice = rio.rio_voice;
      if (evidence.acknowledgedProvider) {
        // Only a read started under this acknowledgment can establish a launch.
        if (direct !== evidence) return;
        if (rio.state === "Stopped") {
          set({
            unknownActivation: null,
            retired: retiredAfter(retired, evidence.confirmedLaunch),
          });
        } else if (
          rio.state === "Running" &&
          voice?.launch &&
          voice.state !== "process_exited" &&
          voice.provider === evidence.acknowledgedProvider &&
          !retired.has(voice.launch) &&
          voice.launch !== evidence.confirmedLaunch
        ) {
          set({
            unknownActivation: { ...evidence, confirmedLaunch: voice.launch },
            retired: retiredAfter(retired, evidence.confirmedLaunch),
          });
        }
        return;
      }
      if (operation && !operation.needsAttention) return;
      if (rio.state === "Stopped") {
        set({
          unknownActivation: null,
          retired: retiredAfter(retired, evidence.firstLaunch),
        });
      } else if (
        rio.state === "Running" &&
        voice?.launch &&
        voice.state !== "process_exited"
      ) {
        if (!evidence.firstLaunch)
          set({ unknownActivation: { firstLaunch: voice.launch } });
        else if (evidence.firstLaunch !== voice.launch)
          set({
            unknownActivation: null,
            retired: retiredAfter(retired, evidence.firstLaunch),
          });
      }
    },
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
