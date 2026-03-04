import { useToastStore } from "../../stores/toastStore";
import { Toast } from "./Toast";

const containerStyle: React.CSSProperties = {
  position: "fixed",
  bottom: "20px",
  right: "20px",
  display: "flex",
  flexDirection: "column",
  gap: "8px",
  zIndex: 9999,
  pointerEvents: "none",
};

export function ToastContainer() {
  const toasts = useToastStore((s) => s.toasts);

  if (toasts.length === 0) return null;

  return (
    <div
      style={containerStyle}
      aria-live="polite"
      role="status"
      aria-label="Notifications"
    >
      {toasts.map((toast) => (
        <Toast key={toast.id} toast={toast} />
      ))}
    </div>
  );
}
