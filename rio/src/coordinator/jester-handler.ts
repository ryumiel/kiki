import type { Intent } from "../contracts/index";
import type { RioCoordinator } from "./coordinator";
import {
  type JesterIntent as JesterIntentDefinition,
  type JesterParameters,
  loadJesterIntents,
  validJesterParameters,
} from "./jester";

export interface JesterResult {
  success: boolean;
  message: string;
  voiceFeedback?: string;
  intentId?: string;
}

export class JesterHandler {
  private intents: Map<string, JesterIntentDefinition>;

  constructor(private coordinator: RioCoordinator) {
    const data = loadJesterIntents();
    this.intents = new Map(data.commands.map((i) => [i.id, i]));
  }

  async execute(
    intentId: string,
    parameters?: number | JesterParameters,
  ): Promise<JesterResult> {
    const intent = this.intents.get(intentId);
    if (!intent) {
      return {
        success: false,
        message: `Intent ${intentId} not found in loaded Jester intents`,
        intentId,
      };
    }

    const args: JesterParameters =
      typeof parameters === "number"
        ? { index: parameters }
        : (parameters ?? {});
    if (!validJesterParameters(intent, args)) {
      return {
        success: false,
        message: "Invalid Jester command parameters",
        intentId,
      };
    }
    const payload: Record<string, unknown> = { ...args };
    if (intent.command_type === "menu")
      payload.sequence = intent.sequence ?? [];
    const response = await this.coordinator.sendToolRequest(
      intentId as Intent,
      payload,
    );

    if (!response.executed)
      return {
        success: false,
        message: `Jester command failed: ${response.blocked_reason || "Unknown error"}`,
        intentId,
      };
    const queued = response.outcome === "queued";
    return {
      success: response.executed,
      message: queued
        ? "Jester command queued"
        : "Jester command executed successfully",
      voiceFeedback: queued ? "Jester command queued" : intent.voice_feedback,
      intentId,
    };
  }
}
