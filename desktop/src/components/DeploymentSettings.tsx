import { useState } from "react";
import {
  type BootstrapSnapshot,
  type DeploymentMode,
  saveMode,
} from "../core/deploymentApi";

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
  return (
    <section aria-label="Deployment mode">
      <h2>Deployment mode</h2>
      <p>Running: {bootstrap.current_mode ?? "configuration error"}</p>
      <label htmlFor="deployment-mode">Mode after restart</label>{" "}
      <select
        id="deployment-mode"
        value={mode}
        disabled={saving || !bootstrap.current_mode}
        onChange={(e) => void choose(e.target.value as DeploymentMode)}
      >
        <option value="local_runtime">Local runtime</option>
        <option value="rio_client">Rio client</option>
      </select>
      {bootstrap.restart_required && (
        <p role="status">
          Saved {bootstrap.pending_restart_mode}. Restart Kiki to apply. Current
          mode remains {bootstrap.current_mode}.
        </p>
      )}
      {error && <p role="alert">Save failed: {error}</p>}
    </section>
  );
}
