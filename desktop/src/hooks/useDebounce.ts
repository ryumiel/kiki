import { useCallback, useEffect, useRef, useState } from "react";

/**
 * Debounces a value, returning the debounced version.
 * Useful for debouncing state values before sending to Tauri or external systems.
 *
 * @param value - The value to debounce
 * @param delayMs - Delay in milliseconds
 * @returns The debounced value
 *
 * @example
 * const [sliderValue, setSliderValue] = useState(50);
 * const debouncedValue = useDebounce(sliderValue, 300);
 * // debouncedValue updates 300ms after sliderValue stops changing
 */
export function useDebounce<T>(value: T, delayMs: number): T {
  const [debouncedValue, setDebouncedValue] = useState<T>(value);

  useEffect(() => {
    const timer = setTimeout(() => setDebouncedValue(value), delayMs);
    return () => clearTimeout(timer);
  }, [value, delayMs]);

  return debouncedValue;
}

/**
 * Debounces a callback function, returning a debounced version.
 * Useful for imperative fire-and-forget calls like invoking Tauri commands.
 *
 * @param callback - The callback function to debounce
 * @param delayMs - Delay in milliseconds
 * @returns A debounced version of the callback
 *
 * @example
 * const debouncedSave = useDebouncedCallback(
 *   (value: number) => invoke('save_setting', { value }),
 *   500
 * );
 * // Call debouncedSave multiple times; only the last call executes after 500ms
 */
export function useDebouncedCallback<T extends (...args: unknown[]) => void>(
  callback: T,
  delayMs: number,
): (...args: Parameters<T>) => void {
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const callbackRef = useRef(callback);

  useEffect(() => {
    callbackRef.current = callback;
  }, [callback]);

  return useCallback(
    (...args: Parameters<T>) => {
      if (timerRef.current) clearTimeout(timerRef.current);
      timerRef.current = setTimeout(
        () => callbackRef.current(...args),
        delayMs,
      );
    },
    [delayMs],
  );
}
