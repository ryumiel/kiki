/**
 * Transcript deduplication — update-in-place strategy.
 *
 * xAI sends 4 events per voice interaction:
 *   1. delta  (pilot, partial)   — is_final=false
 *   2. completed (pilot, final)  — is_final=true
 *   3. delta  (jarvis, partial)  — is_final=false
 *   4. done   (jarvis, final)    — is_final=true
 *
 * Delta → find last non-final for same speaker, replace text (or append new).
 * Final → find last non-final for same speaker, replace + mark final (or append new).
 */

export interface LogMessage {
  id: number;
  timestamp: number;
  speaker: "Pilot" | "Jarvis" | "System";
  text: string;
  isFinal: boolean;
  isStatus?: boolean;
}

export interface TranscriptPayload {
  text: string;
  speaker: string | null;
  is_final: boolean | null;
  timestamp: number;
}

let nextMsgId = 0;

export function getNextMsgId(): number {
  return ++nextMsgId;
}

export function resetMsgIdCounter(): void {
  nextMsgId = 0;
}

const MAX_MESSAGES = 1000;

export function updateTranscriptMessages(
  messages: LogMessage[],
  event: TranscriptPayload,
): LogMessage[] {
  const text = event.text ?? "";
  const speaker = (event.speaker ?? "Unknown") as LogMessage["speaker"];
  const isFinal = event.is_final ?? false;
  const timestamp = event.timestamp || Date.now();

  if (!isFinal && text === "") {
    return messages;
  }

  const updated = [...messages];

  let pendingIdx = -1;
  for (let i = updated.length - 1; i >= 0; i--) {
    if (updated[i].speaker === speaker && !updated[i].isFinal) {
      pendingIdx = i;
      break;
    }
  }

  if (pendingIdx !== -1) {
    const resolvedText = isFinal
      ? (text || updated[pendingIdx].text)
      : (updated[pendingIdx].text + text);
    updated[pendingIdx] = {
      ...updated[pendingIdx],
      text: resolvedText,
      timestamp,
      isFinal,
      isStatus: false,
    };
  } else {
    if (isFinal && text === "") {
      return messages;
    }
    updated.push({
      id: getNextMsgId(),
      timestamp,
      speaker,
      text,
      isFinal,
      isStatus: false,
    });
  }

  if (updated.length > MAX_MESSAGES) {
    return updated.slice(updated.length - MAX_MESSAGES);
  }

  return updated;
}
