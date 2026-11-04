import type { Intent } from "../contracts/index";
import type { RioCoordinator } from "./coordinator";
import {
  isValidJesterIndex,
  type JesterIntent as JesterIntentDefinition,
  loadJesterIntents,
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

  async execute(intentId: string, index?: number): Promise<JesterResult> {
    const intent = this.intents.get(intentId);
    if (!intent) {
      return {
        success: false,
        message: `Intent ${intentId} not found in loaded Jester intents`,
        intentId,
      };
    }

    if (
      intent.value_parameter ? !isValidJesterIndex(index) : index !== undefined
    ) {
      return {
        success: false,
        message: "Invalid Jester index; tracking requires an integer 1..100",
        intentId,
      };
    }
    const args: Record<string, unknown> = {};
    if (intent.command_type === "menu") args.sequence = intent.sequence ?? [];
    else if (index !== undefined) args.index = index;
    const response = await this.coordinator.sendToolRequest(
      intentId as Intent,
      args,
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
