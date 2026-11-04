import type { Intent } from "../contracts/index";
import type { RioCoordinator } from "./coordinator";
import type { JesterIntentsData } from "./jester";
import type { JesterHandler as JesterHandlerClass } from "./jester-handler";

const mockCoordinator = {
  sendToolRequest: vi.fn(),
} as unknown as RioCoordinator;

describe("JesterHandler", () => {
  let JesterHandler: typeof import("./jester-handler").JesterHandler;
  let handler: JesterHandlerClass;
  let loadJesterIntentsMock: ReturnType<typeof vi.fn>;

  const mockIntents: JesterIntentsData = {
    version: "1.0.0",
    commands: [
      {
        id: "JESTER.TEST_INTENT",
        voice_feedback: "Acknowledged, test intent",
        sequence: [1, 2, 3],
        triggers: ["test intent"],
        category: "radar",
        command_type: "menu",
        verified: true,
        description: "Test intent",
      },
    ],
  };

  beforeEach(async () => {
    vi.resetModules();
    vi.clearAllMocks();
    loadJesterIntentsMock = vi.fn().mockReturnValue(mockIntents);
    vi.doMock("./jester", async () => {
      const actual =
        await vi.importActual<typeof import("./jester")>("./jester");
      return {
        ...actual,
        loadJesterIntents: loadJesterIntentsMock,
      };
    });
    ({ JesterHandler } = await import("./jester-handler"));
    handler = new JesterHandler(mockCoordinator);
  });

  it("executes valid intent and returns voice feedback", async () => {
    const response: Awaited<ReturnType<RioCoordinator["sendToolRequest"]>> = {
      version: "1.0.0",
      executed: true,
    };
    vi.mocked(mockCoordinator.sendToolRequest).mockResolvedValue(response);

    const result = await handler.execute("JESTER.TEST_INTENT");

    expect(result.success).toBe(true);
    expect(result.voiceFeedback).toBe("Acknowledged, test intent");
    expect(result.message).toBe("Jester command executed successfully");
  });

  it("reports admission without claiming Jester execution", async () => {
    vi.mocked(mockCoordinator.sendToolRequest).mockResolvedValue({
      version: "1",
      executed: true,
      outcome: "queued",
    });
    const result = await handler.execute("JESTER.TEST_INTENT");
    expect(result.success).toBe(true);
    expect(result.message).toBe("Jester command queued");
    expect(result.voiceFeedback).toBe("Jester command queued");
  });

  it.each([
    "COMMAND_QUEUE_FULL",
    "COMMAND_QUEUE_CLOSED",
  ] as const)("does not acknowledge rejected commands: %s", async (reason) => {
    vi.mocked(mockCoordinator.sendToolRequest).mockResolvedValue({
      version: "1",
      executed: false,
      outcome: "blocked",
      blocked_reason: reason,
    });
    const result = await handler.execute("JESTER.TEST_INTENT");
    expect(result.success).toBe(false);
    expect(result.message).toContain(reason);
    expect(result.voiceFeedback).toBeUndefined();
    expect(mockCoordinator.sendToolRequest).toHaveBeenCalledTimes(1);
  });

  it("returns error for unknown intent", async () => {
    const result = await handler.execute("UNKNOWN_INTENT");

    expect(result.success).toBe(false);
    expect(result.message).toContain("not found");
    expect(result.intentId).toBe("UNKNOWN_INTENT");
  });

  it("handles blocked response from coordinator", async () => {
    const response: Awaited<ReturnType<RioCoordinator["sendToolRequest"]>> = {
      version: "1.0.0",
      executed: false,
      blocked_reason: "CORE_UNAVAILABLE",
    };
    vi.mocked(mockCoordinator.sendToolRequest).mockResolvedValue(response);

    const result = await handler.execute("JESTER.TEST_INTENT");

    expect(result.success).toBe(false);
    expect(result.message).toContain("CORE_UNAVAILABLE");
  });

  it("sends correct intent to coordinator", async () => {
    const response: Awaited<ReturnType<RioCoordinator["sendToolRequest"]>> = {
      version: "1.0.0",
      executed: true,
    };
    vi.mocked(mockCoordinator.sendToolRequest).mockResolvedValue(response);

    await handler.execute("JESTER.TEST_INTENT");

    expect(mockCoordinator.sendToolRequest).toHaveBeenCalledWith(
      "JESTER.TEST_INTENT" as Intent,
      { sequence: [1, 2, 3] },
    );
  });

  it("loads all intents from schema", () => {
    const newHandler = new JesterHandler(mockCoordinator);
    expect(loadJesterIntentsMock).toHaveBeenCalled();
    expect(newHandler).toBeDefined();
  });

  it.each([
    "JESTER.RADAR_TWS",
    "JESTER.RADAR_RWS",
    "JESTER.RADAR_BREAK_LOCK",
    "JESTER.SILENCE",
    "JESTER.UNSILENCE",
  ])("sends a catalog direct intent without device or menu overrides: %s", async (id) => {
    const actual = await vi.importActual<typeof import("./jester")>("./jester");
    const catalog = actual.loadJesterIntents();
    expect(
      catalog.commands.find((entry) => entry.id === id)?.command_type,
    ).toBe("direct");
    loadJesterIntentsMock.mockReturnValue(catalog);
    const directHandler = new JesterHandler(mockCoordinator);
    vi.mocked(mockCoordinator.sendToolRequest).mockResolvedValue({
      version: "1",
      executed: true,
      outcome: "queued",
    });

    const result = await directHandler.execute(id);

    expect(mockCoordinator.sendToolRequest).toHaveBeenCalledWith(id, {});
    expect(result.success).toBe(true);
    expect(result.message).toBe("Jester command queued");
  });
  it("passes a validated mission index and rejects invalid handler inputs", async () => {
    const actual = await vi.importActual<typeof import("./jester")>("./jester");
    loadJesterIntentsMock.mockReturnValue(actual.loadJesterIntents());
    const proxyHandler = new JesterHandler(mockCoordinator);
    vi.mocked(mockCoordinator.sendToolRequest).mockResolvedValue({
      version: "1",
      executed: true,
      outcome: "queued",
    });
    expect(
      (await proxyHandler.execute("JESTER.LANTIRN_TRACK_UNIT", 100)).message,
    ).toBe("Jester command queued");
    expect(mockCoordinator.sendToolRequest).toHaveBeenCalledWith(
      "JESTER.LANTIRN_TRACK_UNIT",
      { index: 100 },
    );
    vi.mocked(mockCoordinator.sendToolRequest).mockClear();
    for (const index of [
      undefined,
      0,
      101,
      1.5,
      Number.NaN,
      Number.POSITIVE_INFINITY,
    ]) {
      expect(
        (await proxyHandler.execute("JESTER.LANTIRN_TRACK_ZONE", index))
          .success,
      ).toBe(false);
    }
    expect((await proxyHandler.execute("JESTER.PAUSE", 1)).success).toBe(false);
    expect(mockCoordinator.sendToolRequest).not.toHaveBeenCalled();
  });
  it("dispatches validated tuning objects and rejects incomplete requests", async () => {
    const actual = await vi.importActual<typeof import("./jester")>("./jester");
    loadJesterIntentsMock.mockReturnValue(actual.loadJesterIntents());
    const tuningHandler = new JesterHandler(mockCoordinator);
    vi.mocked(mockCoordinator.sendToolRequest).mockResolvedValue({
      version: "1",
      executed: true,
      outcome: "queued",
    });
    expect(
      (
        await tuningHandler.execute("JESTER.TUNE_ARC182_PRESET", {
          channel: 30,
        })
      ).message,
    ).toBe("Jester command queued");
    expect(mockCoordinator.sendToolRequest).toHaveBeenLastCalledWith(
      "JESTER.TUNE_ARC182_PRESET",
      { channel: 30 },
    );
    await tuningHandler.execute("JESTER.TUNE_TACAN", {
      channel: 8,
      band: "Y",
      mode: "AA",
    });
    expect(mockCoordinator.sendToolRequest).toHaveBeenLastCalledWith(
      "JESTER.TUNE_TACAN",
      { channel: 8, band: "Y", mode: "AA" },
    );
    vi.mocked(mockCoordinator.sendToolRequest).mockClear();
    expect(
      (await tuningHandler.execute("JESTER.TUNE_TACAN", { channel: 1 }))
        .success,
    ).toBe(false);
    expect(
      (
        await tuningHandler.execute("JESTER.TUNE_ARC182_PRESET", {
          channel: 31,
        })
      ).success,
    ).toBe(false);
    expect(mockCoordinator.sendToolRequest).not.toHaveBeenCalled();
  });
});
