import "@testing-library/jest-dom/vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MicrophoneTest } from "../components/settings/MicrophoneTest";
import type { LeaseStatus } from "../contracts/LeaseStatus";
import type { SettingsChoices } from "../contracts/SettingsChoices";
import type { SettingsLease } from "../contracts/SettingsLease";
import type { SettingsHostAdapter } from "../core/settingsHost";

function fixture() {
  let request = "";
  let status: LeaseStatus | null = null;
  const choices: SettingsChoices = {
    category: "audio_input",
    generation: "inventory-1",
    supported_kinds: ["capture_test"],
    admission_health: "available",
    entries: [
      {
        id: "input-0",
        label: "Flight microphone",
        is_default: true,
        availability: "busy",
      },
      {
        id: "input-1",
        label: "Test microphone",
        is_default: false,
        availability: "available",
      },
    ],
  };
  const lease = (): SettingsLease => ({
    lease_id: "lease-1",
    acquire_request_id: request,
    kind: "capture_test",
    admission: "accepted",
    remaining_ms: 30000,
    maximum_remaining_ms: 300000,
  });
  const adapter: SettingsHostAdapter = {
    sessionId: "session-1",
    settingsChoices: vi.fn(async () => choices),
    acquireTemporary: vi.fn(async (_session, _parameters, id) => {
      request = id;
      return lease();
    }),
    readTemporary: vi.fn(async () => ({
      revision: 1,
      leases: status ? [status] : [],
    })),
    releaseTemporary: vi.fn(async () => {}),
    renewTemporary: vi.fn(async () => lease()),
    openSession: vi.fn(),
    closeSession: vi.fn(),
    retireSettingsView: vi.fn(),
    read: vi.fn(),
    update: vi.fn(),
    applicationState: vi.fn(),
    credentialStatus: vi.fn(),
    replaceCredential: vi.fn(),
    removeCredential: vi.fn(),
  };
  return {
    adapter,
    choices,
    lease,
    setStatus(overrides: Partial<LeaseStatus> = {}) {
      status = {
        lease_id: "lease-1",
        acquire_request_id: request,
        kind: "capture_test",
        state: "running",
        outcome: "pending",
        reason: null,
        cleanup: "pending",
        remaining_ms: 30000,
        maximum_remaining_ms: 290000,
        result: { rms: 0.25, peak: 0.5 },
        ...overrides,
      };
    },
  };
}

