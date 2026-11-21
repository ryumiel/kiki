import { afterEach, expect, it, vi } from "vitest";

vi.mock("../core/invoke", () => ({ invokeCommand: vi.fn() }));

import { invokeCommand } from "../core/invoke";
import { settingsAdapter } from "../core/settingsHost";

afterEach(() => {
  vi.restoreAllMocks();
  vi.mocked(invokeCommand).mockReset();
});

it("coalesces visible resource reads within the profile interval and fences retired sessions", async () => {
  const clock = vi.spyOn(performance, "now").mockReturnValue(0);
  let current = true;
  let complete: ((value: unknown) => void) | undefined;
  vi.mocked(invokeCommand).mockImplementation(
    () =>
      new Promise((resolve) => {
        complete = resolve;
      }),
  );
  const adapter = settingsAdapter("session", () => current);
  const first = adapter.readTemporary("session", null);
  const second = adapter.readTemporary("session", null);
  expect(invokeCommand).toHaveBeenCalledTimes(1);
  await expect(adapter.readTemporary("session", "different")).rejects.toThrow(
    "already pending",
  );
  const value = { revision: 4, leases: [] };
  complete?.({ result: "lease_status", value });
  expect(await first).toEqual(value);
  expect(await second).toEqual(value);
  expect(await adapter.readTemporary("session", null)).toEqual(value);
  expect(invokeCommand).toHaveBeenCalledTimes(1);
  clock.mockReturnValue(251);
  const next = adapter.readTemporary("session", null);
  expect(invokeCommand).toHaveBeenCalledTimes(2);
  complete?.({ result: "lease_status", value: { revision: 5, leases: [] } });
  await next;
  current = false;
  await expect(adapter.readTemporary("session", null)).rejects.toThrow(
    "retired",
  );
  expect(invokeCommand).toHaveBeenCalledTimes(2);
});

it("recovers a null-to-exact lease selector transition without mixing replies or successor scopes", async () => {
  const clock = vi.spyOn(performance, "now").mockReturnValue(0);
  let current = true;
  let complete: ((value: unknown) => void) | undefined;
  vi.mocked(invokeCommand).mockImplementation(
    () =>
      new Promise((resolve) => {
        complete = resolve;
      }),
  );
  const adapter = settingsAdapter("admission", () => current);
  const reconcile = adapter.readTemporary("admission", null);
  complete?.({ result: "lease_status", value: { revision: 1, leases: [] } });
  await reconcile;
  await expect(
    adapter.readTemporary("admission", "known-lease"),
  ).rejects.toThrow("already pending");
  clock.mockReturnValue(251);
  const exact = adapter.readTemporary("admission", "known-lease");
  expect(invokeCommand).toHaveBeenLastCalledWith("settings_action", {
    session: "admission",
    action: { action: "lease_read", lease_id: "known-lease" },
  });
  await expect(adapter.readTemporary("admission", null)).rejects.toThrow(
    "already pending",
  );
  complete?.({ result: "lease_status", value: { revision: 2, leases: [] } });
  expect(await exact).toEqual({ revision: 2, leases: [] });
  current = false;
  const successor = settingsAdapter("successor", () => true);
  const next = successor.readTemporary("successor", null);
  expect(invokeCommand).toHaveBeenLastCalledWith("settings_action", {
    session: "successor",
    action: { action: "lease_read", lease_id: null },
  });
  complete?.({ result: "lease_status", value: { revision: 1, leases: [] } });
  await next;
  await expect(
    adapter.readTemporary("admission", "known-lease"),
  ).rejects.toThrow("retired");
});

it("retains status revision fencing when the next lazy read is older", async () => {
  const clock = vi.spyOn(performance, "now").mockReturnValue(0);
  vi.mocked(invokeCommand)
    .mockResolvedValueOnce({
      result: "lease_status",
      value: { revision: 8, leases: [] },
    })
    .mockResolvedValueOnce({
      result: "lease_status",
      value: { revision: 7, leases: [] },
    });
  const adapter = settingsAdapter("session", () => true);
  await adapter.readTemporary("session", null);
  clock.mockReturnValue(251);
  await expect(adapter.readTemporary("session", null)).rejects.toThrow(
    "retired",
  );
});

it("forwards scoped audio choice mappings through the typed settings adapter", async () => {
  const value = {
    category: "audio_input",
    generation: "generation",
    supported_kinds: [],
    admission_health: "available",
    entries: [
      {
        id: "input-0",
        label: "Headset",
        is_default: false,
        availability: "unavailable",
        saved_selection: { status: "name", name: "Native headset" },
      },
    ],
  };
  vi.mocked(invokeCommand).mockResolvedValue({ result: "choices", value });
  let current = true;
  const adapter = settingsAdapter("session", () => current);
  expect(await adapter.settingsChoices("session", "audio_input")).toEqual(
    value,
  );
  expect(invokeCommand).toHaveBeenLastCalledWith("settings_action", {
    session: "session",
    action: { action: "choices", category: "audio_input" },
  });
  current = false;
  await expect(
    adapter.settingsChoices("session", "audio_input"),
  ).rejects.toThrow("retired");
});
