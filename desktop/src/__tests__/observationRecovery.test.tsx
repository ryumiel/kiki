import "@testing-library/jest-dom/vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import App from "../App";
import type { NativeStateIdentity } from "../contracts/NativeStateIdentity";

vi.mock("@ionic/react", () => import("./ionicMock"));
vi.stubGlobal(
  "ResizeObserver",
  class {
    observe() {}
    disconnect() {}
  },
);
vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => ({ label: "main" }),
}));

const identity: NativeStateIdentity = {
  target_id: "target",
  worker_instance_id: "worker",
  rio_attachment_id: "attachment",
  connection_id: "1:1",
  subscription_id: "1",
};

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

// The failed removal quarantines this document's coordinator until restart.
it("offers restart without Retry after native observation listener removal fails", async () => {
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
  const remove = window.removeEventListener.bind(window);
  vi.spyOn(window, "removeEventListener").mockImplementation(
    (type, listener, options) => {
      if (type === "native-state-dirty") throw new Error("Removal failed");
      remove(type, listener, options);
    },
  );
  invoke.mockImplementation(async (command: string) => {
    switch (command) {
      case "get_bootstrap":
        return {
          current_mode: "rio_client",
          pending_restart_mode: null,
          restart_required: false,
          error: null,
          config_path: "/tmp/kiki/config/desktop-client.json",
        };
      case "get_frontend_selection":
        return { last_view: "native" };
      case "subscribe_native_state":
        return { identity };
      case "read_native_state":
        throw new Error("Read failed");
      case "unsubscribe_native_state":
        return;
      default:
        throw new Error(`unexpected command: ${command}`);
    }
  });

  render(<App />);
  expect(
    await screen.findByText(
      "Native state observation could not remove its subscription. Restart Kiki.",
    ),
  ).toBeVisible();
  expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
});
