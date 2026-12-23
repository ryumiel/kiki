import type { BootstrapSnapshot, DeploymentMode } from "../core/deploymentApi";

const modeNames: Record<DeploymentMode, string> = {
  local_runtime: "Local runtime",
  rio_client: "Rio client",
};

export function DeploymentSettings({
  bootstrap,
}: {
  bootstrap: BootstrapSnapshot;
}) {
  return (
    <section aria-label="Deployment mode">
      <h2>Deployment mode</h2>
      <p>
        Running:{" "}
        {bootstrap.current_mode
          ? modeNames[bootstrap.current_mode]
          : "Configuration error"}
      </p>
    </section>
  );
}
