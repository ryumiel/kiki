export interface InterceptedMessage {
  text: string;
  sender?: string;
  recipient?: string;
  timestamp: number;
  messageType: "radio" | "text" | "notification";
  frequencyHz?: number;
  correlationId?: string;
}

export interface MessageDisplayConfig {
  durationMs: number;
  priority: "normal" | "high" | "critical";
}

export function getMessageDisplayConfig(
  message: InterceptedMessage,
): MessageDisplayConfig {
  const textLength = message.text.length;

  if (isCriticalMessage(message)) {
    return { durationMs: 10000, priority: "critical" };
  }

  if (textLength > 100) {
    return { durationMs: 8000, priority: "normal" };
  }

  if (textLength > 50) {
    return { durationMs: 5000, priority: "normal" };
  }

  return { durationMs: 3000, priority: "normal" };
}

function isCriticalMessage(message: InterceptedMessage): boolean {
  const criticalPatterns = [
    /wave off/i,
    /bolter/i,
    /eject/i,
    /emergency/i,
    /mayday/i,
    /bingo/i,
  ];

  return criticalPatterns.some((pattern) => pattern.test(message.text));
}

export function formatMessageForDisplay(message: InterceptedMessage): string {
  const sender = message.sender || "Unknown";
  return `[${sender}] ${message.text}`;
}

export function parseMessagePayload(payload: {
  text: string;
  sender?: string;
  recipient?: string;
  timestamp?: number;
  message_type?: string;
  frequency_hz?: number;
}): InterceptedMessage {
  return {
    text: payload.text,
    sender: payload.sender,
    recipient: payload.recipient,
    timestamp: payload.timestamp ?? 0,
    messageType: parseMessageType(payload.message_type),
    frequencyHz: payload.frequency_hz,
  };
}

function parseMessageType(type?: string): "radio" | "text" | "notification" {
  switch (type) {
    case "text":
      return "text";
    case "notification":
      return "notification";
    default:
      return "radio";
  }
}
