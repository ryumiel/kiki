import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SamplePlayback } from "../components/settings/SamplePlayback";
import type { LeaseStatus } from "../contracts/LeaseStatus";
import type { SettingsChoices } from "../contracts/SettingsChoices";
import type { SettingsLease } from "../contracts/SettingsLease";
import type { SettingsHostAdapter } from "../core/settingsHost";

function fixture(sessionId = "session") {
  let request = "";
  let status: LeaseStatus | null = null;
  let revision = 1;
  const lease = (id: string): SettingsLease => ({
    lease_id: "lease",
    acquire_request_id: id,
    admission: "accepted",
    kind: "sample_playback",
    remaining_ms: 30_000,
    maximum_remaining_ms: 300_000,
  });
  const adapter = {
    sessionId,
    settingsChoices: vi.fn(
      async (_session, category) =>
        ({
          category,
          generation: `${category}-generation`,
          supported_kinds: ["sample_playback"],
          admission_health: "available",
          entries:
            category === "audio_output"
              ? [
                  {
                    id: "first",
                    label: "Speakers",
                    is_default: true,
                    availability: "available",
                  },
                  {
                    id: "second",
                    label: "Speakers",
                    is_default: false,
                    availability: "available",
                  },
                ]
              : category === "voice_sample"
                ? [
                    {
                      id: "Sal",
                      label: "Sal",
                      is_default: true,
                      availability: "available",
                    },
                  ]
                : [],
        }) as SettingsChoices,
    ),
    acquireTemporary: vi.fn(async (_session, _parameters, id) => {
      request = id;
      return lease(id);
    }),
    readTemporary: vi.fn(async () => ({
      revision,
      leases: status ? [structuredClone(status)] : [],
    })),
    renewTemporary: vi.fn(async () => lease(request)),
    releaseTemporary: vi.fn(async () => {}),
  } as unknown as SettingsHostAdapter;
  return {
    adapter,
    lease,
    setStatus(next: Partial<LeaseStatus> = {}) {
      revision++;
      const id =
        vi.mocked(adapter.acquireTemporary).mock.calls[0]?.[2] ?? request;
      status = {
        lease_id: "lease",
        acquire_request_id: id,
        kind: "sample_playback",
        state: "running",
        outcome: "pending",
        reason: null,
        cleanup: "not_started",
        remaining_ms: 30_000,
        maximum_remaining_ms: 300_000,
        result: null,
        ...next,
      };
    },
  };
}

async function select() {
  await screen.findByRole("option", { name: "Sal" });
  fireEvent.change(screen.getByLabelText("Sample output"), {
    target: { value: "second" },
  });
  fireEvent.change(screen.getByLabelText("Voice sample"), {
    target: { value: "Sal" },
  });
}

afterEach(cleanup);

