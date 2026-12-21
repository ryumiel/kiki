import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CallabilityView } from "../components/views/CallabilityView";
import type { CallabilityEntry } from "../core/testRecognitionApi";
import * as testRecognitionApi from "../core/testRecognitionApi";

// ── Mocks ──────────────────────────────────────────────────────────────────

vi.mock("../core/testRecognitionApi", () => ({
  listCapabilities: vi.fn(),
  listRecipientClasses: vi.fn(),
}));

const mockListCapabilities = vi.mocked(testRecognitionApi.listCapabilities);
const mockListRecipientClasses = vi.mocked(
  testRecognitionApi.listRecipientClasses,
);

function makeEntry(
  overrides: Partial<CallabilityEntry> = {},
): CallabilityEntry {
  return {
    id: "TEST.COMMAND",
    kind: "comms",
    recipient_class: "ATC",
    callable: true,
    ...overrides,
  };
}

// ── Tests ──────────────────────────────────────────────────────────────────

describe("CallabilityView", () => {
  beforeEach(() => {
    cleanup();
    vi.clearAllMocks();
    vi.useFakeTimers();
    mockListRecipientClasses.mockResolvedValue(["ATC", "AWACS", "Tanker"]);
    mockListCapabilities.mockResolvedValue([]);
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("shows empty state when no entries returned", async () => {
    mockListCapabilities.mockResolvedValue([]);
    await act(async () => {
      render(<CallabilityView />);
    });
    expect(screen.getByText(/Connect to DCS/i)).toBeDefined();
  });

  it("renders callable entries in Available group", async () => {
    mockListCapabilities.mockResolvedValue([
      makeEntry({ id: "ATC.REQUEST_TAKEOFF", callable: true }),
      makeEntry({ id: "ATC.REQUEST_LANDING", callable: true }),
    ]);
    await act(async () => {
      render(<CallabilityView />);
    });
    expect(screen.getAllByText(/Available/i).length).toBeGreaterThan(0);
    expect(screen.getByText("ATC.REQUEST_TAKEOFF")).toBeDefined();
    expect(screen.getByText("ATC.REQUEST_LANDING")).toBeDefined();
  });

  it("renders blocked entries with blocked reason", async () => {
    mockListCapabilities.mockResolvedValue([
      makeEntry({
        id: "ATC.REQUEST_TAKEOFF",
        callable: false,
        blocked_reason: "Not on ground",
      }),
    ]);
    await act(async () => {
      render(<CallabilityView />);
    });
    expect(screen.getAllByText(/Blocked/i).length).toBeGreaterThan(0);
    expect(screen.getByText("ATC.REQUEST_TAKEOFF")).toBeDefined();
    expect(screen.getByText("Not on ground")).toBeDefined();
  });

  it("renders both callable and blocked groups when mixed", async () => {
    mockListCapabilities.mockResolvedValue([
      makeEntry({ id: "ATC.GOOD", callable: true }),
      makeEntry({ id: "ATC.BAD", callable: false, blocked_reason: "Airborne" }),
    ]);
    await act(async () => {
      render(<CallabilityView />);
    });
    expect(screen.getAllByText(/Available/i).length).toBeGreaterThan(0);
    expect(screen.getAllByText(/Blocked/i).length).toBeGreaterThan(0);
    expect(screen.getByText("ATC.GOOD")).toBeDefined();
    expect(screen.getByText("ATC.BAD")).toBeDefined();
  });

  it("search filter narrows results by id", async () => {
    mockListCapabilities.mockResolvedValue([
      makeEntry({ id: "ATC.REQUEST_TAKEOFF", callable: true }),
      makeEntry({
        id: "AWACS.BOGEY_DOPE",
        callable: true,
        recipient_class: "AWACS",
      }),
    ]);
    await act(async () => {
      render(<CallabilityView />);
    });
    const searchInput = screen.getByRole("searchbox");
    await act(async () => {
      fireEvent.change(searchInput, { target: { value: "TAKEOFF" } });
    });
    expect(screen.getByText("ATC.REQUEST_TAKEOFF")).toBeDefined();
    expect(screen.queryByText("AWACS.BOGEY_DOPE")).toBeNull();
  });

  it("search filter narrows results by blocked_reason", async () => {
    mockListCapabilities.mockResolvedValue([
      makeEntry({
        id: "ATC.CMD1",
        callable: false,
        blocked_reason: "Not airborne",
      }),
      makeEntry({
        id: "ATC.CMD2",
        callable: false,
        blocked_reason: "DCS not connected",
      }),
    ]);
    await act(async () => {
      render(<CallabilityView />);
    });
    const searchInput = screen.getByRole("searchbox");
    await act(async () => {
      fireEvent.change(searchInput, { target: { value: "airborne" } });
    });
    expect(screen.getByText("ATC.CMD1")).toBeDefined();
    expect(screen.queryByText("ATC.CMD2")).toBeNull();
  });

  it.each([
    "",
    "request",
  ])("clears only a vanished projected class with search %j", (search) => {
    const atc = makeEntry({ id: "ATC.REQUEST_TAKEOFF" });
    const awacs = makeEntry({
      id: "AWACS.REQUEST_PICTURE",
      recipient_class: "AWACS",
    });
    const { rerender } = render(<CallabilityView projection={[atc, awacs]} />);
    const selector = screen.getByRole("combobox") as HTMLSelectElement;
    const input = screen.getByRole("searchbox") as HTMLInputElement;
    fireEvent.change(selector, { target: { value: "ATC" } });
    fireEvent.change(input, { target: { value: search } });

    rerender(
      <CallabilityView projection={[{ ...atc, callable: false }, awacs]} />,
    );
    expect(selector.value).toBe("ATC");
    expect(screen.getByText(atc.id)).toBeTruthy();
    expect(screen.queryByText(awacs.id)).toBeNull();

    rerender(<CallabilityView projection={[awacs]} />);
    expect(selector.selectedOptions[0].textContent).toBe("All Classes");
    expect(input.value).toBe(search);
    expect(screen.queryByText("No commands match your search.")).toBeNull();
    expect(screen.getByText(awacs.id)).toBeTruthy();
    expect(screen.queryByText(atc.id)).toBeNull();

    rerender(<CallabilityView projection={[atc, awacs]} />);
    expect(selector.value).toBe("");
    expect(screen.getByText(atc.id)).toBeTruthy();
    expect(screen.getByText(awacs.id)).toBeTruthy();
  });

  it("keeps a fixed class and displays externally filtered results", async () => {
    mockListCapabilities.mockResolvedValue([makeEntry()]);
    await act(async () => {
      render(<CallabilityView />);
    });
    const selector = screen.getByRole("combobox") as HTMLSelectElement;
    await act(async () => {
      fireEvent.change(selector, { target: { value: "AWACS" } });
    });
    expect(mockListCapabilities).toHaveBeenLastCalledWith("AWACS");
    expect(selector.value).toBe("AWACS");
    expect(screen.getByText("TEST.COMMAND")).toBeTruthy();
  });

  it("polls for updates every 2 seconds", async () => {
    mockListCapabilities.mockResolvedValue([]);
    await act(async () => {
      render(<CallabilityView />);
    });
    expect(mockListCapabilities).toHaveBeenCalledTimes(1);

    await act(async () => {
      vi.advanceTimersByTime(2000);
    });
    expect(mockListCapabilities).toHaveBeenCalledTimes(2);

    await act(async () => {
      vi.advanceTimersByTime(2000);
    });
    expect(mockListCapabilities).toHaveBeenCalledTimes(3);
  });

  it("cooldown timer decrements toward zero", async () => {
    mockListCapabilities.mockResolvedValue([
      makeEntry({
        id: "ATC.COOL",
        callable: false,
        blocked_reason: "Cooling down",
        cooldown_remaining_ms: 5000,
      }),
    ]);
    await act(async () => {
      render(<CallabilityView />);
    });
    expect(screen.getByText(/cooldown/i)).toBeDefined();
    await act(async () => {
      vi.advanceTimersByTime(1000);
    });
    const cooldownEl = screen.getByText(/cooldown/i);
    const secs = parseFloat(
      cooldownEl.textContent?.replace(/[^0-9.]/g, "") ?? "5",
    );
    expect(secs).toBeLessThan(5.0);
  });

  it("populates recipient class dropdown from listRecipientClasses", async () => {
    mockListCapabilities.mockResolvedValue([]);
    await act(async () => {
      render(<CallabilityView />);
    });
    expect(screen.getByText("ATC")).toBeDefined();
    expect(screen.getByText("AWACS")).toBeDefined();
    expect(screen.getByText("Tanker")).toBeDefined();
  });

  it("shows connect message on backend error", async () => {
    mockListCapabilities.mockRejectedValue(new Error("backend offline"));
    await act(async () => {
      render(<CallabilityView />);
    });
    expect(screen.getByText(/Connect to DCS/i)).toBeDefined();
  });
});

it("renders projected entries without starting legacy polling", async () => {
  cleanup();
  vi.clearAllMocks();
  render(
    <CallabilityView projection={[makeEntry({ id: "PROJECTED.ONLY" })]} />,
  );
  expect(screen.getByText("PROJECTED.ONLY")).toBeTruthy();
  expect(mockListCapabilities).not.toHaveBeenCalled();
  expect(mockListRecipientClasses).not.toHaveBeenCalled();
  cleanup();
});
