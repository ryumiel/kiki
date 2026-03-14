import { AgentCoordinator } from "./coordinator";
import { loadJesterIntents, JesterIntent as JesterIntentDefinition } from "./jester";
import { Intent } from "../contracts/index";

export interface JesterResult {
  success: boolean;
  message: string;
  voiceFeedback?: string;
  intentId?: string;
}

export class JesterHandler {
  private intents: Map<string, JesterIntentDefinition>;

  constructor(private coordinator: AgentCoordinator) {
    const data = loadJesterIntents();
    this.intents = new Map(data.commands.map((i) => [i.id, i]));
  }

  async execute(intentId: string): Promise<JesterResult> {
    const intent = this.intents.get(intentId);
    if (!intent) {
      return {
        success: false,
        message: `Intent ${intentId} not found in loaded Jester intents`,
        intentId,
      };
    }

    const response = await this.coordinator.sendToolRequest(intentId as Intent, {
      sequence: intent.sequence ?? [],
    });

    return {
      success: response.executed,
      message: response.executed
        ? "Jester command executed successfully"
        : `Jester command failed: ${response.blockedReason || "Unknown error"}`,
      voiceFeedback: intent.voice_feedback,
      intentId,
    };
  }
}
