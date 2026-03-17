import { create } from "zustand";

export type ToastSeverity = "info" | "success" | "warning" | "error";

export interface Toast {
  id: string;
  severity: ToastSeverity;
  message: string;
  duration?: number;
  persistent?: boolean;
}

interface ToastState {
  toasts: Toast[];
  pendingToasts: Toast[];
  addToast: (opts: Omit<Toast, "id">) => void;
  removeToast: (id: string) => void;
}

const MAX_TOASTS = 5;

const DEFAULT_DURATIONS: Record<ToastSeverity, number> = {
  info: 3000,
  success: 3000,
  warning: 5000,
  error: 8000,
};

let _toastIdCounter = 0;
function nextToastId(): string {
  return `toast-${++_toastIdCounter}`;
}

export const useToastStore = create<ToastState>((set) => ({
  toasts: [],
  pendingToasts: [],

  addToast: (opts) => {
    const id = nextToastId();
    const duration = opts.duration ?? DEFAULT_DURATIONS[opts.severity];
    const toast: Toast = { ...opts, id, duration };

    set((state) => {
      if (state.toasts.length < MAX_TOASTS) {
        return { toasts: [...state.toasts, toast] };
      }

      // Eviction: find oldest non-persistent toast
      const evictIdx = state.toasts.findIndex((t) => !t.persistent);
      if (evictIdx === -1) {
        // All are persistent — queue new toast (will appear after one is dismissed)
        return { pendingToasts: [...state.pendingToasts, toast] };
      }
      const next = [...state.toasts];
      next.splice(evictIdx, 1);
      return { toasts: [...next, toast] };
    });
  },

  removeToast: (id) => {
    set((state) => {
      const toasts = state.toasts.filter((t) => t.id !== id);
      // If a slot opened up and there are pending toasts, promote the first one
      if (toasts.length < MAX_TOASTS && state.pendingToasts.length > 0) {
        const [next, ...remaining] = state.pendingToasts;
        return { toasts: [...toasts, next], pendingToasts: remaining };
      }
      return { toasts };
    });
  },
}));

export function showToast(
  severity: ToastSeverity,
  message: string,
  opts?: Partial<Omit<Toast, "id" | "severity" | "message">>,
): void {
  useToastStore.getState().addToast({ severity, message, ...opts });
}
