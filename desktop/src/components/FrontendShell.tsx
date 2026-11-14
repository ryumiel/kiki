import { type ReactNode, useState } from "react";
import "./FrontendShell.css";

// A composition declaration, not device discovery or permission to start media.
export type NativeCapability =
  | { kind: "configured" }
  | { kind: "unavailable"; reason: string };

export function FrontendShell({
  native,
  conversation,
  runtimeTools,
  unavailableSettings,
}: {
  native: NativeCapability;
  conversation: (visible: boolean) => ReactNode;
  runtimeTools?: ReactNode;
  unavailableSettings?: ReactNode;
}) {
  const [page, setPage] = useState<"observation" | "native" | "runtime">(
    runtimeTools
      ? "runtime"
      : native.kind === "configured"
        ? "native"
        : "observation",
  );
  const [nativeSelected, setNativeSelected] = useState(page === "native");
  return (
    <div className="frontend-shell">
      <nav className="frontend-navigation" aria-label="Kiki surfaces">
        <strong>Kiki</strong>
        <button
          type="button"
          aria-current={page === "observation" ? "page" : undefined}
          onClick={() => setPage("observation")}
        >
          DCS observation
        </button>
        <button
          type="button"
          aria-current={page === "native" ? "page" : undefined}
          onClick={() => {
            setNativeSelected(true);
            setPage("native");
          }}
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
      {page === "observation" && (
        <main className="frontend-observation">
          <h1>DCS observation</h1>
          <p role="status">DCS observation transport is not available yet.</p>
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
          {runtimeTools}
        </div>
      )}
    </div>
  );
}
