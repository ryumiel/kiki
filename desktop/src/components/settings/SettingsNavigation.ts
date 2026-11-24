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
  needsOwnerRead?: boolean;
  acknowledgedProvider?: RioPreferences["provider"];
  confirmedLaunch?: string;
};

function retiredAfter(retired: ReadonlySet<string>, launch?: string) {
  return launch ? new Set(retired).add(launch) : retired;
}

// The Integration shell retains admitted work and its launch evidence across presentations.
export const createProviderApplyStore = (
  readProcessStatus: () => Promise<ProcessStatus[]>,
) => {
  // Exit is terminal for a native launch ID, even after another launch starts.
  const exitedLaunches = new Set<string>();
  let readGeneration = 0;
  let inFlight: Promise<ProcessStatus[] | null> | undefined;
  let recheck = false;
  let lastInput: ProcessStatus[] | undefined;
  return createStore<{
    operation: ProviderApplyRecord | null;
    unknownActivation: ActivationEvidence | null;
    retired: ReadonlySet<string>;
    retire: (launch: string) => void;
    restore: (launch: string) => void;
    displayed?: ProcessStatus;
    processConfirmed: boolean;
    invalidateRead: () => void;
    refresh: () => Promise<ProcessStatus[] | null>;
    receive: (rows: ProcessStatus[]) => void;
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
        const retired = new Set(get().retired);
        retired.delete(record.launch);
        set({ retired, operation: null });
      }
    },
    processConfirmed: false,
    invalidateRead: () => {
      ++readGeneration;
      recheck = false;
    },
    refresh: async () => {
      const callerGeneration = readGeneration;
      recheck = true;
      const read = async () => {
        const generation = readGeneration;
        const { operation, unknownActivation: evidence } = get();
        const rows = await readProcessStatus().catch(() => null);
        if (
          generation !== readGeneration ||
          operation !== get().operation ||
          evidence !== get().unknownActivation
        )
          return null;
        if (!rows) {
          set({ processConfirmed: false });
          return null;
        }
        const rio = rows.find((p) => p.name === "Rio");
        const { retired } = get();
        const voice = rio?.rio_voice;
        if (voice?.state === "process_exited") exitedLaunches.add(voice.launch);
        else if (voice && exitedLaunches.has(voice.launch)) {
          set({ processConfirmed: false });
          return null;
        }
        let activation = evidence;
        let obsolete = retired;
        if (rio?.state === "Stopped") {
          obsolete = retiredAfter(
            retiredAfter(retired, get().displayed?.rio_voice?.launch),
            evidence?.confirmedLaunch ?? evidence?.firstLaunch,
          );
          activation = evidence?.needsOwnerRead ? evidence : null;
        } else if (
          rio?.state === "Running" &&
          voice?.launch &&
          voice.state !== "process_exited" &&
          !retired.has(voice.launch) &&
          evidence
        ) {
          if (evidence.acknowledgedProvider === voice.provider) {
            if (voice.launch !== evidence.confirmedLaunch) {
              obsolete = retiredAfter(retired, evidence.confirmedLaunch);
              activation = { ...evidence, confirmedLaunch: voice.launch };
            }
          } else if (!evidence.acknowledgedProvider) {
            if (!evidence.firstLaunch)
              activation = { ...evidence, firstLaunch: voice.launch };
            else if (
              !evidence.needsOwnerRead &&
              voice.launch !== evidence.firstLaunch
            ) {
              activation = null;
              obsolete = retiredAfter(retired, evidence.firstLaunch);
            }
          }
        }
        set({
          displayed: rio,
          unknownActivation: activation,
          retired: obsolete,
          processConfirmed: !recheck,
        });
        return rows;
      };
      if (!inFlight) {
        inFlight = (async () => {
          try {
            let rows: ProcessStatus[] | null = null;
            do {
              recheck = false;
              rows = await read();
            } while (recheck);
            return rows;
          } finally {
            inFlight = undefined;
          }
        })();
      }
      const rows = await inFlight;
      return callerGeneration === readGeneration ? rows : null;
    },
    receive: (rows) => {
      if (rows === lastInput) return;
      const initial = lastInput === undefined;
      lastInput = rows;
      if (initial && !rows.length) return;
      // Event and hydration snapshots have no ordering token. They only wake
      // the direct reader, including when the displayed launch is retired.
      void get().refresh();
    },
  }));
};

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
