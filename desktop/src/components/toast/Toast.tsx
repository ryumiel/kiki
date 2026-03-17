import { useEffect } from "react";
import type { Toast as ToastType } from "../../stores/toastStore";
import { useToastStore } from "../../stores/toastStore";
import "./Toast.css";

const SEVERITY_ICONS: Record<ToastType["severity"], string> = {
  info: "ℹ",
  success: "✓",
  warning: "⚠",
  error: "✕",
};

interface ToastProps {
  toast: ToastType;
}

export function Toast({ toast }: ToastProps) {
  const removeToast = useToastStore((s) => s.removeToast);

  useEffect(() => {
    if (toast.persistent) return;
    const timer = setTimeout(() => {
      removeToast(toast.id);
    }, toast.duration);
    return () => clearTimeout(timer);
  }, [toast.id, toast.duration, toast.persistent, removeToast]);

  const isAlert = toast.severity === "error" || toast.severity === "warning";

  return (
    <div
      className={`toast toast-${toast.severity}`}
      role={isAlert ? "alert" : "status"}
      aria-atomic={isAlert ? "true" : undefined}
    >
      <span className="toast-icon" aria-hidden="true">
        {SEVERITY_ICONS[toast.severity]}
      </span>
      <span className="toast-message">{toast.message}</span>
      <button
        type="button"
        className="toast-close"
        onClick={() => removeToast(toast.id)}
        aria-label="Dismiss notification"
      >
        ×
      </button>
    </div>
  );
}
