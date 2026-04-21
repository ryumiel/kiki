const WS_URL = "ws://127.0.0.1:7200";
const CONTRACT_VERSION = "0.1.0";

async function run() {
  console.log(`[Trigger] Connecting to Core at ${WS_URL}...`);

  const ws = new WebSocket(WS_URL);

  let responseReceived = false;
  let handshakeDone = false;

  const timeout = setTimeout(() => {
    if (!responseReceived) {
      console.error("[Trigger] Timeout waiting for tool response after 5s");
      ws.close();
      process.exit(1);
    }
  }, 5000);

  ws.onopen = () => {
    console.log("[Trigger] WebSocket connected");
  };

  ws.onmessage = (event) => {
    try {
      const msg = JSON.parse(event.data.toString());
      console.log(`[Trigger] Message received: ${msg.type}`);

      if (msg.type === "handshake") {
        if (!handshakeDone) {
          console.log(
            `[Trigger] Server handshake received (role: ${msg.role}). Sending agent handshake...`,
          );

          ws.send(
            JSON.stringify({
              type: "handshake",
              version: CONTRACT_VERSION,
              role: "rio",
            }),
          );

          handshakeDone = true;

          setTimeout(() => {
            console.log(
              "[Trigger] Sending tool_request: COMMS.GROUND_POWER_ON",
            );
            ws.send(
              JSON.stringify({
                type: "tool_request",
                payload: {
                  version: CONTRACT_VERSION,
                  intent: "COMMS.GROUND_POWER_ON",
                  context_id: "trigger-tool-script",
                  payload: {},
                  trace_id: "trigger-123",
                  timestamp: new Date().toISOString(),
                },
              }),
            );
          }, 500);
        }
      } else if (msg.type === "tool_response") {
        console.log(
          "[Trigger] Tool response received:",
          JSON.stringify(msg.payload, null, 2),
        );
        responseReceived = true;
        clearTimeout(timeout);

        if (msg.payload.executed === true) {
          console.log("[Trigger] SUCCESS: Tool executed successfully");
          ws.close();
          setTimeout(() => process.exit(0), 100);
        } else {
          console.error(
            `[Trigger] FAILURE: Tool blocked. Reason: ${msg.payload.blocked_reason || "Unknown"}`,
          );
          ws.close();
          setTimeout(() => process.exit(1), 100);
        }
      } else if (msg.type === "health") {
        ws.send(
          JSON.stringify({
            type: "health_ack",
            timestamp: msg.timestamp,
          }),
        );
      }
    } catch (e) {
      console.error("[Trigger] Failed to parse message:", e);
    }
  };

  ws.onerror = (err) => {
    console.error("[Trigger] WebSocket error:", err);
    process.exit(1);
  };

  ws.onclose = () => {
    console.log("[Trigger] Connection closed");
    if (!responseReceived) {
      process.exit(1);
    }
  };
}

run().catch((err) => {
  console.error("[Trigger] Fatal error:", err);
  process.exit(1);
});
