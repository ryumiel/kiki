const readline = require("node:readline");
const WebSocket = require("ws");
const { version } = require("../contracts/tool-contract.json");

const token = process.env.KIKI_IPC_TOKEN;
const controlUrl = new URL(process.env.CORE_WS_URL);
const stateUrl = new URL(process.env.CORE_HTTP_URL);
if (
  !token ||
  controlUrl.hostname !== "127.0.0.1" ||
  stateUrl.hostname !== "127.0.0.1"
) {
  throw new Error("Explicit token and loopback endpoints are required");
}
const emit = (value) => process.stdout.write(JSON.stringify(value) + "\n");
const ws = new WebSocket(controlUrl);
let ready = false;
let revision;
let authenticated = false;
const probe = new Date().toISOString();
function reportReady() {
  if (authenticated && Number.isInteger(revision) && !ready) {
    ready = true;
    emit({ event: "ready", revision });
  }
}
ws.on("message", async (data) => {
  try {
    const message = JSON.parse(data.toString());
    if (message.type === "handshake") {
      if (message.version !== version || message.role !== "core")
        throw new Error("Invalid Core handshake");
      ws.send(
        JSON.stringify({
          type: "handshake",
          version,
          role: "rio",
          auth_token: token,
        }),
      );
      ws.send(JSON.stringify({ type: "health", timestamp: probe }));
      const response = await fetch(new URL("/v1/state", stateUrl), {
        headers: { Authorization: `Bearer ${token}` },
      });
      if (!response.ok)
        throw new Error(`State request failed: ${response.status}`);
      const state = await response.json();
      revision = state.revision;
      reportReady();
    } else if (message.type === "health_ack" && message.timestamp === probe) {
      authenticated = true;
      reportReady();
    } else if (message.type === "health") {
      ws.send(
        JSON.stringify({ type: "health_ack", timestamp: message.timestamp }),
      );
    } else if (message.type === "tool_response") {
      emit({
        event: "result",
        callId: message.payload.trace_id,
        result: message.payload,
      });
    }
  } catch (error) {
    emit({ event: "failure", error: String(error) });
    process.exitCode = 1;
    ws.close();
  }
});
ws.on("error", (error) => {
  emit({ event: "failure", error: String(error) });
  process.exitCode = 1;
});
ws.on("close", () => {
  if (!ready) {
    emit({ event: "failure", error: "Core disconnected before readiness" });
    process.exitCode = 1;
  }
});
readline.createInterface({ input: process.stdin }).on("line", (line) => {
  const command = JSON.parse(line);
  if (!ready || command.op !== "tool")
    throw new Error("Unexpected smoke command");
  ws.send(
    JSON.stringify({
      type: "tool_request",
      payload: {
        version,
        intent: command.intent,
        payload: command.payload,
        context_id: "e2e-test",
        trace_id: command.callId,
        timestamp: new Date().toISOString(),
      },
    }),
  );
});
