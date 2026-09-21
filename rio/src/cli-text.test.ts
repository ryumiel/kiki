import { afterEach, describe, expect, it, vi } from "vitest";

type FunctionCallCallback = (
  name: string,
  args: Record<string, unknown>,
  callId: string,
) => Promise<string>;
type DispatchProposal = typeof import("./conversation/tools").dispatchProposal;

const fixture = vi.hoisted(() => ({
  functionCall: null as FunctionCallCallback | null,
  dispatchProposal: vi.fn<DispatchProposal>(),
  connectToCore: vi.fn(async () => {}),
  sendToolRequest: vi.fn(async () => ({
    version: "0.1.0",
    executed: false,
    outcome: "rejected",
    blocked_reason: "PHASE_BLOCKED",
    trace_id: "checklist-trace",
    suggestions: ["Complete the landing checklist first."],
  })),
}));

vi.mock("./logging", () => ({
  createLogger: () => ({
    info: vi.fn(),
    warn: vi.fn(),
    error: vi.fn(),
    fatal: vi.fn(),
  }),
}));
vi.mock("./paths", () => ({
  resolveAppPaths: vi.fn(() => ({})),
  ensureDirs: vi.fn(),
  loadApiKeyFromEnvFile: vi.fn(),
}));
vi.mock("./settings", () => ({
  loadXaiSettingsFromSettingsJson: vi.fn(() => ({})),
}));
vi.mock("./realtime/config", () => ({
  loadXaiConfig: vi.fn(() => ({ apiKey: "fixture-key" })),
}));
vi.mock("./conversation/tools", () => ({
  dispatchProposal: (...args: Parameters<DispatchProposal>) =>
    fixture.dispatchProposal(...args),
}));
vi.mock("./realtime/xai-realtime", () => ({
  XaiRealtimeClient: class {
    connect = vi.fn(async () => {});
    disconnect = vi.fn(async () => {});
    sendText = vi.fn();
    onTranscript = vi.fn();
    onResponseText = vi.fn();
    onAudio = vi.fn();
    onAudioDone = vi.fn();
    onFunctionCall(callback: FunctionCallCallback): void {
      fixture.functionCall = callback;
    }
  },
}));
vi.mock("./coordinator/coordinator", () => ({
  RioCoordinator: class {
    connectToCore = fixture.connectToCore;
    sendToolRequest = fixture.sendToolRequest;
  },
}));
vi.mock("node:readline", () => ({
  createInterface: () => ({ on: vi.fn() }),
}));

const originalSigintListeners = process.listeners("SIGINT");

async function loadFunctionCall(): Promise<FunctionCallCallback> {
  const tools = await vi.importActual<typeof import("./conversation/tools")>(
    "./conversation/tools",
  );
  fixture.dispatchProposal.mockImplementation(tools.dispatchProposal);
  await import("./cli-text");
  await Promise.resolve();
  if (!fixture.functionCall) throw new Error("CLI function callback missing");
  return fixture.functionCall;
}

afterEach(() => {
  for (const listener of process.listeners("SIGINT"))
    if (!originalSigintListeners.includes(listener))
      process.removeListener("SIGINT", listener);
  fixture.functionCall = null;
  vi.resetModules();
  vi.clearAllMocks();
});

describe("CLI text function callback", () => {
  it("dispatches valid checklist proposals through the shared adapter", async () => {
    const callback = await loadFunctionCall();

    const output = await callback(
      "execute_checklist",
      { intent: "CHK.LANDING", action: "advance" },
      "cli-checklist-1",
    );

    expect(fixture.dispatchProposal).toHaveBeenCalledWith(expect.anything(), {
      callId: "cli-checklist-1",
      name: "execute_checklist",
      arguments: { intent: "CHK.LANDING", action: "advance" },
    });
    expect(fixture.sendToolRequest).toHaveBeenCalledWith("CHK.LANDING", {
      action: "advance",
    });
    expect(JSON.parse(output)).toEqual({
      success: false,
      outcome: "rejected",
      reason: "PHASE_BLOCKED",
      trace_id: "checklist-trace",
      suggestions: ["Complete the landing checklist first."],
    });
  });

  it("rejects invalid checklist arguments before sending to Core", async () => {
    const callback = await loadFunctionCall();

    const output = await callback(
      "execute_checklist",
      { intent: "CHK.LANDING", action: "advance", extra: true },
      "cli-checklist-invalid",
    );

    expect(JSON.parse(output)).toEqual({
      success: false,
      outcome: "rejected",
      reason: "INVALID_ARGUMENTS",
    });
    expect(fixture.sendToolRequest).not.toHaveBeenCalled();
  });
});