async function flush() {
  await act(async () => {
    await Promise.resolve();
  });
}
async function tick() {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(250);
  });
}
async function selectAndStart() {
  await flush();
  fireEvent.change(screen.getByLabelText("Test microphone"), {
    target: { value: "input-1" },
  });
  fireEvent.click(
    screen.getByRole("button", { name: "Start microphone test" }),
  );
  await flush();
}

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("isolated microphone test", () => {
  it("retains the selected duplicate label during a test", async () => {
    const f = fixture();
    f.choices.entries[0].label = "Test microphone";
    render(<MicrophoneTest adapter={f.adapter} />);
    await selectAndStart();
    expect(screen.getByRole("status")).toHaveTextContent("Test microphone (2)");
  });

  it("explains unsupported capture before its disabled selector", async () => {
    const f = fixture();
    f.choices.supported_kinds = [];
    render(<MicrophoneTest adapter={f.adapter} />);
    await flush();
    const explanation = screen.getByText(
      /Isolated microphone testing is unavailable/,
    );
    const selector = screen.getByLabelText("Test microphone");
    expect(
      explanation.compareDocumentPosition(selector) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(selector).toBeDisabled();
  });

  it("observes uncertain predecessor cleanup after reopening without replaying acquisition", async () => {
    const f = fixture();
    f.choices.admission_health = "busy";
    render(<MicrophoneTest adapter={f.adapter} />);
    await flush();
    f.choices.admission_health = "cleanup_unconfirmed";
    await tick();
    expect(screen.getByRole("alert")).toHaveTextContent(
      "cleanup is unconfirmed",
    );
    expect(f.adapter.acquireTemporary).not.toHaveBeenCalled();
    expect(f.adapter.settingsChoices).toHaveBeenLastCalledWith(
      "session-1",
      "capabilities",
    );
  });

  it("requires an explicit available input and freezes its exact inventory generation", async () => {
    const f = fixture();
    render(<MicrophoneTest adapter={f.adapter} />);
    await flush();
    expect(
      screen.getByRole("button", { name: "Start microphone test" }),
    ).toBeDisabled();
    expect(
      screen.getByRole("option", { name: /Flight microphone/ }),
    ).toBeDisabled();
    await selectAndStart();
    expect(f.adapter.acquireTemporary).toHaveBeenCalledWith(
      "session-1",
      {
        kind: "capture_test",
        parameters: { input: { id: "input-1", generation: "inventory-1" } },
      },
      expect.any(String),
    );
    expect(screen.getByLabelText("Test microphone")).toBeDisabled();
    f.setStatus();
    await tick();
    expect(
      screen.getByRole("meter", { name: "Microphone level" }),
    ).toHaveAttribute("value", "0.25");
    expect(screen.getByText(/RMS 25.0% · Peak 50.0%/)).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "Stop microphone test" }),
    );
    await flush();
    expect(f.adapter.releaseTemporary).toHaveBeenCalledWith(
      "session-1",
      "lease-1",
    );
    f.setStatus({ state: "retiring", cleanup: "unconfirmed" });
    await tick();
    expect(
      screen.getByText(/Microphone cleanup is unconfirmed/),
    ).toBeInTheDocument();
    expect(screen.getByText(/Stopping microphone test/)).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Start microphone test" }),
    ).toBeDisabled();
    f.setStatus({
      state: "retired",
      cleanup: "confirmed",
      outcome: "cancelled",
    });
    await tick();
    expect(screen.getByText(/cleanup confirmed/)).toBeInTheDocument();
  });

  it("cancels a late acquisition using the original attempt without replaying Start", async () => {
    const f = fixture();
    let resolve!: (lease: SettingsLease) => void;
    vi.mocked(f.adapter.acquireTemporary).mockImplementation(
      (_session, _parameters, id) => {
        const known = f.lease();
        known.acquire_request_id = id;
        return new Promise((done) => {
          resolve = () => done(known);
        });
      },
    );
    render(<MicrophoneTest adapter={f.adapter} />);
    await selectAndStart();
    fireEvent.click(
      screen.getByRole("button", { name: "Stop microphone test" }),
    );
    expect(f.adapter.releaseTemporary).not.toHaveBeenCalled();
    await act(async () => resolve(f.lease()));
    expect(f.adapter.releaseTemporary).toHaveBeenCalledWith(
      "session-1",
      "lease-1",
    );
    expect(f.adapter.acquireTemporary).toHaveBeenCalledTimes(1);
  });

  it("reconciles a lost acquire reply by acquisition ID and renews only that lease", async () => {
    const f = fixture();
    const original = vi
      .mocked(f.adapter.acquireTemporary)
      .getMockImplementation();
    vi.mocked(f.adapter.acquireTemporary).mockImplementationOnce(
      async (...args) => {
        await original?.(...args);
        throw new Error("reply lost");
      },
    );
    render(<MicrophoneTest adapter={f.adapter} />);
    await selectAndStart();
    expect(
      screen.getByRole("button", { name: "Start microphone test" }),
    ).toBeDisabled();
    f.setStatus({ remaining_ms: 14000 });
    await tick();
    expect(screen.getByRole("meter")).toBeInTheDocument();
    expect(f.adapter.renewTemporary).toHaveBeenCalledWith(
      "session-1",
      "lease-1",
    );
    expect(f.adapter.acquireTemporary).toHaveBeenCalledTimes(1);
  });

  it("keeps Stop retries explicit and hides old live levels while stopping", async () => {
    const f = fixture();
    vi.mocked(f.adapter.releaseTemporary).mockRejectedValueOnce(
      new Error("reply lost"),
    );
    render(<MicrophoneTest adapter={f.adapter} />);
    await selectAndStart();
    f.setStatus();
    await tick();
    expect(screen.getByRole("meter")).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "Stop microphone test" }),
    );
    await flush();
    expect(screen.queryByRole("meter")).not.toBeInTheDocument();
    await tick();
    expect(f.adapter.releaseTemporary).toHaveBeenCalledTimes(1);
    fireEvent.click(
      screen.getByRole("button", { name: "Stop microphone test" }),
    );
    await flush();
    expect(f.adapter.releaseTemporary).toHaveBeenCalledTimes(2);
    expect(f.adapter.acquireTemporary).toHaveBeenCalledTimes(1);
  });

  it("lets the maximum lease expire without reacquiring or showing stale live levels", async () => {
    const f = fixture();
    render(<MicrophoneTest adapter={f.adapter} />);
    await selectAndStart();
    f.setStatus({ remaining_ms: 1000, maximum_remaining_ms: 1000 });
    await tick();
    expect(f.adapter.renewTemporary).not.toHaveBeenCalled();
    f.setStatus({
      state: "retired",
      outcome: "cancelled",
      reason: "expired",
      cleanup: "confirmed",
      remaining_ms: 0,
      maximum_remaining_ms: 0,
    });
    await tick();
    expect(screen.queryByRole("meter")).not.toBeInTheDocument();
    expect(screen.getByText(/cleanup confirmed/)).toBeInTheDocument();
    await tick();
    expect(f.adapter.acquireTemporary).toHaveBeenCalledTimes(1);
  });

  it("rejects stale inventory visibly and requires an explicit refresh", async () => {
    const f = fixture();
    vi.mocked(f.adapter.acquireTemporary).mockRejectedValueOnce({
      code: "stale_revision",
    });
    render(<MicrophoneTest adapter={f.adapter} />);
    await selectAndStart();
    expect(screen.getByText(/rejected \(stale_revision\)/)).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Start microphone test" }),
    ).toBeDisabled();
    expect(f.adapter.settingsChoices).toHaveBeenCalledTimes(1);
    f.choices.generation = "inventory-2";
    f.choices.entries = [{ ...f.choices.entries[1], id: "replacement" }];
    fireEvent.click(
      screen.getByRole("button", { name: "Refresh microphone inputs" }),
    );
    await flush();
    expect(screen.getByLabelText("Test microphone")).toHaveValue("");
    expect(
      screen
        .getByLabelText("Test microphone")
        .querySelector('option[value="input-1"]'),
    ).toBeNull();
    expect(
      screen
        .getByLabelText("Test microphone")
        .querySelector('option[value="replacement"]'),
    ).not.toBeNull();
    expect(
      screen.getByRole("button", { name: "Start microphone test" }),
    ).toBeDisabled();
  });

  it("ignores a retired session's late acquire response", async () => {
    const f = fixture();
    let resolve!: (lease: SettingsLease) => void;
    vi.mocked(f.adapter.acquireTemporary).mockImplementation(
      () =>
        new Promise((done) => {
          resolve = done;
        }),
    );
    const view = render(
      <MicrophoneTest key={f.adapter.sessionId} adapter={f.adapter} />,
    );
    await selectAndStart();
    const next = { ...f.adapter, sessionId: "session-2" };
    view.rerender(<MicrophoneTest key={next.sessionId} adapter={next} />);
    await flush();
    await act(async () => resolve(f.lease()));
    expect(
      screen.queryByRole("button", { name: "Stop microphone test" }),
    ).not.toBeInTheDocument();
    expect(f.adapter.releaseTemporary).not.toHaveBeenCalled();
    expect(f.adapter.acquireTemporary).toHaveBeenCalledTimes(1);
  });
});
