import "@testing-library/jest-dom/vitest";
import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DashboardView } from "../components/views/DashboardView";
import { LaunchReadinessView } from "../components/views/LaunchReadinessView";
import { SystemHealthView } from "../components/views/SystemHealthView";
import type { ProcessStatus } from "../core/processApi";
import { useVrHealth } from "../hooks/useVrHealth";
import { useConnectionStore } from "../stores/connectionStore";
import { useConnectivityStore } from "../stores/connectivityStore";

vi.mock("../hooks/useVrHealth", () => ({
  useVrHealth: vi.fn(() => ({ status: null, observedAtMs: null, nowMs: 0 })),
}));

const rio: ProcessStatus = {
  name: "Rio",
  state: "Running",
  pid: null,
  uptime_seconds: null,
};
const states: ProcessStatus["state"][] = [
  "Running",
  "Starting",
  "Stopping",
  "Stopped",
  { Failed: "crashed" },
];

function row(label: string, selector: string): HTMLElement {
  const element = screen.getByText(label).closest(selector);
  if (!(element instanceof HTMLElement))
    throw new Error(`Missing row: ${label}`);
  return element;
}

afterEach(() => {
  cleanup();
  vi.mocked(useVrHealth).mockReset();
  useConnectionStore.getState().reset();
  useConnectivityStore.getState().reset();
});

describe("VR observations in both health views", () => {
  it.each([
    [null, "Recent worker observation: 250 ms ago", "ok"],
    [1_001, "Recent worker observation: 4 s ago", "ok"],
    [1_000, "Worker observation stale: 5 s ago", "advisory"],
  ] as const)("uses observation time %s", (observedAtMs, detail, indicator) => {
    useConnectionStore.setState({ hydratedOnce: true });
    vi.mocked(useVrHealth).mockReturnValue({
      observedAtMs,
      nowMs: 5_750,
      status: {
        producer_available: true,
        producer_alive: true,
        snapshot_age_ms: 250,
        last_payload_age_ms: null,
        last_publication_age_ms: null,
        consumer_liveness_known: false,
        consumer_alive: false,
      },
    });
    for (const [View, prefix] of [
      [LaunchReadinessView, "launch-readiness"],
      [SystemHealthView, "system-health"],
    ] as const) {
      const view = render(<View />);
      const worker = row("VR Worker Observation", `.${prefix}-check-item`);
      expect(worker).toHaveTextContent(detail);
      expect(worker.querySelector(`.${prefix}-indicator`)).toHaveClass(
        indicator,
      );
      view.unmount();
    }
  });
});

describe("Core process and API observations", () => {
  for (const connected of [true, false]) {
    for (const state of [null, ...states]) {
      const name =
        state === null
          ? "embedded"
          : typeof state === "string"
            ? state
            : "Failed";
      it(`${name}, API ${connected ? "connected" : "unreachable"}`, () => {
        const processStatus: ProcessStatus[] =
          state === null
            ? [rio]
            : [rio, { name: "Core", state, pid: null, uptime_seconds: null }];
        useConnectionStore.setState({
          coreConnected: connected,
          hydratedOnce: true,
        });
        useConnectivityStore.setState({ processStatus });

        const dashboard = render(<DashboardView />);
        const service = row("Core Service", ".process-item");
        const text =
          state === null
            ? "Embedded (no process state reported)"
            : typeof state === "string"
              ? state
              : "Failed: crashed";
        expect(service).toHaveTextContent(text);
        const api = row("Core HTTP API", ".status-item");
        expect(api).toHaveTextContent(connected ? "Connected" : "Disconnected");
        dashboard.unmount();

        const readiness = render(<LaunchReadinessView />);
        const readinessRow = row(
          state === null ? "Core service" : "Process: Core",
          ".launch-readiness-check-item",
        );
        expect(readinessRow).toHaveTextContent(text);
        expect(
          readinessRow.querySelector(".launch-readiness-indicator"),
        ).toHaveClass(
          state === null ? "advisory" : state === "Running" ? "ok" : "error",
        );
        expect(screen.getByText("Core API").parentElement).toHaveTextContent(
          connected ? "Connected" : "Unreachable",
        );
        readiness.unmount();

        render(<SystemHealthView />);
        const healthRow = row("Core service", ".system-health-check-item");
        expect(healthRow).toHaveTextContent(text);
        expect(healthRow.querySelector(".system-health-indicator")).toHaveClass(
          state === null ? "advisory" : state === "Running" ? "ok" : "error",
        );
        const apiRow = row("Core API", ".system-health-check-item");
        expect(
          within(apiRow).getByText(connected ? "Connected" : "Unreachable"),
        ).toBeInTheDocument();
      });
    }
  }
});
