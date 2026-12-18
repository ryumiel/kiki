import "@testing-library/jest-dom/vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { MemoryStartup } from "../components/settings/MemoryStartup";
import { invokeCommand } from "../core/invoke";

vi.mock("../core/invoke", () => ({ invokeCommand: vi.fn() }));
const invoke = vi.mocked(invokeCommand);
afterEach(() => {
  cleanup();
  invoke.mockReset();
});

it("reads one local snapshot on demand and never mixes process results", async () => {
  invoke
    .mockResolvedValueOnce({
      instance: "123456789abcdeffedcba98765432100",
      results: [
        { id: "guide", code: "sync_failed" },
        { id: "notes", code: "unavailable" },
      ],
    })
    .mockResolvedValueOnce({ instance: "a".repeat(32), results: null })
    .mockRejectedValueOnce(new Error("private diagnostic"));
  render(<MemoryStartup />);
  expect(invoke).not.toHaveBeenCalled();
  const button = screen.getByRole("button", { name: "Show startup results" });
  fireEvent.click(button);
  const guide = await screen.findByText("guide");
  expect(guide.closest("li")).toHaveTextContent(
    "Remote unverified · using local",
  );
  expect(screen.getByText("notes").closest("li")).toHaveTextContent(
    "Unavailable",
  );
  expect(invoke).toHaveBeenCalledExactlyOnceWith("host_rio_memory_startup");
  fireEvent.click(button);
  expect(guide).not.toBeInTheDocument();
  await screen.findByText(/still running/);
  expect(screen.getByText("a".repeat(32))).toBeInTheDocument();
  expect(invoke).toHaveBeenCalledTimes(2);
  fireEvent.click(button);
  await screen.findByText(/Startup results unavailable/);
  expect(screen.queryByText(/private diagnostic|still running/)).toBeNull();
  expect(invoke).toHaveBeenCalledTimes(3);
});
