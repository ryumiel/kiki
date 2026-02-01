import { readFileSync } from "fs";
import { join } from "path";

export interface CommMapping {
  intent_id: string;
  key_sequence: number[];
  category: "tanker" | "awacs" | "atc" | "carrier" | "wingman" | "ground";
  description: string;
  recipient_type: string;
  cooldown_seconds?: number;
}

export interface CommMappingsData {
  version: string;
  aircraft: string;
  mappings: CommMapping[];
}

let cachedMappings: CommMappingsData | null = null;

export function loadCommMappings(): CommMappingsData {
  if (cachedMappings) {
    return cachedMappings;
  }

  const schemaPath = join(__dirname, "../../../shared/schemas/comm-mappings.json");
  try {
    const raw = readFileSync(schemaPath, "utf-8");
    cachedMappings = JSON.parse(raw) as CommMappingsData;
    return cachedMappings;
  } catch {
    console.warn("Failed to load comm-mappings.json, using empty defaults");
    return { version: "0.0.0", aircraft: "unknown", mappings: [] };
  }
}

export interface CommExecuteResult {
  status: "executed" | "blocked" | "failed";
  error?: string;
  reason?: string;
  suggestion?: string;
}

const lastExecutionTime: Map<string, number> = new Map();

export function checkCooldown(intentId: string, cooldownSeconds: number): boolean {
  const now = Date.now();
  const lastTime = lastExecutionTime.get(intentId) || 0;
  return now - lastTime >= cooldownSeconds * 1000;
}

export function recordExecution(intentId: string): void {
  lastExecutionTime.set(intentId, Date.now());
}

export function findCommMapping(intentId: string): CommMapping | undefined {
  const { mappings } = loadCommMappings();
  return mappings.find((m) => m.intent_id === intentId);
}

export function buildCommToolRequest(mapping: CommMapping): {
  tool_id: string;
  args: {
    intent_id: string;
    key_sequence: number[];
  };
} {
  return {
    tool_id: "dcs.comm.execute",
    args: {
      intent_id: mapping.intent_id,
      key_sequence: mapping.key_sequence,
    },
  };
}

export async function executeComm(
  intentId: string,
  sendToCore: (request: { tool_id: string; args: object }) => Promise<{ success: boolean; error?: string }>
): Promise<CommExecuteResult> {
  const mapping = findCommMapping(intentId);
  if (!mapping) {
    return {
      status: "failed",
      error: `Unknown comm intent: ${intentId}`,
    };
  }

  const cooldown = mapping.cooldown_seconds || 10;
  if (!checkCooldown(intentId, cooldown)) {
    return {
      status: "blocked",
      reason: "cooldown_active",
      suggestion: `Wait before sending another ${mapping.category} comm`,
    };
  }

  const request = buildCommToolRequest(mapping);
  const response = await sendToCore(request);

  if (response.success) {
    recordExecution(intentId);
    return { status: "executed" };
  }

  return {
    status: "failed",
    error: response.error || "Unknown error",
  };
}
