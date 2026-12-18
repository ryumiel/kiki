import { useState } from "react";
import { invokeCommand } from "../../core/invoke";

const descriptions = {
  local_only: "No remote · using local",
  sync_failed: "Remote unverified · using local",
  origin_unavailable: "Remote configuration unavailable · using local",
  diverged: "Branches diverged · using local",
  local_ahead: "Local branch ahead · using local",
  up_to_date: "Up to date",
  pulled: "Updated from remote",
  branch_mismatch: "Branch mismatch · using local",
  dirty_checkout: "Uncommitted changes · using local",
  checkout_blocked: "Update blocked · using local",
  held: "Update deferred · using local",
  timeout: "Remote unverified · using local (timed out)",
  cancelled: "Check cancelled",
  unavailable: "Unavailable",
};

type Report = {
  instance: string;
  results: { id: string; code: keyof typeof descriptions }[] | null;
};

export function MemoryStartup() {
  const [report, setReport] = useState<Report | "loading" | "error" | null>(
    null,
  );

  async function read() {
    setReport("loading");
    try {
      setReport(await invokeCommand<Report>("host_rio_memory_startup"));
    } catch {
      setReport("error");
    }
  }

  return (
    <section aria-label="Local Rio Memory">
      <h2>Local Rio Memory</h2>
      <button
        type="button"
        disabled={report === "loading"}
        onClick={() => void read()}
      >
        Show startup results
      </button>
      {report === "loading" && <p>Reading saved results…</p>}
      {report === "error" && (
        <p>Startup results unavailable. Check that local Rio is running.</p>
      )}
      {report && typeof report === "object" && (
        <>
          <p>
            Local Rio instance <code>{report.instance}</code> at the time of
            this request. These results describe startup only.
          </p>
          {report.results === null ? (
            <p>
              Startup checks are still running. Request results again later.
            </p>
          ) : report.results.length === 0 ? (
            <p>No active Memory sources at startup.</p>
          ) : (
            <ul>
              {report.results.map(({ id, code }) => (
                <li key={id}>
                  <strong>{id}</strong> — {descriptions[code]}
                </li>
              ))}
            </ul>
          )}
        </>
      )}
    </section>
  );
}
