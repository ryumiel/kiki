// Real Rio transport, deliberately without a provider or Core connection.
import { startAudioServer } from "../../src/transport/audio-ws";

const emit = (value: unknown) =>
  process.stdout.write(`KIKI_TEST ${JSON.stringify(value)}\n`);
const chunks: Buffer[] = [];
const server = startAudioServer({
  port: 0,
  token: "fallback-test-token",
  onStart: () => true,
  onAudio: (bytes, context, final) => {
    chunks.push(bytes);
    if (final)
      emit({
        kind: "audio",
        hex: Buffer.concat(chunks).toString("hex"),
        context,
        final,
      });
  },
});
server.on("connection", (socket) => {
  socket.on("message", (data, binary) => {
    if (!binary) emit({ kind: "metadata", value: JSON.parse(data.toString()) });
  });
});
server.on("listening", () => {
  const address = server.address();
  if (!address || typeof address === "string")
    throw new Error("Expected TCP address");
  emit({ kind: "ready", port: address.port });
});
process.stdin.resume();
process.stdin.on("end", () => {
  for (const client of server.clients) client.terminate();
  server.close();
});
