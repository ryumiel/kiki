import { useState } from "react";
import {
  type BootstrapSnapshot,
  type DeploymentMode,
  saveMode,
} from "../core/deploymentApi";

const modeNames: Record<DeploymentMode, string> = {
  local_runtime: "Local runtime",
  rio_client: "Rio client",
};

export function DeploymentSettings({
  bootstrap,
  onChange,
}: {
  bootstrap: BootstrapSnapshot;
  onChange: (next: BootstrapSnapshot) => void;
}) {
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const mode =
    bootstrap.pending_restart_mode ?? bootstrap.current_mode ?? "local_runtime";
  async function choose(next: DeploymentMode) {
    setSaving(true);
    setError(null);
    try {
      onChange(await saveMode(next));
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  }
  const fixedRole =
    bootstrap.config_path === "ios-client-only" ||
    /(^|[\\/])(frontend|settings)\.json$/.test(bootstrap.config_path);
  return (
    <section aria-label="Deployment mode">
      <h2>Deployment mode</h2>
      <p>
        Running:{" "}
        {bootstrap.current_mode
          ? modeNames[bootstrap.current_mode]
          : "Configuration error"}
      </p>
      {!fixedRole && (
        <>
          <label htmlFor="deployment-mode">Mode after restart</label>{" "}
          <select
            id="deployment-mode"
            value={mode}
            disabled={saving || !bootstrap.current_mode}
            onChange={(e) => void choose(e.target.value as DeploymentMode)}
          >
            <option value="local_runtime">{modeNames.local_runtime}</option>
            <option value="rio_client">{modeNames.rio_client}</option>
          </select>
          {bootstrap.restart_required && bootstrap.pending_restart_mode && (
            <p role="status">
              Restart Kiki to apply the saved mode,{" "}
              {modeNames[bootstrap.pending_restart_mode]}.
            </p>
          )}
        </>
      )}
      {error && <p role="alert">Save failed: {error}</p>}
    </section>
  );
}
