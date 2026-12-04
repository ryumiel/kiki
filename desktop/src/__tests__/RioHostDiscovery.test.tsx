import "@testing-library/jest-dom/vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { RioHostDiscovery } from "../components/RioHostDiscovery";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

it("withdraws a previously resolved endpoint after a fresh browse", async () => {
  vi.useFakeTimers();
  const browse = vi
    .fn()
    .mockResolvedValueOnce([
      { name: "Rio fixture", address: "192.168.1.5:7202" },
    ])
    .mockResolvedValueOnce([]);
  const select = vi.fn();

  render(
    <RioHostDiscovery
      apple
      browse={browse}
      disabled={false}
      onSelect={select}
    />,
  );
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Find Rio Hosts" }));
  });
  expect(screen.getByRole("button", { name: /Rio fixture/ })).toBeVisible();

  await act(async () => {
    await vi.advanceTimersByTimeAsync(1000);
  });
  expect(screen.queryByRole("button", { name: /Rio fixture/ })).toBeNull();
  expect(screen.getByRole("status")).toHaveTextContent(
    "Enter the address manually",
  );
  expect(select).not.toHaveBeenCalled();
});