describe("shared settings sample playback", () => {
  it("refreshes the catalog without replaying or retaining a previous selection", async () => {
    const f = fixture();
    render(<SamplePlayback adapter={f.adapter} />);
    await select();
    expect(screen.getByRole("button", { name: "Play sample" })).toHaveProperty(
      "disabled",
      false,
    );
    fireEvent.click(
      screen.getByRole("button", { name: "Refresh sample choices" }),
    );
    await waitFor(() =>
      expect(f.adapter.settingsChoices).toHaveBeenCalledTimes(6),
    );
    expect(screen.getByLabelText("Sample output")).toHaveProperty("value", "");
    expect(screen.getByLabelText("Voice sample")).toHaveProperty("value", "");
    expect(f.adapter.acquireTemporary).not.toHaveBeenCalled();
    expect(f.adapter.readTemporary).not.toHaveBeenCalled();
    expect(screen.getByRole("status", { name: "" }).textContent).toContain(
      "Choose an output and a sample again.",
    );
    expect(screen.getByRole("button", { name: "Play sample" })).toHaveProperty(
      "disabled",
      true,
    );
  });

  it("clears a stale output selection after inventory replacement", async () => {
    const f = fixture();
    vi.mocked(f.adapter.acquireTemporary).mockRejectedValueOnce({
      code: "stale_revision",
    });
    render(<SamplePlayback adapter={f.adapter} />);
    await select();
    fireEvent.click(screen.getByRole("button", { name: "Play sample" }));
    await screen.findByText(/rejected \(stale_revision\)/);
    expect(screen.getByLabelText("Sample output")).toHaveProperty("value", "");
    expect(screen.getByLabelText("Voice sample")).toHaveProperty("value", "");
    expect(screen.getByLabelText("Sample output")).toHaveProperty(
      "disabled",
      true,
    );
    expect(screen.getByLabelText("Voice sample")).toHaveProperty(
      "disabled",
      true,
    );
    expect(screen.getByRole("button", { name: "Play sample" })).toHaveProperty(
      "disabled",
      true,
    );
    fireEvent.click(
      screen.getByRole("button", { name: "Refresh sample choices" }),
    );
    await select();
    expect(screen.getByRole("button", { name: "Play sample" })).toHaveProperty(
      "disabled",
      false,
    );
    expect(f.adapter.acquireTemporary).toHaveBeenCalledTimes(1);
  });

  it("invalidates a disconnected output until replacement choices are refreshed", async () => {
    const f = fixture();
    const original = vi
      .mocked(f.adapter.settingsChoices)
      .getMockImplementation();
    if (!original) throw new Error("Missing fixture implementation");
    let replaced = false;
    vi.mocked(f.adapter.settingsChoices).mockImplementation(async (...args) => {
      const choices = await original(...args);
      return replaced && args[1] === "audio_output"
        ? {
            ...choices,
            generation: "replacement-generation",
            entries: [
              {
                id: "replacement",
                label: "New speakers",
                is_default: false,
                availability: "available",
              },
            ],
          }
        : choices;
    });
    vi.mocked(f.adapter.acquireTemporary).mockRejectedValueOnce({
      code: "unavailable",
    });
    render(<SamplePlayback adapter={f.adapter} />);
    await select();
    fireEvent.click(screen.getByRole("button", { name: "Play sample" }));
    await screen.findByText(/rejected \(unavailable\)/);
    expect(screen.getByLabelText("Sample output")).toHaveProperty(
      "disabled",
      true,
    );
    expect(screen.getByRole("button", { name: "Play sample" })).toHaveProperty(
      "disabled",
      true,
    );
    replaced = true;
    fireEvent.click(
      screen.getByRole("button", { name: "Refresh sample choices" }),
    );
    await screen.findByRole("option", { name: "New speakers" });
    expect(screen.queryByRole("option", { name: "Speakers (2)" })).toBeNull();
    expect(f.adapter.acquireTemporary).toHaveBeenCalledTimes(1);
    fireEvent.change(screen.getByLabelText("Sample output"), {
      target: { value: "replacement" },
    });
    fireEvent.change(screen.getByLabelText("Voice sample"), {
      target: { value: "Sal" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Play sample" }));
    await waitFor(() =>
      expect(f.adapter.acquireTemporary).toHaveBeenCalledTimes(2),
    );
    expect(
      vi.mocked(f.adapter.acquireTemporary).mock.calls[1][1],
    ).toMatchObject({
      parameters: {
        output: { id: "replacement", generation: "replacement-generation" },
      },
    });
  });

  it("explains unsupported playback before disabled controls", async () => {
    const f = fixture();
    const original = vi
      .mocked(f.adapter.settingsChoices)
      .getMockImplementation();
    if (!original) throw new Error("Missing fixture implementation");
    vi.mocked(f.adapter.settingsChoices).mockImplementation(
      async (...args) => ({
        ...(await original(...args)),
        supported_kinds: [],
      }),
    );
    render(<SamplePlayback adapter={f.adapter} />);
    const explanation = await screen.findByText(
      /Sample playback is unavailable/,
    );
    const selector = screen.getByLabelText("Sample output");
    expect(
      explanation.compareDocumentPosition(selector) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(selector).toHaveProperty("disabled", true);
  });

  it("observes choices without effects and submits the exact explicit selections", async () => {
    const f = fixture();
    render(<SamplePlayback adapter={f.adapter} />);
    await screen.findByRole("option", { name: "Sal" });
    expect(screen.getByRole("button", { name: "Play sample" })).toHaveProperty(
      "disabled",
      true,
    );
    expect(f.adapter.acquireTemporary).not.toHaveBeenCalled();
    expect(f.adapter.readTemporary).not.toHaveBeenCalled();
    await select();
    fireEvent.click(screen.getByRole("button", { name: "Play sample" }));
    await waitFor(() =>
      expect(f.adapter.acquireTemporary).toHaveBeenCalledTimes(1),
    );
    expect(f.adapter.acquireTemporary).toHaveBeenCalledWith(
      "session",
      {
        kind: "sample_playback",
        parameters: {
          output: { id: "second", generation: "audio_output-generation" },
          sample: { id: "Sal", generation: "voice_sample-generation" },
        },
      },
      expect.any(String),
    );
    expect(screen.getByText("Starting sample…")).toBeTruthy();
    expect(screen.getByText(/Speakers \(2\).*Sal/)).toBeTruthy();
    expect(screen.queryByText("Playing sample…")).toBeNull();
    f.setStatus();
    await screen.findByText("Playing sample…");
    f.setStatus({
      state: "retiring",
      outcome: "succeeded",
      cleanup: "pending",
      result: { sample_id: "Sal", output_id: "second" },
    });
    await screen.findByText("Sample played. Cleanup pending.");
    f.setStatus({
      state: "retired",
      outcome: "succeeded",
      cleanup: "confirmed",
      result: { sample_id: "Sal", output_id: "second" },
    });
    await screen.findByText("Sample played. Cleanup confirmed.");
    expect(screen.getByRole("button", { name: "Play sample" })).toHaveProperty(
      "disabled",
      false,
    );
  });

  it("reconciles a lost acquisition reply and cancels the matching lease without replay", async () => {
    const f = fixture();
    let finish: ((lease: SettingsLease) => void) | undefined;
    vi.mocked(f.adapter.acquireTemporary).mockImplementation(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    render(<SamplePlayback adapter={f.adapter} />);
    await select();
    fireEvent.click(screen.getByRole("button", { name: "Play sample" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel sample" }));
    expect(f.adapter.releaseTemporary).not.toHaveBeenCalled();
    f.setStatus();
    await waitFor(() =>
      expect(f.adapter.releaseTemporary).toHaveBeenCalledWith(
        "session",
        "lease",
      ),
    );
    const request = vi.mocked(f.adapter.acquireTemporary).mock.calls[0][2];
    await act(async () => {
      finish?.(f.lease(request));
    });
    expect(f.adapter.releaseTemporary).toHaveBeenCalledTimes(1);
    f.setStatus({
      state: "retired",
      outcome: "cancelled",
      reason: "user_cancel",
      cleanup: "confirmed",
    });
    await screen.findByText("Sample cancelled. Cleanup confirmed.");
    expect(f.adapter.acquireTemporary).toHaveBeenCalledTimes(1);
    expect(f.adapter.renewTemporary).not.toHaveBeenCalled();
  });

  it.each([
    ["succeeded", "confirmed", "Sample played. Cleanup confirmed."],
    [
      "failed",
      "confirmed",
      "Sample playback failed or the selected output became unavailable. Cleanup confirmed.",
    ],
    ["succeeded", "unconfirmed", "Sample cleanup is unconfirmed."],
    ["failed", "unconfirmed", "Sample cleanup is unconfirmed."],
  ] as const)("shows %s with %s cleanup", async (outcome, cleanupState, message) => {
    const f = fixture();
    render(<SamplePlayback adapter={f.adapter} />);
    await select();
    fireEvent.click(screen.getByRole("button", { name: "Play sample" }));
    await waitFor(() => expect(f.adapter.acquireTemporary).toHaveBeenCalled());
    f.setStatus({
      state: "retired",
      outcome,
      cleanup: cleanupState,
      result:
        outcome === "succeeded"
          ? { sample_id: "Sal", output_id: "second" }
          : null,
    });
    await screen.findByText(message);
  });

  it("does not accept a mismatched terminal result or hide unconfirmed cleanup", async () => {
    const f = fixture();
    render(<SamplePlayback adapter={f.adapter} />);
    await select();
    fireEvent.click(screen.getByRole("button", { name: "Play sample" }));
    f.setStatus({
      state: "retiring",
      outcome: "succeeded",
      cleanup: "pending",
      result: { sample_id: "Sal", output_id: "first" },
    });
    await screen.findByText(
      "Sample result did not match the selected sample and output. Cleanup pending.",
    );
    expect(screen.queryByText(/Sample played/)).toBeNull();
    f.setStatus({
      state: "retiring",
      outcome: "failed",
      reason: "native_failed",
      cleanup: "unconfirmed",
    });
    await screen.findByText("Sample cleanup is unconfirmed.");
    expect(
      screen.getByText(
        "Sample playback failed or the selected output became unavailable.",
      ),
    ).toBeTruthy();
    expect(screen.getByRole("button", { name: "Play sample" })).toHaveProperty(
      "disabled",
      true,
    );
  });

  it("ignores late acquisition across session replacement and never auto-replays", async () => {
    const first = fixture();
    let finish: ((lease: SettingsLease) => void) | undefined;
    vi.mocked(first.adapter.acquireTemporary).mockImplementation(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    const view = render(<SamplePlayback key="first" adapter={first.adapter} />);
    await select();
    fireEvent.click(screen.getByRole("button", { name: "Play sample" }));
    const second = fixture("successor");
    view.rerender(<SamplePlayback key="second" adapter={second.adapter} />);
    const request = vi.mocked(first.adapter.acquireTemporary).mock.calls[0][2];
    await act(async () => {
      finish?.(first.lease(request));
    });
    await screen.findByRole("option", { name: "Sal" });
    expect(second.adapter.acquireTemporary).not.toHaveBeenCalled();
    expect(second.adapter.readTemporary).not.toHaveBeenCalled();
    expect(screen.queryByText("Playing sample…")).toBeNull();
    expect(screen.getByRole("button", { name: "Play sample" })).toHaveProperty(
      "disabled",
      true,
    );
  });
});
