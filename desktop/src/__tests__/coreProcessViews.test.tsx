import "@testing-library/jest-dom/vitest";
import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DashboardView } from "../components/views/DashboardView";
import { LaunchReadinessView } from "../components/views/LaunchReadinessView";
import { SystemHealthView } from "../components/views/SystemHealthView";
import type { ProcessStatus } from "../core/processApi";
import { useConnectionStore } from "../stores/connectionStore";
import { useConnectivityStore } from "../stores/connectivityStore";

vi.mock("../hooks/useVrHealth", () => ({
  useVrHealth: () => ({ status: null, observedAtMs: null, nowMs: 0 }),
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
  useConnectionStore.getState().reset();
  useConnectivityStore.getState().reset();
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
