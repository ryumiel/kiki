import { WebSocketServer } from "ws";

type AudioServerOptions = {
  port: number;
};

type AudioMessage = {
  audio_chunk: number[];
  context: Record<string, unknown> | null;
  timestamp_ms: number;
};

const isAudioMessage = (payload: unknown): payload is AudioMessage => {
  if (!payload || typeof payload !== "object") return false;
  const message = payload as AudioMessage;
  if (!Array.isArray(message.audio_chunk)) return false;
  if (typeof message.timestamp_ms !== "number") return false;
  if (!(message.context === null || typeof message.context === "object")) return false;
  return true;
};

export const startAudioServer = ({ port }: AudioServerOptions): void => {
  const server = new WebSocketServer({ port });

  server.on("connection", (socket) => {
    socket.on("message", (data) => {
      let payload: unknown;

      try {
        payload = JSON.parse(data.toString());
      } catch {
        return;
      }

      if (!isAudioMessage(payload)) {
        return;
      }

      console.log(`[Audio] Received ${payload.audio_chunk.length} samples`);
    });
  });

  console.log(`Audio WS server listening on :${port}`);
};
