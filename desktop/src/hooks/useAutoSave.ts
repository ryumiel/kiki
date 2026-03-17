import { useEffect, useRef, useState } from "react";
import { showToast } from "../stores/toastStore";

interface UseAutoSaveOptions {
  debounceMs?: number;
  enabled?: boolean;
}

interface UseAutoSaveResult {
  saving: boolean;
  lastError: string | null;
}

export function useAutoSave<T>(
  saveFn: (data: T) => Promise<void>,
  data: T,
  opts?: UseAutoSaveOptions,
): UseAutoSaveResult {
  const debounceMs = opts?.debounceMs ?? 500;
  const enabled = opts?.enabled ?? false;

  const [saving, setSaving] = useState(false);
  const [lastError, setLastError] = useState<string | null>(null);

  // Guard against concurrent saves
  const savingRef = useRef(false);
  // Track previous data to avoid saving when unchanged
  const prevDataRef = useRef<string | undefined>(undefined);
  // Track whether we've seen enabled=true at least once with a data baseline
  const baselineSetRef = useRef(false);

  useEffect(() => {
    if (!enabled) {
      // When disabled, record current data as baseline so we don't trigger
      // a save immediately when enabled becomes true (isHydrated gate).
      prevDataRef.current = JSON.stringify(data);
      baselineSetRef.current = false;
      return;
    }

    const serialized = JSON.stringify(data);

    // First time enabled becomes true: set baseline, do NOT save
    if (!baselineSetRef.current) {
      prevDataRef.current = serialized;
      baselineSetRef.current = true;
      return;
    }

    // Skip if data hasn't changed
    if (serialized === prevDataRef.current) {
      return;
    }

    prevDataRef.current = serialized;

    const timer = setTimeout(async () => {
      if (savingRef.current) return;
      savingRef.current = true;
      setSaving(true);
      setLastError(null);
      try {
        await saveFn(data);
        showToast("success", "Settings saved");
      } catch (e) {
        const msg = e instanceof Error ? e.message : String(e);
        console.error("Auto-save failed:", e);
        showToast("error", `Failed to save settings: ${msg}`);
        setLastError(msg);
      } finally {
        savingRef.current = false;
        setSaving(false);
      }
    }, debounceMs);

    return () => clearTimeout(timer);
  }, [data, enabled, debounceMs, saveFn]);

  return { saving, lastError };
}
