import { describe, expect, it } from "vitest";
import type { VrHealthStatus } from "../core/vrApi";
import { vrHealthDiagnostics } from "../core/vrHealthDiagnostics";

const fresh: VrHealthStatus = {
  producer_available: true,
  producer_alive: true,
  snapshot_age_ms: 250,
  last_payload_age_ms: null,
  last_publication_age_ms: 100,
  consumer_liveness_known: false,
  consumer_alive: false,
};

describe("vrHealthDiagnostics", () => {
  it("keeps an unknown consumer advisory even with a fresh worker", () => {
    const diagnostics = vrHealthDiagnostics(fresh, 0);
    expect(diagnostics[0]).toMatchObject({ state: "pass" });
    expect(diagnostics[3]).toMatchObject({
      label: "VR Consumer Observation",
      state: "advisory",
      detail: "Unknown in Protocol v4",
    });
  });

  it("expires a response using local elapsed time at exactly five seconds", () => {
    const diagnostics = vrHealthDiagnostics(
      { ...fresh, snapshot_age_ms: 0 },
      5_000,
    );
    expect(diagnostics[0]).toMatchObject({ state: "advisory" });
    expect(diagnostics[0].detail).toContain("stale");
  });

  it("shows command failure as visible advisories rather than omitting VR", () => {
    const diagnostics = vrHealthDiagnostics(null, 0);
    expect(diagnostics).toHaveLength(4);
    expect(
      diagnostics.every((diagnostic) => diagnostic.state === "advisory"),
    ).toBe(true);
  });
});
