import type { Intent } from "../contracts/index";
import type { AgentCoordinator } from "./coordinator";
import type { JesterIntentsData } from "./jester";
import type { JesterHandler as JesterHandlerClass } from "./jester-handler";

const mockCoordinator = {
  sendToolRequest: vi.fn(),
} as unknown as AgentCoordinator;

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
        command_type: "direct",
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
    const response: Awaited<ReturnType<AgentCoordinator["sendToolRequest"]>> = {
      version: "1.0.0",
      executed: true,
    };
    vi.mocked(mockCoordinator.sendToolRequest).mockResolvedValue(response);

    const result = await handler.execute("JESTER.TEST_INTENT");

    expect(result.success).toBe(true);
    expect(result.voiceFeedback).toBe("Acknowledged, test intent");
    expect(result.message).toBe("Jester command executed successfully");
  });

  it("returns error for unknown intent", async () => {
    const result = await handler.execute("UNKNOWN_INTENT");

    expect(result.success).toBe(false);
    expect(result.message).toContain("not found");
    expect(result.intentId).toBe("UNKNOWN_INTENT");
  });

  it("handles blocked response from coordinator", async () => {
    const response: Awaited<ReturnType<AgentCoordinator["sendToolRequest"]>> = {
      version: "1.0.0",
      executed: false,
      blockedReason: "CORE_UNAVAILABLE",
    };
    vi.mocked(mockCoordinator.sendToolRequest).mockResolvedValue(response);

    const result = await handler.execute("JESTER.TEST_INTENT");

    expect(result.success).toBe(false);
    expect(result.message).toContain("CORE_UNAVAILABLE");
  });

  it("sends correct intent to coordinator", async () => {
    const response: Awaited<ReturnType<AgentCoordinator["sendToolRequest"]>> = {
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
});
