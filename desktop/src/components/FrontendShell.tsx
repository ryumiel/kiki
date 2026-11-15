import { type ReactNode, useState } from "react";
import "./FrontendShell.css";
import type { FrontendView } from "../core/deploymentApi";

// A composition declaration, not device discovery or permission to start media.
export type NativeCapability =
  | { kind: "configured" }
  | { kind: "unavailable"; reason: string };

export function FrontendShell({
  native,
  conversation,
  observation,
  runtimeTools,
  unavailableSettings,
  initialView,
  onViewChange,
}: {
  native: NativeCapability;
  conversation: (visible: boolean) => ReactNode;
  observation?: ReactNode;
  runtimeTools?: (visible: boolean) => ReactNode;
  unavailableSettings?: ReactNode;
  initialView?: FrontendView;
  onViewChange?: (view: FrontendView) => Promise<void>;
}) {
  const [page, setPage] = useState<"observation" | "native" | "runtime">(
    runtimeTools
      ? "runtime"
      : (initialView ??
          (native.kind === "configured" ? "native" : "observation")),
  );
  const [nativeSelected, setNativeSelected] = useState(page === "native");
  const [preferenceError, setPreferenceError] = useState<string | null>(null);
  function showView(view: FrontendView) {
    setPage(view);
    if (view === "native") setNativeSelected(true);
    setPreferenceError(null);
    void onViewChange?.(view).catch((error) =>
      setPreferenceError(String(error)),
    );
  }
  return (
    <div className="frontend-shell">
      <nav className="frontend-navigation" aria-label="Kiki surfaces">
        <strong>Kiki</strong>
        <button
          type="button"
          aria-current={page === "observation" ? "page" : undefined}
          onClick={() => showView("observation")}
        >
          DCS observation
        </button>
        <button
          type="button"
          aria-current={page === "native" ? "page" : undefined}
          onClick={() => showView("native")}
        >
          Native conversation
        </button>
        {runtimeTools && (
          <button
            type="button"
            aria-current={page === "runtime" ? "page" : undefined}
            onClick={() => setPage("runtime")}
          >
            Runtime tools
          </button>
        )}
      </nav>
      {preferenceError && <p role="alert">{preferenceError}</p>}
      {page === "observation" && (
        <main className="frontend-observation">
          <h1>DCS observation</h1>
          {observation ?? (
            <p role="status">
              Local Integration observation is unavailable in this host.
            </p>
          )}
          {nativeSelected && native.kind === "configured" && (
            <p>
              An explicitly started native session keeps its own lifetime.
              Return to Native conversation to End it; navigation releases PTT.
            </p>
          )}
        </main>
      )}
      {nativeSelected && native.kind === "configured" && (
        <div className="frontend-surface" hidden={page !== "native"}>
          {conversation(page === "native")}
        </div>
      )}
      {page === "native" && native.kind === "unavailable" && (
        <main className="frontend-observation">
          <h1>Native conversation unavailable</h1>
          <p role="status">{native.reason}</p>
          {unavailableSettings}
        </main>
      )}
      {runtimeTools && (
        <div className="frontend-surface" hidden={page !== "runtime"}>
          {runtimeTools(page === "runtime")}
        </div>
      )}
    </div>
  );
}
