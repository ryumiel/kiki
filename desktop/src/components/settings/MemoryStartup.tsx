import { useState } from "react";
import { invokeCommand } from "../../core/invoke";

const descriptions = {
  local_only: "No remote · using local",
  unverified: "Remote unverified · using local",
  matches: "Remote matches the startup revision",
  remote_differs: "Remote differs · check before syncing",
  remote_missing: "Remote branch missing · using local",
  empty_local_only: "No local documents · no remote",
  empty_remote_present: "No local documents · remote branch exists",
  empty_remote_missing: "No local documents · remote branch missing",
  empty_unverified: "No local documents · remote unverified",
  empty_timeout: "No local documents · remote check timed out",
  timeout: "Remote check timed out · local availability unconfirmed",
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
              Background checks are still running. Request results again later.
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
