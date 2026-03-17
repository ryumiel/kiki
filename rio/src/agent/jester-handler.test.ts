import type { Intent } from "../contracts/index";
import type { AgentCoordinator } from "./coordinator";
import * as jester from "./jester";
import { JesterHandler } from "./jester-handler";

vi.mock("./jester", async () => {
  const actual = await vi.importActual<typeof import("./jester")>("./jester");
  return {
    ...actual,
    loadJesterIntents: vi.fn(),
  };
});

const mockCoordinator = {
  sendToolRequest: vi.fn(),
} as unknown as AgentCoordinator;

describe("JesterHandler", () => {
  let handler: JesterHandler;

  const mockIntents = {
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

  beforeEach(() => {
    vi.mocked(jester.loadJesterIntents).mockReturnValue(mockIntents as any);
    handler = new JesterHandler(mockCoordinator);
    vi.clearAllMocks();
  });

  it("executes valid intent and returns voice feedback", async () => {
    vi.mocked(mockCoordinator.sendToolRequest).mockResolvedValue({
      executed: true,
    } as any);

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
    vi.mocked(mockCoordinator.sendToolRequest).mockResolvedValue({
      executed: false,
      blockedReason: "CORE_UNAVAILABLE",
    } as any);

    const result = await handler.execute("JESTER.TEST_INTENT");

    expect(result.success).toBe(false);
    expect(result.message).toContain("CORE_UNAVAILABLE");
  });

  it("sends correct intent to coordinator", async () => {
    vi.mocked(mockCoordinator.sendToolRequest).mockResolvedValue({
      executed: true,
    } as any);

    await handler.execute("JESTER.TEST_INTENT");

    expect(mockCoordinator.sendToolRequest).toHaveBeenCalledWith(
      "JESTER.TEST_INTENT" as Intent,
      { sequence: [1, 2, 3] },
    );
  });

  it("loads all intents from schema", () => {
    const newHandler = new JesterHandler(mockCoordinator);
    expect(jester.loadJesterIntents).toHaveBeenCalled();
    expect(newHandler).toBeDefined();
  });
});
