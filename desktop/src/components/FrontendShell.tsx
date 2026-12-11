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
  feedback,
  initialView,
  onViewChange,
}: {
  native: NativeCapability;
  conversation: (visible: boolean) => ReactNode;
  observation?: ReactNode;
  runtimeTools?: (visible: boolean) => ReactNode;
  unavailableSettings?: ReactNode;
  feedback?: ReactNode;
  initialView?: FrontendView;
  onViewChange?: (view: FrontendView) => Promise<void>;
}) {
  const [page, setPage] = useState<
    "observation" | "native" | "runtime" | "feedback"
  >(
    runtimeTools
      ? "runtime"
      : (initialView ??
          (native.kind === "configured" ? "native" : "observation")),
  );
  const [openedFeedback, setOpenedFeedback] = useState(false);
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
        <strong>{runtimeTools ? "Kiki Integration" : "Kiki Frontend"}</strong>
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
        {feedback && (
          <button
            type="button"
            aria-current={page === "feedback" ? "page" : undefined}
            onClick={() => {
              setOpenedFeedback(true);
              setPage("feedback");
            }}
          >
            Report a problem
          </button>
        )}
      </nav>
      {openedFeedback && (
        <div className="frontend-surface" hidden={page !== "feedback"}>
          {feedback}
        </div>
      )}
      {preferenceError && <p role="alert">{preferenceError}</p>}
      {page === "observation" && (
        <main className="frontend-observation">
          <h1>DCS observation</h1>
          <p>
            Use Kiki Frontend to observe DCS. Open Kiki Integration for the DCS
            runtime, cockpit audio, push-to-talk and VR settings.
          </p>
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
          <p>
            Use Kiki Frontend on macOS or iOS for native General or Training
            conversations.
          </p>
          {unavailableSettings}
        </main>
      )}
      {runtimeTools && (
        <div className="frontend-surface" hidden={page !== "runtime"}>
          <p>
            Kiki Integration manages the DCS runtime and push-to-talk with
            either provider. Use Kiki Frontend on Windows to observe DCS, or on
            macOS or iOS for native General or Training conversations.
          </p>
          {runtimeTools(page === "runtime")}
        </div>
      )}
    </div>
  );
}
