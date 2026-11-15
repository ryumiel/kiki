import { getCurrentWindow } from "@tauri-apps/api/window";
import { useCallback, useEffect, useRef, useState } from "react";
import type { SettingsPresentationVisibility } from "../contracts/SettingsPresentationVisibility";
import { openFrontendSettings } from "./deploymentApi";
import {
  type SettingsHostAdapter,
  settingsAdapter,
  settingsLifecycle,
} from "./settingsHost";

type View = {
  generation: number;
  presentation: string | null;
  adapter: SettingsHostAdapter | null;
  error: string | null;
};

const generationKey = "kiki.settings.view-generation";
let generation = 0;

function nextViewGeneration() {
  const previous = Number(sessionStorage.getItem(generationKey) ?? 0);
  generation = Math.max(previous || 0, generation) + 1;
  sessionStorage.setItem(generationKey, String(generation));
  return generation;
}

export function useSettingsSession(
  active: boolean,
  frontend = false,
  enabled = true,
  openingSuspended?: () => boolean,
) {
  const [visibility, setVisibility] =
    useState<SettingsPresentationVisibility | null>(null);
  const [view, setView] = useState<View | null>(null);
  const current = useRef<View | null>(null);
  const resume = useCallback(() => {
    // Reconsider the last native visibility after a pending selection settles.
    if (!current.current)
      setVisibility((previous) => previous && { ...previous });
  }, []);

  const retire = useCallback(() => {
    const previous = current.current;
    if (!previous) return;
    current.current = null;
    setView(null);
    void settingsLifecycle
      .retireSettingsView(previous.generation)
      .catch(() => {});
  }, []);

  useEffect(() => {
    if (!enabled) return;
    let mounted = true;
    let observed = -1;
    let dispose: (() => void) | undefined;
    setVisibility(null);
    function accept(payload: SettingsPresentationVisibility) {
      if (!mounted || payload.revision <= observed) return;
      const previouslyObserved = observed >= 0;
      observed = payload.revision;
      if (previouslyObserved || !payload.visible) retire();
      setVisibility(payload);
    }
    async function observe() {
      const window = getCurrentWindow();
      dispose = await window.listen<SettingsPresentationVisibility>(
        "settings-presentation-visibility",
        ({ payload }) => accept(payload),
      );
      if (!mounted) {
        dispose();
        return;
      }
      accept(await settingsLifecycle.getPresentationVisibility());
    }
    void observe().catch(() => {
      if (mounted && observed === -1) {
        retire();
        setVisibility({ visible: false, revision: 0 });
      }
    });
    return () => {
      mounted = false;
      dispose?.();
    };
  }, [enabled, retire]);

  useEffect(() => {
    if (!enabled || !active || !visibility?.visible || openingSuspended?.())
      return;
    const presentationRevision = visibility.revision;
    const opening: View = {
      generation: nextViewGeneration(),
      presentation: null,
      adapter: null,
      error: null,
    };
    current.current = opening;
    setView({ ...opening });

    const isCurrent = () => current.current === opening;
    async function establish() {
      if (frontend) {
        const presentation = await openFrontendSettings(
          opening.generation,
          presentationRevision,
        );
        if (!isCurrent()) return;
        opening.presentation = presentation;
        setView({ ...opening });
      }
      const session = await settingsLifecycle.openSession(
        opening.generation,
        presentationRevision,
      );
      if (!isCurrent()) {
        await settingsLifecycle.closeSession(session.session_id);
        return;
      }
      opening.adapter = settingsAdapter(session.session_id, isCurrent);
      setView({ ...opening });
      if (frontend) {
        await settingsLifecycle.waitForDisconnect(session.session_id);
        if (isCurrent()) {
          retire();
          setView({
            ...opening,
            presentation: null,
            adapter: null,
            error:
              "Local Integration disconnected. Reopen Settings to reconnect.",
          });
        }
      }
    }
    void establish().catch(() => {
      if (isCurrent()) {
        opening.adapter = null;
        opening.error = "Local Integration settings are unavailable.";
        setView({ ...opening });
      }
    });
    const onPageHide = () => {
      if (isCurrent()) retire();
    };
    window.addEventListener("pagehide", onPageHide);
    return () => {
      window.removeEventListener("pagehide", onPageHide);
      if (isCurrent()) retire();
    };
  }, [active, enabled, frontend, openingSuspended, retire, visibility]);

  return { view, retire, resume };
}
