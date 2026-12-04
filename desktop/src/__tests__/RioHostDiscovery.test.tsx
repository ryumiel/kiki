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

it("allows another search after selecting a host during a refresh", async () => {
  vi.useFakeTimers();
  const host = { name: "Rio fixture", address: "192.168.1.5:7202" };
  let finish!: (hosts: (typeof host)[]) => void;
  const pending = new Promise<(typeof host)[]>((resolve) => {
    finish = resolve;
  });
  const browse = vi
    .fn()
    .mockResolvedValueOnce([host])
    .mockReturnValueOnce(pending)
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
  const find = screen.getByRole("button", { name: "Find Rio Hosts" });
  await act(async () => fireEvent.click(find));
  await act(async () => {
    await vi.advanceTimersByTimeAsync(1000);
  });
  expect(find).toBeDisabled();
  fireEvent.click(screen.getByRole("button", { name: /Rio fixture/ }));
  expect(select).toHaveBeenCalledWith(host.address);
  expect(find).toBeEnabled();

  await act(async () => finish([host]));
  expect(screen.queryByRole("button", { name: /Rio fixture/ })).toBeNull();
  await act(async () => fireEvent.click(find));
  expect(browse).toHaveBeenCalledTimes(3);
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
